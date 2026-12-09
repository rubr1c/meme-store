//! Real-network check, run by hand: `cargo test -p meme-fetch --test live -- --ignored --nocapture`
//! Set LIVE_LINKS to space-separated links to try others, and YTDLP_DIR to a folder to use (and
//! update) the app's own yt-dlp copy there instead of the installed one.

#[tokio::test]
#[ignore]
async fn live_links() {
    let links = std::env::var("LIVE_LINKS")
        .unwrap_or_else(|_| "https://x.com/i/status/1577855540407197696 https://x.com/i/status/643211948184596480".into());
    let mut ytdlp = meme_fetch::locate_ytdlp();
    if let Ok(dir) = std::env::var("YTDLP_DIR") {
        ytdlp = Some(meme_fetch::keep_ytdlp_current(std::path::Path::new(&dir), ytdlp.as_deref()).await.unwrap());
        println!("yt-dlp: {ytdlp:?}");
    }
    let f = meme_fetch::Fetcher::new(ytdlp, None);
    let dir = tempfile::tempdir().unwrap();
    for (i, link) in links.split_whitespace().enumerate() {
        match f.fetch(link, dir.path(), &format!("live{i}")).await {
            Ok(got) => {
                for file in &got.files {
                    let len = std::fs::metadata(&file.path).map(|m| m.len()).unwrap_or(0);
                    println!("OK {link} -> {} ({len} bytes)", file.name);
                    assert!(len > 1000);
                }
                println!("   text: {:?} posted: {:?}", got.text, got.posted_at);
            }
            Err(e) => println!("FAILED {link}: {e:?}"),
        }
    }
}
