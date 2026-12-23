//! The download of big files (the picture-search models): whole, continued after a drop, and
//! from a server that doesn't continue.

use meme_fetch::download_file;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn body() -> Vec<u8> {
    (0..200_000u32).map(|i| (i % 251) as u8).collect()
}

#[tokio::test]
async fn downloads_and_reports_progress() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/m")).respond_with(ResponseTemplate::new(200).set_body_bytes(body())).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("model.onnx");
    let mut last = 0;
    download_file(&format!("{}/m", server.uri()), &dst, 200_000, |n| last = n).await.unwrap();
    assert_eq!(std::fs::read(&dst).unwrap(), body());
    assert_eq!(last, 200_000);
    assert!(!dir.path().join("model.onnx.part").exists());
    // Already there: nothing is asked of the server again.
    server.reset().await;
    download_file(&format!("{}/m", server.uri()), &dst, 200_000, |_| {}).await.unwrap();
}

#[tokio::test]
async fn goes_on_where_it_stopped() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/m"))
        .and(header("range", "bytes=50000-"))
        .respond_with(ResponseTemplate::new(206).set_body_bytes(body()[50_000..].to_vec()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("model.onnx");
    std::fs::write(dir.path().join("model.onnx.part"), &body()[..50_000]).unwrap();
    let mut first = None;
    download_file(&format!("{}/m", server.uri()), &dst, 200_000, |n| {
        first.get_or_insert(n);
    })
    .await
    .unwrap();
    assert_eq!(first, Some(50_000), "progress starts from what was there");
    assert_eq!(std::fs::read(&dst).unwrap(), body());
}

#[tokio::test]
async fn starts_over_when_the_server_sends_everything() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/m")).respond_with(ResponseTemplate::new(200).set_body_bytes(body())).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("model.onnx");
    std::fs::write(dir.path().join("model.onnx.part"), vec![9u8; 50_000]).unwrap();
    download_file(&format!("{}/m", server.uri()), &dst, 200_000, |_| {}).await.unwrap();
    assert_eq!(std::fs::read(&dst).unwrap(), body());
}

#[tokio::test]
async fn a_short_or_refused_download_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/short")).respond_with(ResponseTemplate::new(200).set_body_bytes(body()[..1000].to_vec())).mount(&server).await;
    Mock::given(method("GET")).and(path("/gone")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("model.onnx");
    let e = download_file(&format!("{}/short", server.uri()), &dst, 200_000, |_| {}).await.unwrap_err();
    assert!(e.contains("incomplete"), "{e}");
    assert!(!dst.exists());
    // What arrived is kept for the next try.
    assert_eq!(std::fs::metadata(dir.path().join("model.onnx.part")).unwrap().len(), 1000);
    let e = download_file(&format!("{}/gone", server.uri()), &dst, 200_000, |_| {}).await.unwrap_err();
    assert!(e.contains("404"), "{e}");
}
