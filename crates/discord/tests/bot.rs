//! The bot's commands against a mock Discord: `/meme` suggestions, sending, the private
//! preview with its buttons, "Save to Meme Store", the inbox channel and command sign-up.

use meme_core::library::AddOptions;
use meme_core::{ItemPatch, Library};
use meme_discord::bot::{self, BotInfo, BotSettings, Sessions};
use meme_discord::sync::{self, DiscordSettings};
use meme_discord::Client;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
const GIF2: &[u8] = b"GIF89a\x02\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x02\x00\x01\x00\x00\x02\x02D\x01\x00;";

struct World {
    _dir: tempfile::TempDir,
    lib: Library,
    server: MockServer,
    client: Client,
    info: BotInfo,
    sessions: Sessions,
    /// A GIF on Discord titled "funny cat", one on Discord whose picture says "cat on a
    /// keyboard", a text meme, and a GIF that is not on Discord.
    cat: i64,
    keyboard: i64,
    text: i64,
}

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open(dir.path().join("lib")).unwrap();
    let server = MockServer::start().await;
    let client = Client::with_base("tok", &server.uri()).unwrap();
    sync::save_settings(&lib, &DiscordSettings { guild_id: Some("g1".into()), vault_channel_id: Some("vault".into()), ..Default::default() }).unwrap();

    let add = |name: &str, bytes: &[u8]| {
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        lib.add_file(&p, &AddOptions::default()).unwrap().item_id
    };
    let cat = add("a.gif", GIF);
    let keyboard = add("b.gif", GIF2);
    lib.update_item(cat, &ItemPatch { title: Some("funny cat".into()), ..Default::default() }).unwrap();
    lib.set_ocr(keyboard, "cat on a keyboard", "test", None).unwrap();
    let text = lib.add_text("copypasta", "the whole cat copypasta @everyone", None, &[]).unwrap();
    for (item, file) in [(cat, "a.gif"), (keyboard, "b.gif")] {
        lib.conn()
            .execute(
                "INSERT INTO discord_refs(item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at)
                 VALUES (?1, 'g1', 'vault', ?2, ?3, ?4, 10, ?5, NULL, 'uploaded', 0)",
                rusqlite::params![item, format!("m{item}"), format!("a{item}"), file, format!("https://cdn.example/{file}")],
            )
            .unwrap();
    }

    Mock::given(method("POST")).and(path_regex("^/interactions/.+/callback$")).respond_with(ResponseTemplate::new(204)).mount(&server).await;
    let info = BotInfo { app_id: "app1".into(), owners: vec!["owner".into()], user_install: true };
    World { _dir: dir, lib, server, client, info, sessions: Sessions::default(), cat, keyboard, text }
}

impl World {
    async fn handle(&self, it: Value) -> bot::Handled {
        bot::handle(&self.lib, &self.client, &self.info, &self.sessions, &it).await
    }

    /// Bodies of the answers sent for interaction `id`, in order.
    async fn answers(&self, id: &str) -> Vec<Value> {
        let want = format!("/interactions/{id}/");
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().starts_with(&want))
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }
}

fn slash(id: &str, user: &str, value: &str) -> Value {
    json!({ "id": id, "token": format!("tok-{id}"), "type": 2, "user": { "id": user },
            "data": { "name": "meme", "type": 1, "options": [{ "name": "search", "type": 3, "value": value }] } })
}

fn typing(id: &str, user: &str, value: &str) -> Value {
    json!({ "id": id, "token": format!("tok-{id}"), "type": 4, "user": { "id": user },
            "data": { "name": "meme", "type": 1, "options": [{ "name": "search", "type": 3, "value": value, "focused": true }] } })
}

fn button(id: &str, custom: &str) -> Value {
    json!({ "id": id, "token": format!("tok-{id}"), "type": 3, "user": { "id": "owner" }, "data": { "custom_id": custom, "component_type": 2 } })
}

