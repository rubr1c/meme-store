//! An upload that takes longer than the API read timeout must still go through: reqwest's
//! read timeout keeps running while a request body is being sent, and it used to cut off
//! every upload slower than a minute (big videos on a slow line).

use meme_discord::client::UploadProgress;
use meme_discord::Client;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FILE: usize = 2 * 1024 * 1024;

/// A server that reads the request slowly (like a slow upload line), then answers.
async fn slow_server() -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0usize;
        while total < FILE {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                return;
            }
            total += n;
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        // Drain what's left of the multipart body.
        let _ = tokio::time::timeout(Duration::from_millis(300), async {
            loop {
                if sock.read(&mut buf).await.unwrap_or(0) == 0 {
                    break;
                }
            }
        })
        .await;
        let body = r#"{"id":"77","channel_id":"vault","content":"","timestamp":"2026-12-07T17:00:00.000000+00:00","attachments":[{"id":"78","filename":"big.mp4","size":2097152,"url":"https://cdn.discordapp.com/attachments/vault/78/big.mp4"}]}"#;
        let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
        sock.write_all(head.as_bytes()).await.unwrap();
        sock.write_all(body.as_bytes()).await.unwrap();
    });
    addr
}

#[tokio::test]
async fn slow_uploads_are_not_cut_off_by_the_read_timeout() {
    let addr = slow_server().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.mp4");
    std::fs::write(&file, vec![7u8; FILE]).unwrap();

    let progress = Arc::new(UploadProgress::default());
    let client = Client::with_read_timeout("t", &format!("http://{addr}"), Duration::from_secs(1))
        .unwrap()
        .with_upload_progress(progress.clone());

    let start = Instant::now();
    let msg = client.upload("vault", &file, "big.mp4", "-# ms:abc", "msabc").await.unwrap();
    assert!(start.elapsed() > Duration::from_secs(1), "the upload should take longer than the read timeout");
    assert_eq!(msg.id, "77");
    assert_eq!(progress.total.load(Relaxed), FILE as u64);
    assert_eq!(progress.sent.load(Relaxed), FILE as u64);
}
