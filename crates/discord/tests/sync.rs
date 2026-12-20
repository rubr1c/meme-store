use meme_core::jobs::{self, Failure};
use meme_core::search::SearchRequest;
use meme_core::Library;
use meme_discord::sync::{self, ChannelCursor, DiscordSettings, LinkResult};
use meme_discord::Client;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
const GIF2: &[u8] = b"GIF89a\x02\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x02\x00\x01\x00\x00\x02\x02D\x01\x00;";

fn lib() -> (tempfile::TempDir, Library) {
    let d = tempfile::tempdir().unwrap();
    let l = Library::open(d.path().join("lib")).unwrap();
    (d, l)
}

fn msg(server: &str, id: &str, file: &str, size: usize, ex: &str) -> serde_json::Value {
    json!({
        "id": id, "channel_id": "c1", "content": "", "timestamp": "2024-01-01T00:00:00Z",
        "attachments": [{ "id": format!("a{id}"), "filename": file, "size": size,
                           "url": format!("{server}/cdn/{file}?ex={ex}&is=0&hm=x"), "content_type": "image/gif" }],
        "embeds": []
    })
}

fn cursor(lib: &Library) -> ChannelCursor {
    sync::list_cursors(lib).unwrap().into_iter().find(|c| c.channel_id == "c1").unwrap()
}

fn pending_ref_ids(lib: &Library) -> Vec<i64> {
    let conn = lib.conn();
    let mut s = conn.prepare("SELECT id FROM discord_refs WHERE item_id IS NULL ORDER BY id").unwrap();
    s.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
}