#[tokio::test]
async fn suggestions_name_memes_by_title_and_picture_text() {
    let w = world().await;
    w.handle(typing("i1", "owner", "cat")).await;
    let a = w.answers("i1").await;
    assert_eq!(a[0]["type"], 8);
    let choices = a[0]["data"]["choices"].as_array().unwrap().clone();
    let by_value = |v: String| choices.iter().find(|c| c["value"] == v).unwrap_or_else(|| panic!("{v} missing in {choices:?}"))["name"].as_str().unwrap().to_string();
    assert!(by_value(format!("#{}", w.cat)).contains("funny cat"));
    assert!(by_value(format!("#{}", w.keyboard)).contains("cat on a keyboard"), "untitled memes are named by the words on them");
    assert!(by_value(format!("#{}", w.text)).contains("copypasta"));
    assert!(choices.iter().all(|c| c["name"].as_str().unwrap().encode_utf16().count() <= 100));

    // A long name full of emoji still fits Discord's limit, which counts an emoji as two.
    w.lib.update_item(w.cat, &ItemPatch { title: Some("cat ".to_string() + &"😹".repeat(90)), ..Default::default() }).unwrap();
    w.handle(typing("i3", "owner", "cat")).await;
    let names: Vec<String> = w.answers("i3").await[0]["data"]["choices"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect();
    assert!(names.iter().any(|n| n.ends_with('…')), "{names:?}");
    assert!(names.iter().all(|n| n.encode_utf16().count() <= 100), "{names:?}");

    // A stranger gets no look into the library, even from the suggestions.
    w.handle(typing("i2", "stranger", "cat")).await;
    assert_eq!(w.answers("i2").await[0]["data"]["choices"], json!([]));
}

#[tokio::test]
async fn picking_a_suggestion_posts_the_link_and_counts_as_use() {
    let w = world().await;
    let h = w.handle(slash("i1", "owner", &format!("#{}", w.cat))).await;
    assert!(h.log.contains("sent"), "{}", h.log);
    let a = w.answers("i1").await;
    assert_eq!(a.len(), 1);
    assert_eq!(a[0]["type"], 4);
    assert_eq!(a[0]["data"]["content"], "https://cdn.example/a.gif");
    assert!(a[0]["data"]["flags"].is_null(), "posted for everyone in the chat");
    let used: Option<i64> = w.lib.conn().query_row("SELECT last_used_at FROM items WHERE id = ?1", [w.cat], |r| r.get(0)).unwrap();
    assert!(used.is_some());

    // A text meme is posted as its words, and can't ping anyone.
    w.handle(slash("i2", "owner", &format!("#{}", w.text))).await;
    let a = w.answers("i2").await;
    assert_eq!(a[0]["data"]["content"], "the whole cat copypasta @everyone");
    assert_eq!(a[0]["data"]["allowed_mentions"]["parse"], json!([]));

    // A meme in the trash is not sent.
    w.lib.trash_items(&[w.cat]).unwrap();
    w.handle(slash("i3", "owner", &format!("#{}", w.cat))).await;
    let a = w.answers("i3").await;
    assert_eq!(a[0]["data"]["flags"], 64);
}

#[tokio::test]
async fn only_the_owner_unless_the_server_is_let_in() {
    let w = world().await;
    let mut it = slash("i1", "friend", &format!("#{}", w.cat));
    it["guild_id"] = json!("g1");
    it["member"] = json!({ "user": { "id": "friend" } });
    it.as_object_mut().unwrap().remove("user");
    w.handle(it.clone()).await;
    let a = w.answers("i1").await;
    assert_eq!(a[0]["data"]["flags"], 64);
    assert!(a[0]["data"]["content"].as_str().unwrap().contains("private"));

    bot::save_bot_settings(&w.lib, &BotSettings { on: true, everyone: true, inbox_channel_id: None }).unwrap();
    it["id"] = json!("i2");
    w.handle(it.clone()).await;
    assert_eq!(w.answers("i2").await[0]["data"]["content"], "https://cdn.example/a.gif");

    // Being let in covers the user's own server only.
    it["id"] = json!("i3");
    it["guild_id"] = json!("elsewhere");
    w.handle(it).await;
    assert_eq!(w.answers("i3").await[0]["data"]["flags"], 64);
}

#[tokio::test]
async fn plain_words_open_a_private_preview_to_page_through_and_send() {
    let w = world().await;
    Mock::given(method("DELETE")).and(path("/webhooks/app1/tok-i1/messages/@original")).respond_with(ResponseTemplate::new(204)).expect(1).mount(&w.server).await;

    w.handle(slash("i1", "owner", "cat")).await;
    let first = w.answers("i1").await.remove(0);
    assert_eq!(first["type"], 4);
    assert_eq!(first["data"]["flags"], 64, "only the user sees the preview");
    assert!(first["data"]["content"].as_str().unwrap().starts_with("**1 of 3**"), "{first}");
    let buttons = first["data"]["components"][0]["components"].as_array().unwrap().clone();
    assert_eq!(buttons[0]["disabled"], true, "no going back from the first");
    assert_eq!(buttons[1]["label"], "Send");
    let next = buttons[2]["custom_id"].as_str().unwrap().to_string();

    // ▶ changes the preview in place.
    w.handle(button("i2", &next)).await;
    let second = w.answers("i2").await.remove(0);
    assert_eq!(second["type"], 7);
    assert!(second["data"]["content"].as_str().unwrap().starts_with("**2 of 3**"));
    let send = second["data"]["components"][0]["components"][1]["custom_id"].as_str().unwrap().to_string();

    // Send posts the meme for everyone and takes the preview away.
    let h = w.handle(button("i3", &send)).await;
    assert!(h.log.contains("sent"), "{}", h.log);
    let sent = w.answers("i3").await.remove(0);
    assert_eq!(sent["type"], 4);
    assert!(sent["data"]["flags"].is_null());
    let content = sent["data"]["content"].as_str().unwrap();
    assert!(content.starts_with("https://cdn.example/") || content.contains("copypasta"), "{content}");

    // Its buttons no longer do anything but say so.
    w.handle(button("i4", &next)).await;
    let gone = w.answers("i4").await.remove(0);
    assert_eq!(gone["type"], 7);
    assert!(gone["data"]["content"].as_str().unwrap().contains("run out"));

    // Nothing matching: a private note, no preview.
    w.handle(slash("i5", "owner", "zebra")).await;
    let none = w.answers("i5").await.remove(0);
    assert!(none["data"]["content"].as_str().unwrap().contains("Nothing found"));
    assert_eq!(none["data"]["flags"], 64);
}

fn save_command(id: &str, user: &str, guild: Option<&str>, message: Value) -> Value {
    let mid = message["id"].as_str().unwrap().to_string();
    let mut it = json!({ "id": id, "token": format!("tok-{id}"), "type": 2, "user": { "id": user },
        "data": { "name": bot::SAVE_COMMAND, "type": 3, "target_id": mid, "resolved": { "messages": { mid.clone(): message } } } });
    if let Some(g) = guild {
        it["guild_id"] = json!(g);
    }
    it
}

fn message(id: &str, channel: &str, content: &str, files: &[(&str, &str)]) -> Value {
    let attachments: Vec<Value> = files
        .iter()
        .map(|(aid, url)| json!({ "id": aid, "filename": url.rsplit('/').next().unwrap(), "size": 35, "url": url, "content_type": "image/gif" }))
        .collect();
    json!({ "id": id, "channel_id": channel, "content": content, "timestamp": "2026-12-20T10:00:00Z",
            "attachments": attachments, "embeds": [], "author": { "id": "u1", "username": "someone" } })
}

fn jobs_of(lib: &Library, kind: &str) -> Vec<Value> {
    let conn = lib.conn();
    let mut s = conn.prepare("SELECT payload FROM jobs WHERE kind = ?1 ORDER BY id").unwrap();
    s.query_map([kind], |r| r.get::<_, String>(0)).unwrap().map(|p| serde_json::from_str(&p.unwrap()).unwrap()).collect()
}

#[tokio::test]
async fn saving_from_the_own_server_keeps_the_discord_copy_and_files_nowhere() {
    let w = world().await;
    let url = format!("{}/cdn/new.gif", w.server.uri());
    Mock::given(method("GET")).and(path("/cdn/new.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(b"GIF89a\x03\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x03\x00\x01\x00\x00\x02\x02D\x01\x00;".to_vec())).mount(&w.server).await;

    let h = w.handle(save_command("i1", "owner", Some("g1"), message("900", "c5", "", &[("att900", &url)]))).await;
    assert!(h.queued);
    let a = w.answers("i1").await.remove(0);
    assert_eq!(a["data"]["flags"], 64);
    assert_eq!(a["data"]["content"], "Saving 1 meme to Meme Store.");

    let job = jobs_of(&w.lib, "download").pop().unwrap();
    assert_eq!(job["unfiled"], true);
    assert_eq!(job["force"], true, "a meme saved by hand ignores the size limit");
    let ref_id = job["ref_id"].as_i64().unwrap();
    let item = sync::download_ref_to(&w.lib, Some(&w.client), ref_id, true, true).await.unwrap().item().unwrap();
    let detail = w.lib.get_item(item).unwrap();
    assert!(detail.folders.is_empty(), "no `Discord › #channel` folder for saved memes");
    assert_eq!(detail.discord.len(), 1, "it points at the message it came from");
    assert!(jobs_of(&w.lib, "fetch").is_empty(), "nothing to upload: Discord already has it");

    // Saving it again says so.
    w.handle(save_command("i2", "owner", Some("g1"), message("900", "c5", "", &[("att900", &url)]))).await;
    assert_eq!(w.answers("i2").await[0]["data"]["content"], "Already in Meme Store.");

    // Out of the trash again when saved once more.
    w.lib.trash_items(&[item]).unwrap();
    w.handle(save_command("i3", "owner", Some("g1"), message("900", "c5", "", &[("att900", &url)]))).await;
    assert!(!w.lib.is_trashed(item).unwrap());
}

#[tokio::test]
async fn saving_from_elsewhere_fetches_the_file_as_a_new_meme() {
    let w = world().await;
    // Another server: the message isn't the user's, so the file is fetched (and then goes
    // to the vault like any new meme) instead of being linked.
    w.handle(save_command("i1", "owner", Some("other"), message("901", "c7", "look at this", &[("att901", "https://cdn.discordapp.com/attachments/7/901/x.gif?ex=1&is=2&hm=3")]))).await;
    let job = jobs_of(&w.lib, "fetch").pop().unwrap();
    assert_eq!(job["url"], "https://cdn.discordapp.com/attachments/7/901/x.gif?ex=1&is=2&hm=3");
    assert_eq!(job["note"], "look at this\n\nhttps://discord.com/channels/other/c7/901");
    let refs: i64 = w.lib.conn().query_row("SELECT COUNT(*) FROM discord_refs WHERE message_id = '901'", [], |r| r.get(0)).unwrap();
    assert_eq!(refs, 0);

    // A DM with only a link: the link is fetched (X posts, video pages).
    w.handle(save_command("i2", "owner", None, message("902", "dm1", "<https://x.com/a/status/123>", &[]))).await;
    assert_eq!(jobs_of(&w.lib, "fetch").pop().unwrap()["url"], "https://x.com/a/status/123");
    assert_eq!(w.answers("i2").await[0]["data"]["content"], "Saving 1 meme to Meme Store.");

    // Nothing in the message.
    w.handle(save_command("i3", "owner", None, message("903", "dm1", "just words", &[]))).await;
    assert!(w.answers("i3").await[0]["data"]["content"].as_str().unwrap().starts_with("Nothing to save"));

    // Only the owner adds to the library, even when the server may search it.
    bot::save_bot_settings(&w.lib, &BotSettings { on: true, everyone: true, inbox_channel_id: None }).unwrap();
    let before = jobs_of(&w.lib, "fetch").len();
    w.handle(save_command("i4", "friend", Some("g1"), message("904", "c5", "", &[("att904", "https://cdn.example/y.gif")]))).await;
    assert!(w.answers("i4").await[0]["data"]["content"].as_str().unwrap().contains("Only the owner"));
    assert_eq!(jobs_of(&w.lib, "fetch").len(), before);
    assert!(jobs_of(&w.lib, "download").is_empty());
}

#[tokio::test]
async fn inbox_adds_what_is_posted_after_it_was_chosen() {
    let w = world().await;
    bot::save_bot_settings(&w.lib, &BotSettings { on: true, everyone: false, inbox_channel_id: Some("inbox".into()) }).unwrap();
    let old = message("100", "inbox", "", &[("att100", "https://cdn.example/old.gif")]);
    Mock::given(method("GET")).and(path("/channels/inbox/messages")).and(wiremock::matchers::query_param_is_missing("after")).respond_with(ResponseTemplate::new(200).set_body_json(json!([old]))).mount(&w.server).await;

    // Choosing the channel doesn't pull in what was already there.
    assert_eq!(bot::poll_inbox(&w.lib, &w.client).await.unwrap(), 0);
    assert!(jobs_of(&w.lib, "download").is_empty());

    let mut from_bot = message("102", "inbox", "", &[("att102", "https://cdn.example/backup.gif")]);
    from_bot["author"] = json!({ "id": "app1", "username": "bot", "bot": true });
    let new = message("101", "inbox", "", &[("att101", "https://cdn.example/new.gif")]);
    let link = message("103", "inbox", "https://x.com/a/status/55", &[]);
    Mock::given(method("GET")).and(path("/channels/inbox/messages")).and(query_param("after", "100")).respond_with(ResponseTemplate::new(200).set_body_json(json!([link, from_bot, new]))).mount(&w.server).await;
    Mock::given(method("GET")).and(path("/channels/inbox/messages")).and(query_param("after", "103")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&w.server).await;
    Mock::given(method("PUT")).and(path_regex("^/channels/inbox/messages/(101|103)/reactions/.+/@me$")).respond_with(ResponseTemplate::new(204)).expect(2).mount(&w.server).await;

    assert_eq!(bot::poll_inbox(&w.lib, &w.client).await.unwrap(), 2);
    let downloads = jobs_of(&w.lib, "download");
    assert_eq!(downloads.len(), 1, "the bot's own post is not a meme sent in");
    assert_eq!(downloads[0]["unfiled"], true);
    let att: String = w.lib.conn().query_row("SELECT attachment_id FROM discord_refs WHERE id = ?1", [downloads[0]["ref_id"].as_i64().unwrap()], |r| r.get(0)).unwrap();
    assert_eq!(att, "att101");
    assert_eq!(jobs_of(&w.lib, "fetch")[0]["url"], "https://x.com/a/status/55", "a link posted in the inbox is fetched");

    // Nothing new: nothing happens twice.
    assert_eq!(bot::poll_inbox(&w.lib, &w.client).await.unwrap(), 0);
    assert_eq!(jobs_of(&w.lib, "download").len(), 1);
}

#[tokio::test]
async fn commands_are_signed_up_once_and_user_install_can_be_switched_on() {
    let w = world().await;
    let app = json!({ "id": "app1", "owner": { "id": "owner" }, "integration_types_config": { "0": {} } });
    Mock::given(method("GET")).and(path("/applications/@me")).respond_with(ResponseTemplate::new(200).set_body_json(app.clone())).up_to_n_times(3).mount(&w.server).await;
    Mock::given(method("PUT")).and(path("/applications/app1/commands")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).expect(2).mount(&w.server).await;

    let info = bot::prepare(&w.lib, &w.client).await.unwrap();
    assert_eq!(info, BotInfo { app_id: "app1".into(), owners: vec!["owner".into()], user_install: false });
    bot::prepare(&w.lib, &w.client).await.unwrap(); // same list: not sent again

    // Switching user install on changes the application, then offers the commands everywhere.
    let mut with_user = app.clone();
    with_user["integration_types_config"]["1"] = json!({});
    Mock::given(method("PATCH")).and(path("/applications/@me")).respond_with(ResponseTemplate::new(200).set_body_json(with_user.clone())).expect(1).mount(&w.server).await;
    Mock::given(method("GET")).and(path("/applications/@me")).respond_with(ResponseTemplate::new(200).set_body_json(with_user)).mount(&w.server).await;
    let info = bot::enable_user_install(&w.lib, &w.client).await.unwrap();
    assert!(info.user_install);
    assert!(info.install_url().contains("client_id=app1&integration_type=1"));

    let sent: Vec<Value> = w.server.received_requests().await.unwrap().iter().filter(|r| r.method.as_str() == "PUT").map(|r| serde_json::from_slice(&r.body).unwrap()).collect();
    assert_eq!(sent[0][0]["integration_types"], json!([0]));
    assert_eq!(sent[1][0]["integration_types"], json!([0, 1]));
    assert_eq!(sent[1][0]["contexts"], json!([0, 1, 2]), "also in DMs and other people's servers");
    assert_eq!(sent[1][1]["name"], "Save to Meme Store");
    let patch: Value = w.server.received_requests().await.unwrap().iter().find(|r| r.method.as_str() == "PATCH").map(|r| serde_json::from_slice(&r.body).unwrap()).unwrap();
    assert!(patch["integration_types_config"]["0"].is_object(), "the server install stays");
    assert!(patch["integration_types_config"]["1"].is_object());
}
