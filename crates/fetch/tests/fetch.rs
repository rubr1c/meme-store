use meme_fetch::{FetchError, Fetcher};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";

fn fetcher(server: &MockServer) -> Fetcher {
    let mut f = Fetcher::new(None, None);
    f.syndication_base = server.uri();
    f.fxtwitter_base = server.uri();
    f.gif_base = format!("{}/gifs", server.uri());
    f
}

#[tokio::test]
async fn downloads_the_best_video_of_an_x_post() {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/tweet-result"))
        .and(query_param("id", "1577855540407197696"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "__typename": "Tweet",
            "id_str": "1577855540407197696",
            "text": "gm now I can post video https://t.co/xyz",
            "created_at": "2022-10-06T02:00:00.000Z",
            "user": { "screen_name": "some_one" },
            "mediaDetails": [{
                "type": "video",
                "video_info": { "variants": [
                    { "content_type": "application/x-mpegURL", "url": format!("{base}/pl.m3u8") },
                    { "content_type": "video/mp4", "bitrate": 632000, "url": format!("{base}/small.mp4") },
                    { "content_type": "video/mp4", "bitrate": 2176000, "url": format!("{base}/big.mp4?tag=12") }
                ]}
            }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/big.mp4")).respond_with(ResponseTemplate::new(200).set_body_bytes(b"big video".to_vec())).mount(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let got = fetcher(&server).fetch("x.com/some_one/status/1577855540407197696?s=20", dir.path(), "link7").await.unwrap();
    assert_eq!(got.files.len(), 1);
    assert_eq!(got.files[0].name, "x_some_one_1577855540407197696.mp4");
    assert_eq!(std::fs::read(&got.files[0].path).unwrap(), b"big video");
    assert_eq!(got.text.as_deref(), Some("gm now I can post video"));
    assert_eq!(got.posted_at, Some(1665021600000));
}

#[tokio::test]
async fn hidden_posts_fall_back_to_fxtwitter_and_pick_one_photo() {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/tweet-result"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "__typename": "TweetTombstone" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/status/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "code": 200,
            "tweet": {
                "text": "two pics",
                "created_timestamp": 1700000000,
                "author": { "screen_name": "a" },
                "media": { "all": [
                    { "type": "photo", "url": format!("{base}/one.jpg?name=orig") },
                    { "type": "photo", "url": format!("{base}/two.gif?name=orig") }
                ]}
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/two.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(GIF.to_vec())).mount(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let got = fetcher(&server).fetch("https://twitter.com/a/status/42/photo/2", dir.path(), "t").await.unwrap();
    assert_eq!(got.files.len(), 1);
    assert_eq!(got.files[0].name, "x_a_42_2.gif");
    assert_eq!(got.posted_at, Some(1_700_000_000_000));
    let requests = server.received_requests().await.unwrap();
    assert!(!requests.iter().any(|r| r.url.path() == "/one.jpg"), "only the picked photo is downloaded");
}

#[tokio::test]
async fn x_down_is_temporary_but_a_post_without_media_is_not() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(503)).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let err = fetcher(&server).fetch("https://x.com/a/status/1", dir.path(), "t").await.unwrap_err();
    assert!(matches!(err, FetchError::Retry(_)), "{err:?}");

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tweet-result"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "__typename": "Tweet", "id_str": "1", "text": "just text" })))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/status/1")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    let err = fetcher(&server).fetch("https://x.com/a/status/1", dir.path(), "t").await.unwrap_err();
    assert!(matches!(err, FetchError::Failed(_)), "{err:?}");
}

#[tokio::test]
async fn direct_links_and_page_previews() {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/memes/dance.gif"))
        .respond_with(ResponseTemplate::new(200).insert_header("content-type", "image/gif").set_body_bytes(GIF.to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/view/cat"))
        .respond_with(ResponseTemplate::new(200).insert_header("content-type", "text/html; charset=utf-8").set_body_string(format!(
            r#"<html><head><meta property="og:title" content="Cat dance"><meta property="og:video" content="{base}/media/cat.mp4"></head></html>"#
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/media/cat.mp4")).respond_with(ResponseTemplate::new(200).set_body_bytes(b"cat video".to_vec())).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/blog"))
        .respond_with(ResponseTemplate::new(200).insert_header("content-type", "text/html").set_body_string("<p>words</p>"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(&server);
    let gif = f.fetch(&format!("{base}/memes/dance.gif"), dir.path(), "a").await.unwrap();
    assert_eq!(gif.files[0].name, "dance.gif");
    assert_eq!(std::fs::read(&gif.files[0].path).unwrap(), GIF);

    let page = f.fetch(&format!("{base}/view/cat"), dir.path(), "b").await.unwrap();
    assert_eq!(page.files[0].name, "cat.mp4");
    assert_eq!(page.text.as_deref(), Some("Cat dance"));

    let err = f.fetch(&format!("{base}/blog"), dir.path(), "c").await.unwrap_err();
    assert!(matches!(err, FetchError::Failed(_)), "{err:?}");
    let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("c-")).collect();
    assert!(leftovers.is_empty());
}

#[tokio::test]
async fn refuses_files_over_the_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_bytes(vec![7u8; 4096])).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let mut f = fetcher(&server);
    f.max_bytes = 1000;
    let err = f.fetch(&format!("{}/huge.mp4", server.uri()), dir.path(), "h").await.unwrap_err();
    assert!(matches!(err, FetchError::Failed(ref m) if m.contains("over")), "{err:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

fn found(base: &str, id: &str, ext: &str) -> serde_json::Value {
    json!({ "id": id, "title": format!("{id} title"), "url": format!("https://klipy.com/gifs/{id}"),
        "src": format!("{base}/{id}.{ext}"), "gif_src": format!("{base}/{id}.webp"), "width": 220, "height": 230 })
}

async fn answer(server: &MockServer, format: &str, reply: ResponseTemplate) {
    Mock::given(method("GET")).and(path("/gifs/search")).and(query_param("media_format", format)).respond_with(reply).mount(server).await;
}

#[tokio::test]
async fn gif_search_joins_the_formats_and_sends_no_login() {
    let server = MockServer::start().await;
    let base = server.uri();
    let elsewhere = json!({ "id": "bad", "title": "", "url": "", "src": "https://evil.example/x.mp4", "gif_src": "" });
    answer(&server, "mp4", ResponseTemplate::new(200).set_body_json(json!([found(&base, "cat", "mp4"), found(&base, "cat", "mp4"), elsewhere, found(&base, "dog", "mp4")]))).await;
    answer(&server, "gif", ResponseTemplate::new(200).set_body_json(json!([found(&base, "cat", "gif")]))).await;
    Mock::given(method("GET")).and(path("/cat.gif")).respond_with(ResponseTemplate::new(200).set_body_bytes(GIF.to_vec())).mount(&server).await;

    let f = fetcher(&server);
    let got = f.gif_search("sad cat & dog").await.unwrap();
    assert_eq!(got.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), ["cat", "dog"], "no repeats, no unknown sites");
    assert_eq!((got[0].mp4.clone(), got[0].gif.clone(), got[0].webp.clone()), (format!("{base}/cat.mp4"), format!("{base}/cat.gif"), format!("{base}/cat.webp")));
    assert_eq!(got[0].title, "cat title");
    assert_eq!(got[1].gif, "", "that one's .gif isn't known");
    for r in server.received_requests().await.unwrap() {
        assert!(r.headers.get("authorization").is_none());
        assert!(r.url.query_pairs().any(|(k, v)| k == "q" && v == "sad cat & dog"));
    }

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cat.gif");
    f.gif_download(&got[0].gif, &file).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), GIF);
    assert!(matches!(f.gif_download("https://evil.example/x.mp4", &file).await, Err(FetchError::Failed(_))));
}

#[tokio::test]
async fn gif_search_works_without_the_gif_addresses_and_with_no_results() {
    let server = MockServer::start().await;
    answer(&server, "mp4", ResponseTemplate::new(200).set_body_json(json!([found(&server.uri(), "cat", "mp4")]))).await;
    answer(&server, "gif", ResponseTemplate::new(500)).await;
    let got = fetcher(&server).gif_search("cat").await.unwrap();
    assert_eq!((got.len(), got[0].gif.as_str()), (1, ""));

    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/gifs/trending-gifs")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&server).await;
    assert!(fetcher(&server).gif_trending().await.unwrap().is_empty());
}

#[tokio::test]
async fn gif_search_problems_are_explained() {
    for (reply, expected) in [
        (ResponseTemplate::new(429).insert_header("retry-after", "29.4"), "try again in 30 s"),
        (ResponseTemplate::new(401), "isn't answering (Discord said 401)"),
        (ResponseTemplate::new(200).set_body_string("<html>"), "can't read"),
        (ResponseTemplate::new(200).set_body_json(json!({ "message": "gone" })), "can't read"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(reply).mount(&server).await;
        let e = fetcher(&server).gif_search("cat").await.unwrap_err().to_string();
        assert!(e.contains(expected), "{e}");
    }
}

#[tokio::test]
async fn a_short_limit_is_waited_out() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1")).up_to_n_times(2).mount(&server).await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!([found(&server.uri(), "cat", "mp4")]))).mount(&server).await;
    assert_eq!(fetcher(&server).gif_trending().await.unwrap().len(), 1);
}
