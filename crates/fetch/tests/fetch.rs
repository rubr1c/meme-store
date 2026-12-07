use meme_fetch::{FetchError, Fetcher};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";

fn fetcher(server: &MockServer) -> Fetcher {
    let mut f = Fetcher::new(None, None);
    f.syndication_base = server.uri();
    f.fxtwitter_base = server.uri();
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