#[tokio::test]
async fn import_history_resumes_and_polls_new_messages() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (_d, lib) = lib();
    sync::set_watched(&lib, "g1", &[("c1".into(), "memes".into())]).unwrap();

    // First page: rate limited once, then two messages (fewer than 100 = end of history).
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .and(query_param_is_missing("before"))
        .and(query_param_is_missing("after"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({ "retry_after": 0.05, "global": false })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .and(query_param_is_missing("before"))
        .and(query_param_is_missing("after"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            msg(&base, "300", "b.gif", GIF2.len(), "ffffffff"),
            msg(&base, "200", "a.gif", GIF.len(), "ffffffff"),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .and(query_param("after", "300"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([msg(&base, "400", "a-again.gif", GIF.len(), "ffffffff")])))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .and(query_param("after", "400"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let client = Client::with_base("token", &base).unwrap();
    let out = sync::backfill_page(&lib, &client, &cursor(&lib)).await.unwrap();
    assert_eq!((out.messages, out.queued, out.done), (2, 2, true));
    let c = cursor(&lib);
    assert_eq!(c.oldest_seen_id.as_deref(), Some("200"));
    assert_eq!(c.newest_seen_id.as_deref(), Some("300"));
    assert!(c.backfill_done);

    // Re-recording the same messages must not duplicate anything.
    assert_eq!(sync::poll_new(&lib, &client, &c).await.unwrap(), 1);
    assert_eq!(cursor(&lib).newest_seen_id.as_deref(), Some("400"));
    assert_eq!(cursor(&lib).found, 3);
    assert_eq!(meme_core::jobs::stats(&lib.conn()).unwrap()[0].queued, 3);

    // Downloads: a.gif and a-again.gif are the same bytes -> one library item with two refs.
    for (name, bytes) in [("a.gif", GIF), ("b.gif", GIF2), ("a-again.gif", GIF)] {
        Mock::given(method("GET"))
            .and(path(format!("/cdn/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
            .mount(&server)
            .await;
    }
    let mut items = Vec::new();
    for r in pending_ref_ids(&lib) {
        items.push(sync::download_ref(&lib, Some(&client), r, false).await.unwrap().item().unwrap());
    }
    // Refs are recorded newest message first: b.gif (300), a.gif (200), then a-again.gif (400).
    assert_eq!(items[1], items[2]);
    assert_ne!(items[0], items[1]);
    let res = lib.search(&SearchRequest { query: "folder:#memes".into(), ..Default::default() }).unwrap();
    assert_eq!(res.total, 2, "items land in Discord › #memes");
    assert!(res.items.iter().all(|i| i.on_discord));
    assert_eq!(cursor(&lib).downloaded, 3);
}

#[tokio::test]
async fn expired_link_is_refreshed_without_using_up_retries() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (_d, lib) = lib();
    sync::set_watched(&lib, "g1", &[("c1".into(), "memes".into())]).unwrap();
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([msg(&base, "500", "old.gif", GIF.len(), "1")])))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/cdn/old.gif")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    let original = format!("{base}/cdn/old.gif?ex=1&is=0&hm=x");
    Mock::given(method("POST"))
        .and(path("/attachments/refresh-urls"))
        .and(body_partial_json(json!({ "attachment_urls": [original.clone()] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "refreshed_urls": [{ "original": original, "refreshed": format!("{base}/cdn/new.gif?ex=ffffffff&is=0&hm=y") }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/new.gif"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(GIF))
        .mount(&server)
        .await;

    let client = Client::with_base("token", &base).unwrap();
    sync::backfill_page(&lib, &client, &cursor(&lib)).await.unwrap();
    let r = pending_ref_ids(&lib)[0];
    match sync::download_ref(&lib, Some(&client), r, false).await {
        Err(Failure::RetryFree { .. }) => {}
        other => panic!("expected a free retry after refresh, got {other:?}"),
    }
    let item = sync::download_ref(&lib, Some(&client), r, false).await.unwrap().item().unwrap();
    assert!(lib.get_item(item).unwrap().discord[0].cdn_url.contains("new.gif"));
}

#[tokio::test]
async fn deleted_message_fails_permanently_and_bad_sizes_retry() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (_d, lib) = lib();
    sync::set_watched(&lib, "g1", &[("c1".into(), "memes".into())]).unwrap();
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            msg(&base, "600", "gone.gif", GIF.len(), "ffffffff"),
            msg(&base, "601", "reencoded.gif", 9999, "ffffffff"),
            msg(&base, "602", "flaky.gif", GIF.len(), "ffffffff"),
            msg(&base, "603", "empty.gif", GIF.len(), "ffffffff"),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/cdn/gone.gif")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    Mock::given(method("GET")).and(path("/channels/c1/messages/600")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    Mock::given(method("GET")).and(path("/cdn/reencoded.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(GIF)).mount(&server).await;
    Mock::given(method("GET")).and(path("/cdn/flaky.gif")).respond_with(ResponseTemplate::new(503)).mount(&server).await;
    Mock::given(method("GET")).and(path("/cdn/empty.gif")).respond_with(ResponseTemplate::new(200)).mount(&server).await;

    let client = Client::with_base("token", &base).unwrap();
    sync::backfill_page(&lib, &client, &cursor(&lib)).await.unwrap();
    let ids = pending_ref_ids(&lib);
    let results: Vec<_> = futures_join(ids.iter().map(|r| sync::download_ref(&lib, Some(&client), *r, false))).await;
    // Order of refs: newest message first in the page → 600, 601, 602, 603 inserted in that order.
    assert!(matches!(&results[0], Err(Failure::Permanent { error }) if error.contains("deleted")), "{:?}", results[0]);
    // The CDN re-encodes images, so a size different from Discord's metadata is fine.
    assert!(matches!(&results[1], Ok(sync::Downloaded::Item(_))), "{:?}", results[1]);
    assert!(matches!(&results[2], Err(Failure::Retry { .. })), "{:?}", results[2]);
    assert!(matches!(&results[3], Err(Failure::Retry { error, .. }) if error.contains("incomplete")), "{:?}", results[3]);
    assert_eq!(lib.stats().unwrap().items, 1);
    assert_eq!(std::fs::read_dir(lib.root().join("tmp")).unwrap().count(), 0, "no temp files left");
}

#[tokio::test]
async fn big_files_get_their_own_lane_and_can_be_skipped() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (_d, lib) = lib();
    sync::set_watched(&lib, "g1", &[("c1".into(), "memes".into())]).unwrap();
    let huge = 60 * 1024 * 1024;
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            msg(&base, "700", "huge.gif", huge, "ffffffff"),
            msg(&base, "701", "small.gif", GIF.len(), "ffffffff"),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/cdn/huge.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(GIF)).mount(&server).await;
    let client = Client::with_base("token", &base).unwrap();
    sync::backfill_page(&lib, &client, &cursor(&lib)).await.unwrap();

    let kinds: Vec<String> = {
        let conn = lib.conn();
        let mut st = conn.prepare("SELECT kind FROM jobs ORDER BY id").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    assert_eq!(kinds, vec![jobs::DOWNLOAD_BIG, jobs::DOWNLOAD]);

    // With a 50 MB limit the huge file is skipped and reported, and can still be fetched on request.
    let mut s = sync::load_settings(&lib).unwrap();
    s.max_download_mb = 50;
    sync::save_settings(&lib, &s).unwrap();
    let huge_ref = pending_ref_ids(&lib)[0];
    assert_eq!(sync::download_ref(&lib, Some(&client), huge_ref, false).await.unwrap(), sync::Downloaded::Skipped);
    lib.conn().execute("DELETE FROM jobs", []).unwrap();
    assert_eq!(sync::skipped_downloads(&lib).unwrap().0, 2, "small one has no job either now");
    assert_eq!(sync::queue_skipped(&lib).unwrap(), 2);
    assert_eq!(sync::skipped_downloads(&lib).unwrap().0, 0);
    assert!(matches!(sync::download_ref(&lib, Some(&client), huge_ref, true).await, Ok(sync::Downloaded::Item(_))));
}

async fn futures_join<F: std::future::Future>(it: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut out = Vec::new();
    for f in it {
        out.push(f.await);
    }
    out
}

#[tokio::test]
async fn uploads_to_vault_and_refreshes_links_for_copying() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (dir, lib) = lib();
    sync::save_settings(
        &lib,
        &DiscordSettings { guild_id: Some("g1".into()), vault_channel_id: Some("vault".into()), auto_upload: true, ..Default::default() },
    )
    .unwrap();
    let f = dir.path().join("local.gif");
    std::fs::write(&f, GIF).unwrap();
    let item = lib.add_file(&f, &Default::default()).unwrap().item_id;

    // Text memes are never uploaded; already-tried items aren't queued twice.
    lib.add_text("", "copypasta", None, &[]).unwrap();
    assert_eq!(sync::queue_uploads(&lib).unwrap(), 1);
    assert_eq!(sync::queue_uploads(&lib).unwrap(), 0);

    // Nothing in the vault yet.
    Mock::given(method("GET"))
        .and(path("/channels/vault/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    // The upload carries a nonce Discord enforces, so a quick retry can't post twice.
    Mock::given(method("POST"))
        .and(path("/channels/vault/messages"))
        .and(|req: &wiremock::Request| {
            // The body holds the binary file, so match bytes rather than text.
            let has = |needle: &[u8]| req.body.windows(needle.len()).any(|w| w == needle);
            has(b"\"enforce_nonce\":true") && has(b"\"nonce\":\"ms") && has(b"-# ms:")
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "900", "channel_id": "vault", "content": "", "timestamp": "2024-01-01T00:00:00Z",
            "attachments": [{ "id": "a900", "filename": "local.gif", "size": GIF.len(),
                               "url": "https://cdn.discordapp.com/attachments/vault/a900/local.gif?ex=1&is=0&hm=z" }],
            "embeds": []
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/attachments/refresh-urls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "refreshed_urls": [{ "original": "x", "refreshed": "https://cdn.discordapp.com/attachments/vault/a900/local.gif?ex=ffffffff&is=1&hm=new" }]
        })))
        .mount(&server)
        .await;

    let client = Client::with_base("token", &base).unwrap();
    // Too big for the limit -> stays local, permanently.
    assert!(matches!(sync::upload_item(&lib, &client, item, 10).await, Err(Failure::Permanent { .. })));
    sync::upload_item(&lib, &client, item, 20 * 1024 * 1024).await.unwrap();
    sync::upload_item(&lib, &client, item, 20 * 1024 * 1024).await.unwrap(); // no second upload

    // The stored link is expired (ex=1), so copying asks Discord for a fresh one.
    match sync::fresh_link(&lib, Some(&client), item).await.unwrap() {
        LinkResult::Ready { url } => assert!(url.contains("hm=new")),
        other => panic!("{other:?}"),
    }
    // Now cached and valid: no client needed.
    assert!(matches!(sync::fresh_link(&lib, None, item).await.unwrap(), LinkResult::Ready { .. }));
}

#[tokio::test]
async fn backup_restore_round_trip_and_refetch_files() {
    use meme_discord::backup;
    let server = MockServer::start().await;
    let base = server.uri();
    let client = Client::with_base("token", &base).unwrap();
    let vault = DiscordSettings { guild_id: Some("g1".into()), vault_channel_id: Some("vault".into()), ..Default::default() };

    // Library 1: one meme imported from Discord, tagged by hand.
    let (_d1, lib1) = lib();
    sync::save_settings(&lib1, &vault).unwrap();
    sync::set_watched(&lib1, "g1", &[("c1".into(), "memes".into())]).unwrap();
    Mock::given(method("GET"))
        .and(path("/channels/c1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([msg(&base, "800", "a.gif", GIF.len(), "ffffffff")])))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/cdn/a.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(GIF)).mount(&server).await;
    sync::backfill_page(&lib1, &client, &cursor(&lib1)).await.unwrap();
    let item = sync::download_ref(&lib1, Some(&client), pending_ref_ids(&lib1)[0], false).await.unwrap().item().unwrap();
    lib1.add_tags(&[item], &["cat".into()], "manual").unwrap();

    let backup_msg = json!({
        "id": "900", "channel_id": "vault", "content": "", "timestamp": "2024-01-01T00:00:00Z",
        "attachments": [{ "id": "b900", "filename": "meme-store-backup-2026-12-06_0400.db.gz", "size": 1,
                           "url": format!("{base}/cdn/backup.gz") }],
        "embeds": []
    });
    Mock::given(method("POST"))
        .and(path("/channels/vault/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(backup_msg.clone()))
        .mount(&server)
        .await;
    assert!(backup::due(&lib1).unwrap(), "never backed up + changes → due");
    let st = backup::backup_now(&lib1, &client, 20 * 1024 * 1024).await.unwrap();
    assert!(st.last_size > 0 && st.last_error.is_none() && st.pending_changes == 0, "{st:?}");
    assert!(!backup::due(&lib1).unwrap());

    // Pull the uploaded .gz out of the multipart request.
    let reqs = server.received_requests().await.unwrap();
    let body = &reqs.iter().rev().find(|r| r.method.as_str() == "POST").unwrap().body;
    let start = body.windows(3).position(|w| w == [0x1f, 0x8b, 0x08]).expect("gzip data in upload");
    let end = body.windows(4).rposition(|w| w == b"\r\n--").unwrap();
    let gz = body[start..end].to_vec();
    Mock::given(method("GET")).and(path("/cdn/backup.gz")).respond_with(ResponseTemplate::new(200).set_body_bytes(gz)).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/channels/vault/messages/900"))
        .respond_with(ResponseTemplate::new(200).set_body_json(backup_msg.clone()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/vault/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([backup_msg])))
        .mount(&server)
        .await;

    // Library 2 ("new PC"): empty, just pointed at the same vault.
    let (_d2, lib2) = lib();
    sync::save_settings(&lib2, &vault).unwrap();
    let found = backup::list(&lib2, &client).await.unwrap();
    assert_eq!(found.len(), 1);
    let queued = backup::restore(&lib2, &client, &found[0].message_id).await.unwrap();
    assert_eq!(queued, 1, "the meme's file is fetched again");
    let res = lib2.search(&SearchRequest { query: "tag:cat".into(), ..Default::default() }).unwrap();
    assert_eq!(res.total, 1, "tags came back");
    let id = res.items[0].id;
    assert_eq!(lib2.items_missing_files().unwrap(), vec![id]);
    backup::refetch_item(&lib2, &client, id).await.unwrap();
    assert!(lib2.items_missing_files().unwrap().is_empty());
    let path = lib2.get_item(id).unwrap().summary.media_path.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), GIF);
}

/// The connection dropped after Discord got the file, so the app never saw the answer and
/// retried. The retry must adopt the copy already in the vault instead of posting again; when
/// a lost answer already led to two copies, the bot's newer one is deleted.
#[tokio::test]
async fn upload_retry_reuses_a_copy_that_already_landed() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (dir, lib) = lib();
    sync::save_settings(
        &lib,
        &DiscordSettings { guild_id: Some("g1".into()), vault_channel_id: Some("vault".into()), auto_upload: true, ..Default::default() },
    )
    .unwrap();
    let f = dir.path().join("clip video.gif");
    std::fs::write(&f, GIF).unwrap();
    let item = lib.add_file(&f, &Default::default()).unwrap().item_id;

    let landed = |id: &str, author: &str| {
        json!({
            "id": id, "channel_id": "vault", "content": "", "timestamp": "2024-01-01T00:00:00Z",
            "author": { "id": author, "username": "bot", "bot": true },
            // Discord turned the space into an underscore.
            "attachments": [{ "id": format!("a{id}"), "filename": "clip_video.gif", "size": GIF.len(),
                               "url": format!("https://cdn.discordapp.com/attachments/vault/a{id}/clip_video.gif?ex=1&is=0&hm=z") }],
            "embeds": []
        })
    };
    // Newest first: two copies by the bot, plus someone else's unrelated post.
    Mock::given(method("GET"))
        .and(path("/channels/vault/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            landed("952", "bot1"),
            msg(&base, "951", "other.png", 10, "1"),
            landed("950", "bot1"),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/@me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "bot1", "username": "bot", "bot": true })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/channels/vault/messages/952"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/channels/vault/messages"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let client = Client::with_base("token", &base).unwrap();
    sync::upload_item(&lib, &client, item, 20 * 1024 * 1024).await.unwrap();

    let (message, origin): (String, String) = lib
        .conn()
        .query_row("SELECT message_id, origin FROM discord_refs WHERE item_id = ?1", [item], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(message, "950", "keeps the oldest copy");
    assert_eq!(origin, "uploaded");
}

/// A tagged upload is recognised by its tag even if the name differs.
#[tokio::test]
async fn upload_retry_finds_tagged_copy() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (dir, lib) = lib();
    sync::save_settings(
        &lib,
        &DiscordSettings { guild_id: Some("g1".into()), vault_channel_id: Some("vault".into()), auto_upload: true, ..Default::default() },
    )
    .unwrap();
    let f = dir.path().join("a.gif");
    std::fs::write(&f, GIF2).unwrap();
    let item = lib.add_file(&f, &Default::default()).unwrap().item_id;
    let hash = lib.get_item(item).unwrap().hash.unwrap();

    Mock::given(method("GET"))
        .and(path("/channels/vault/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "960", "channel_id": "vault", "content": format!("-# ms:{}", &hash[..16]), "timestamp": "2024-01-01T00:00:00Z",
            "attachments": [{ "id": "a960", "filename": "renamed.gif", "size": 1,
                               "url": "https://cdn.discordapp.com/attachments/vault/a960/renamed.gif?ex=1&is=0&hm=z" }],
            "embeds": []
        }])))
        .mount(&server)
        .await;
    Mock::given(method("POST")).and(path("/channels/vault/messages")).respond_with(ResponseTemplate::new(500)).expect(0).mount(&server).await;

    let client = Client::with_base("token", &base).unwrap();
    sync::upload_item(&lib, &client, item, 20 * 1024 * 1024).await.unwrap();
    let message: String = lib.conn().query_row("SELECT message_id FROM discord_refs WHERE item_id = ?1", [item], |r| r.get(0)).unwrap();
    assert_eq!(message, "960");
}

#[tokio::test]
async fn daily_link_refresh_renews_expiring_links_in_batches() {
    let server = MockServer::start().await;
    let (_d, lib) = lib();
    let far = meme_core::now_ms() + 3 * 24 * 60 * 60 * 1000;
    {
        for i in 0..60 {
            let item = lib.add_text(&format!("meme {i}"), "body", None, &[]).unwrap();
            let conn = lib.conn();
            // Every link expired, except the last 5, which still last 3 days.
            let (ex, exp) = if i < 55 { ("1".to_string(), 1000i64) } else { (format!("{:x}", far / 1000), far) };
            conn.execute(
                "INSERT INTO discord_refs(item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at)
                 VALUES (?1, 'g', 'c', ?2, ?3, 'f.gif', 1, ?4, ?5, 'imported', 0)",
                rusqlite::params![item, format!("m{i}"), format!("a{i}"), format!("https://cdn.discordapp.com/attachments/c/a{i}/f.gif?ex={ex}&is=0&hm=x"), exp],
            )
            .unwrap();
        }
    }
    let fresh_ex = format!("{:x}", far / 1000);
    Mock::given(method("POST"))
        .and(path("/attachments/refresh-urls"))
        .respond_with(move |req: &wiremock::Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let urls = body["attachment_urls"].as_array().unwrap();
            assert!(urls.len() <= 50);
            let out: Vec<_> = urls
                .iter()
                .map(|u| {
                    let u = u.as_str().unwrap();
                    json!({ "original": u, "refreshed": format!("{}?ex={}&is=1&hm=new", u.split('?').next().unwrap(), fresh_ex) })
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({ "refreshed_urls": out }))
        })
        .expect(2)
        .mount(&server)
        .await;

    assert!(sync::link_refresh_due(&lib));
    assert_eq!(sync::links_needing_refresh(&lib).unwrap().len(), 55);
    let client = Client::with_base("token", &server.uri()).unwrap();
    let n = sync::refresh_links_pass(&lib, &client, std::time::Duration::from_millis(10)).await.unwrap();
    assert_eq!(n, 55);
    assert!(sync::links_needing_refresh(&lib).unwrap().is_empty());
    assert!(!sync::link_refresh_due(&lib));
}

/// A channel's threads (open and closed) and a forum's posts are found once, read like
/// channels, and their memes land in the channel's folder.
#[tokio::test]
async fn imports_threads_and_forum_posts() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (_d, lib) = lib();
    sync::set_watched_kinds(&lib, "g1", &[("c1".into(), "memes".into(), 0), ("f1".into(), "templates".into(), 15)]).unwrap();

    let thread = |id: &str, parent: &str, name: &str, closed: Option<&str>| {
        json!({ "id": id, "type": 11, "name": name, "parent_id": parent, "thread_metadata": { "archived": closed.is_some(), "archive_timestamp": closed } })
    };
    Mock::given(method("GET"))
        .and(path("/guilds/g1/threads/active"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "threads": [
            thread("t1", "c1", "best of 2024", None),
            thread("p1", "f1", "drake", None),
            thread("tx", "other", "a channel that isn't imported", None),
        ] })))
        .expect(1)
        .mount(&server)
        .await;
    // Closed threads of #memes: two pages.
    Mock::given(method("GET"))
        .and(path("/channels/c1/threads/archived/public"))
        .and(query_param_is_missing("before"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "threads": [thread("t2", "c1", "old one", Some("2024-05-01T00:00:00Z"))], "has_more": true })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/c1/threads/archived/public"))
        .and(query_param("before", "2024-05-01T00:00:00Z"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "threads": [thread("t3", "c1", "older one", Some("2023-01-01T00:00:00Z"))], "has_more": false })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/channels/f1/threads/archived/public"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "threads": [], "has_more": false })))
        .expect(1)
        .mount(&server)
        .await;
    // A message in a forum post names the post as its channel.
    let mut in_post = msg(&base, "700", "drake.gif", GIF.len(), "ffffffff");
    in_post["channel_id"] = json!("p1");
    Mock::given(method("GET"))
        .and(path("/channels/p1/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([in_post])))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/cdn/drake.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(GIF)).mount(&server).await;

    let client = Client::with_base("token", &base).unwrap();
    let found = sync::discover_threads(&lib, &client).await.unwrap();
    assert_eq!(found.new, 4, "two open, two closed; the other channel's thread is not ours");
    assert_eq!(found.open, vec!["t1".to_string(), "p1".to_string()]);
    // Everything is listed: a second look asks Discord nothing (the mocks allow one call each).
    assert_eq!(sync::discover_threads(&lib, &client).await.unwrap().new, 0);

    let all = sync::all_cursors(&lib).unwrap();
    assert_eq!(all.len(), 6);
    assert!(all.iter().filter(|c| c.parent_id.is_none()).all(|c| c.threads_done));
    assert!(all.iter().filter(|c| c.parent_id.is_some()).all(|c| c.watch && !c.backfill_done));

    // The forum itself has no messages; its post is read like a channel.
    let forum = all.iter().find(|c| c.channel_id == "f1").unwrap();
    let out = sync::backfill_page(&lib, &client, forum).await.unwrap();
    assert_eq!((out.messages, out.done), (0, true));
    let post = all.iter().find(|c| c.channel_id == "p1").unwrap();
    let out = sync::backfill_page(&lib, &client, post).await.unwrap();
    assert_eq!((out.queued, out.done), (1, true));
    let item = sync::download_ref(&lib, Some(&client), pending_ref_ids(&lib)[0], false).await.unwrap().item().unwrap();
    let res = lib.search(&SearchRequest { query: "folder:#templates".into(), ..Default::default() }).unwrap();
    assert_eq!(res.items.iter().map(|i| i.id).collect::<Vec<_>>(), vec![item], "in the forum's folder, not one per post");

    // What the user sees: two channels, the forum counting its post's meme, done only when
    // every thread is.
    let shown = sync::list_cursors(&lib).unwrap();
    assert_eq!(shown.iter().map(|c| c.channel_id.as_str()).collect::<Vec<_>>(), vec!["c1", "f1"]);
    let forum = shown.iter().find(|c| c.channel_id == "f1").unwrap();
    assert_eq!((forum.found, forum.downloaded, forum.backfill_done), (1, 1, true));
    assert!(!shown.iter().find(|c| c.channel_id == "c1").unwrap().backfill_done, "its threads are still to read");

    // Unticking a channel stops its threads too; a rescan forgets them all.
    sync::set_watched_kinds(&lib, "g1", &[("c1".into(), "memes".into(), 0)]).unwrap();
    let all = sync::all_cursors(&lib).unwrap();
    assert!(!all.iter().find(|c| c.channel_id == "p1").unwrap().watch);
    assert!(all.iter().find(|c| c.channel_id == "t1").unwrap().watch);
    assert_eq!(all.iter().find(|c| c.channel_id == "f1").unwrap().kind, 15, "still known as a forum");
    sync::reset_cursor(&lib, "f1").unwrap();
    let all = sync::all_cursors(&lib).unwrap();
    assert!(!all.iter().find(|c| c.channel_id == "f1").unwrap().threads_done);
    assert!(!all.iter().find(|c| c.channel_id == "p1").unwrap().backfill_done);
}

/// A meme over the upload limit goes to the vault as a smaller copy; the library keeps the
/// full file, and the meme no longer counts as "not on Discord".
#[tokio::test]
async fn a_file_over_the_limit_goes_up_as_a_smaller_copy() {
    let server = MockServer::start().await;
    let base = server.uri();
    let (dir, lib) = lib();
    sync::save_settings(
        &lib,
        &DiscordSettings { guild_id: Some("g1".into()), vault_channel_id: Some("vault".into()), auto_upload: true, ..Default::default() },
    )
    .unwrap();
    // The full file: a GIF with padding after its end, so it is over the limit below.
    let mut big = GIF.to_vec();
    big.extend_from_slice(&[0u8; 200]);
    let f = dir.path().join("long clip.gif");
    std::fs::write(&f, &big).unwrap();
    let item = lib.add_file(&f, &Default::default()).unwrap().item_id;
    lib.add_text("", "copypasta", None, &[]).unwrap();
    let limit = GIF.len() as i64 + 50;

    let not_on_discord = |lib: &Library| -> Vec<i64> {
        lib.search(&SearchRequest { query: "is:nodiscord".into(), ..Default::default() }).unwrap().items.iter().map(|i| i.id).collect()
    };
    assert_eq!(not_on_discord(&lib), vec![item], "the text meme has no file to upload");
    assert_eq!(lib.stats().unwrap().not_on_discord, 1);
    sync::queue_uploads(&lib).unwrap();
    assert_eq!(lib.get_item(item).unwrap().upload_state.as_deref(), Some("queued"));

    Mock::given(method("GET")).and(path("/channels/vault/messages")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&server).await;
    Mock::given(method("POST"))
        .and(path("/channels/vault/messages"))
        .and(|req: &wiremock::Request| {
            let has = |needle: &[u8]| req.body.windows(needle.len()).any(|w| w == needle);
            // The copy's bytes under the original's name with the copy's ending, tagged as this meme.
            has(b"long clip.mp4") && has(b"-# ms:") && !has(&[0u8; 200])
        })
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "900", "channel_id": "vault", "content": "", "timestamp": "2024-01-01T00:00:00Z",
            "attachments": [{ "id": "a900", "filename": "long_clip.mp4", "size": GIF.len(),
                               "url": "https://cdn.discordapp.com/attachments/vault/a900/long_clip.mp4?ex=ffffffff&is=0&hm=z" }],
            "embeds": []
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = Client::with_base("token", &base).unwrap();
    // As it is, it doesn't fit.
    match sync::upload_item(&lib, &client, item, limit).await {
        Err(Failure::Permanent { error }) => assert!(error.contains("too big for Discord"), "{error}"),
        other => panic!("{other:?}"),
    }
    // A copy that is still too big is refused too.
    assert!(matches!(sync::upload_item_with(&lib, &client, item, limit, Some(&f)).await, Err(Failure::Permanent { .. })));

    let copy = dir.path().join("made smaller.mp4");
    std::fs::write(&copy, GIF).unwrap();
    sync::upload_item_with(&lib, &client, item, limit, Some(&copy)).await.unwrap();

    let d = lib.get_item(item).unwrap();
    assert_eq!(d.discord.len(), 1);
    assert!(d.discord[0].shrunk);
    assert_eq!(d.discord[0].size, GIF.len() as i64);
    assert_eq!(d.size, big.len() as i64, "the library still has the full file");
    assert_eq!(std::fs::read(d.summary.media_path.as_ref().unwrap()).unwrap(), big);
    assert!(not_on_discord(&lib).is_empty());
    assert_eq!(lib.stats().unwrap().not_on_discord, 0);
    assert!(matches!(sync::fresh_link(&lib, None, item).await.unwrap(), LinkResult::Ready { .. }));
}
