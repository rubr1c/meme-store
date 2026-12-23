//! Download memes from links: X / Twitter posts, direct picture and video links, and (when
//! yt-dlp is installed) most video sites. Nothing here touches the library: the caller stores
//! the files that come back.
//!
//! X posts are read from X's public embed data first (no login, no tools needed), then from
//! the fxtwitter mirror (it also sees posts the embed data hides, e.g. ones marked sensitive),
//! then with yt-dlp.

pub mod gifs;
pub mod templates;

use futures_util::StreamExt;
use reqwest::header::CONTENT_TYPE;
use reqwest::{StatusCode, Url};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
/// A download that receives nothing for this long is abandoned (and retried later).
const STALL: Duration = Duration::from_secs(60);
pub const DEFAULT_MAX_BYTES: u64 = 500 * 1024 * 1024;
const MAX_PAGE: usize = 2 * 1024 * 1024;
const YTDLP_TIMEOUT: Duration = Duration::from_secs(20 * 60);

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// Probably temporary (no connection, server busy): worth trying again later.
    #[error("{0}")]
    Retry(String),
    /// Trying again won't help (nothing to download, deleted post, not a link).
    #[error("{0}")]
    Failed(String),
}
use FetchError::{Failed, Retry};

#[derive(Debug, Clone)]
pub struct FetchedFile {
    /// Temp file holding the download; the caller moves it into the library.
    pub path: PathBuf,
    /// A readable file name for the meme, e.g. `x_someone_1577855540407197696.mp4`.
    pub name: String,
}

/// A part of a video: from `start_ms` to `end_ms` (None: to the end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
}

impl Part {
    /// None when there is nothing to cut (from the start to the end) or the range is empty.
    pub fn new(start_ms: Option<i64>, end_ms: Option<i64>) -> Option<Part> {
        let start_ms = start_ms.unwrap_or(0).max(0);
        match end_ms {
            None if start_ms == 0 => None,
            Some(e) if e <= start_ms => None,
            _ => Some(Part { start_ms, end_ms }),
        }
    }

    /// yt-dlp's `--download-sections` value, e.g. `*83.5-95` or `*83.5-inf`.
    fn section(&self) -> String {
        let secs = |ms: i64| format!("{}", ms as f64 / 1000.0);
        match self.end_ms {
            Some(e) => format!("*{}-{}", secs(self.start_ms), secs(e)),
            None => format!("*{}-inf", secs(self.start_ms)),
        }
    }

    /// For people, e.g. `1:23 to 1:35` or `from 1:23`.
    pub fn label(&self) -> String {
        let t = |ms: i64| {
            let s = ms / 1000;
            let tenth = (ms % 1000) / 100;
            let frac = if tenth > 0 { format!(".{tenth}") } else { String::new() };
            if s >= 3600 { format!("{}:{:02}:{:02}{frac}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}{frac}", s / 60, s % 60) }
        };
        match self.end_ms {
            Some(e) => format!("{} to {}", t(self.start_ms), t(e)),
            None => format!("from {}", t(self.start_ms)),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Fetched {
    /// Only the asked part was downloaded (yt-dlp cut it): there is nothing left to cut.
    pub clipped: bool,
    pub files: Vec<FetchedFile>,
    /// Post text or video title, when the site gives one.
    pub text: Option<String>,
    /// When the post was made (ms since 1970), if known.
    pub posted_at: Option<i64>,
}

pub struct Fetcher {
    http: reqwest::Client,
    pub syndication_base: String,
    pub fxtwitter_base: String,
    pub gif_base: String,
    pub template_base: String,
    /// Swapped for the app's own, kept-current copy once it is ready (see [`keep_ytdlp_current`]).
    ytdlp: std::sync::RwLock<Option<PathBuf>>,
    pub ffmpeg: Option<PathBuf>,
    pub max_bytes: u64,
}

impl Fetcher {
    pub fn new(ytdlp: Option<PathBuf>, ffmpeg: Option<PathBuf>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(30))
            .build()
            .expect("http client");
        Fetcher {
            http,
            syndication_base: "https://cdn.syndication.twimg.com".into(),
            fxtwitter_base: "https://api.fxtwitter.com".into(),
            gif_base: gifs::GIF_BASE.into(),
            template_base: templates::TEMPLATE_BASE.into(),
            ytdlp: std::sync::RwLock::new(ytdlp),
            ffmpeg,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }

    /// The yt-dlp used for video sites.
    pub fn ytdlp_path(&self) -> Option<PathBuf> {
        self.ytdlp.read().unwrap().clone()
    }

    pub fn set_ytdlp(&self, path: Option<PathBuf>) {
        *self.ytdlp.write().unwrap() = path;
    }

    /// Download whatever the link points at into `dir`. Temp files are named `<tag>-…`.
    pub async fn fetch(&self, link: &str, dir: &Path, tag: &str) -> Result<Fetched, FetchError> {
        self.fetch_part(link, dir, tag, None).await
    }

    /// [`fetch`](Self::fetch), wanting only a part of the video. Video sites give just that
    /// part (`Fetched::clipped`); anything else arrives whole and is left for the caller to cut.
    pub async fn fetch_part(&self, link: &str, dir: &Path, tag: &str, part: Option<Part>) -> Result<Fetched, FetchError> {
        let url = normalize_link(link).ok_or_else(|| Failed(format!("not a link: {link}")))?;
        tokio::fs::create_dir_all(dir).await.map_err(|e| Retry(format!("temp folder: {e}")))?;
        let result = match tweet_ref(&url) {
            Some(post) => self.fetch_tweet(&post, &url, dir, tag, part).await,
            None => self.fetch_other(&url, dir, tag, part).await,
        };
        if result.is_err() {
            cleanup(dir, tag).await;
        }
        result
    }

    // ------------------------------------------------------------------ X / Twitter

    async fn fetch_tweet(&self, post: &PostRef, url: &Url, dir: &Path, tag: &str, part: Option<Part>) -> Result<Fetched, FetchError> {
        let mut temporary = Vec::new();
        let mut found = None;
        let sources = [
            format!("{}/tweet-result?id={}&token={}&lang=en", self.syndication_base, post.id, syndication_token(&post.id)),
            format!("{}/status/{}", self.fxtwitter_base, post.id),
        ];
        for (i, api) in sources.iter().enumerate() {
            match self.get_json(api).await {
                Ok(Some(v)) => {
                    let parsed = if i == 0 { parse_syndication(&v) } else { parse_fx(&v) };
                    if let Some(p) = parsed.filter(|p| !p.media.is_empty()) {
                        found = Some(p);
                        break;
                    }
                }
                Ok(None) | Err(Failed(_)) => {}
                Err(Retry(e)) => temporary.push(e),
            }
        }
        let Some(p) = found else {
            if let Some(exe) = self.ytdlp_path() {
                return self.ytdlp(&exe, url.as_str(), dir, tag, part).await;
            }
            return Err(if temporary.len() == sources.len() {
                Retry(format!("couldn't reach X: {}", temporary.join("; ")))
            } else {
                Failed("no video or picture in that post (it may be deleted, private or text only)".into())
            });
        };

        let total = p.media.len();
        let wanted: Vec<(usize, String)> = match post.index.filter(|n| *n <= total) {
            Some(n) => vec![(n, p.media[n - 1].clone())],
            None => p.media.into_iter().enumerate().map(|(i, m)| (i + 1, m)).collect(),
        };
        let user = safe_name(&p.user);
        let mut files = Vec::new();
        for (n, media) in wanted {
            let ext = ext_from_url(&media).unwrap_or("mp4");
            let name = if total > 1 { format!("x_{user}_{}_{n}.{ext}", post.id) } else { format!("x_{user}_{}.{ext}", post.id) };
            let path = dir.join(format!("{tag}-{n}.part"));
            self.download(&media, &path).await?;
            files.push(FetchedFile { path, name });
        }
        Ok(Fetched { clipped: false, files, text: Some(p.text).filter(|t| !t.is_empty()), posted_at: p.posted_at })
    }

    async fn get_json(&self, url: &str) -> Result<Option<Value>, FetchError> {
        let resp = self.send(url).await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(status_error(status, "reading the post"));
        }
        let body = read_text(resp, MAX_PAGE).await?;
        Ok(serde_json::from_str(&body).ok())
    }

    // ------------------------------------------------------------------ other links

    async fn fetch_other(&self, url: &Url, dir: &Path, tag: &str, part: Option<Part>) -> Result<Fetched, FetchError> {
        let mut page: Option<(Url, String)> = None;
        let mut open_error = None;
        match self.send(url.as_str()).await {
            Ok(resp) if resp.status().is_success() => {
                let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
                if is_page(&ct) {
                    let at = resp.url().clone();
                    page = Some((at, read_text(resp, MAX_PAGE).await?));
                } else {
                    // A picture or video (or a file we'll check when storing it).
                    let name = file_name_from_url(resp.url());
                    let path = dir.join(format!("{tag}-1.part"));
                    self.save_body(resp, &path).await?;
                    return Ok(Fetched { files: vec![FetchedFile { path, name }], ..Default::default() });
                }
            }
            Ok(resp) => open_error = Some(status_error(resp.status(), "opening the link")),
            Err(e) => open_error = Some(e),
        }

        // Video sites (TikTok, Instagram, Reddit, YouTube…): yt-dlp knows them.
        let mut ytdlp_error = None;
        if let Some(exe) = self.ytdlp_path() {
            match self.ytdlp(&exe, url.as_str(), dir, tag, part).await {
                Ok(f) => return Ok(f),
                Err(Retry(e)) => return Err(Retry(e)),
                // A site yt-dlp doesn't know: maybe the page itself previews a picture.
                Err(Failed(e)) if e.to_ascii_lowercase().contains("unsupported url") => ytdlp_error = Some(Failed(e)),
                // A video site where the download failed: don't settle for its thumbnail.
                Err(e) => return Err(e),
            }
        }

        // Plain pages that preview a picture or video (og:video / og:image).
        if let Some((at, html)) = &page {
            if let Some(media) = page_media(html, at) {
                let name = file_name_from_url(&media);
                let path = dir.join(format!("{tag}-1.part"));
                self.download(media.as_str(), &path).await?;
                return Ok(Fetched { clipped: false, files: vec![FetchedFile { path, name }], text: page_title(html), posted_at: None });
            }
        }

        Err(match (open_error, ytdlp_error) {
            (Some(Retry(e)), _) => Retry(e),
            (_, Some(e)) => e,
            (Some(e), None) => e,
            (None, None) if self.ytdlp_path().is_none() => {
                Failed("no picture or video found on that page (install yt-dlp to download from video sites)".into())
            }
            (None, None) => Failed("no picture or video found on that page".into()),
        })
    }

    async fn ytdlp(&self, exe: &Path, url: &str, dir: &Path, tag: &str, part: Option<Part>) -> Result<Fetched, FetchError> {
        let template = dir.join(format!("{tag}-%(id).60B.%(ext)s"));
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args([
            "--ignore-config",
            "--no-playlist",
            "--no-progress",
            "--no-warnings",
            "--no-mtime",
            "--restrict-filenames",
            "--encoding",
            "utf-8",
            "--socket-timeout",
            "30",
            "--retries",
            "3",
            // H.264 first: it plays inline in Discord everywhere.
            "-f",
            "bv*[vcodec^=avc]+ba[ext=m4a]/b[vcodec^=avc]/bv*+ba/b",
            "--merge-output-format",
            "mp4",
        ]);
        match part {
            // Only that part is downloaded, cut exactly (which re-encodes it). The size limit
            // is about the whole video, so it can't be asked for here.
            Some(p) => {
                cmd.arg("--download-sections").arg(p.section()).arg("--force-keyframes-at-cuts");
            }
            None => {
                cmd.arg("--max-filesize").arg(self.max_bytes.to_string());
            }
        }
        cmd.args(["--no-simulate", "--print", "after_move:filepath", "--print", "after_move:%(timestamp)s", "--print", "after_move:title"]);
        if let Some(ff) = &self.ffmpeg {
            cmd.arg("--ffmpeg-location").arg(ff);
        }
        cmd.arg("-o").arg(&template).arg("--").arg(url);
        cmd.env("PYTHONIOENCODING", "utf-8")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // no console window

        let out = tokio::time::timeout(YTDLP_TIMEOUT, cmd.output())
            .await
            .map_err(|_| Retry("yt-dlp took over 20 minutes".into()))?
            .map_err(|e| Failed(format!("couldn't run yt-dlp: {e}")))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let msg = stderr
                .lines()
                .rev()
                .find(|l| l.contains("ERROR"))
                .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
                .unwrap_or("yt-dlp failed");
            return Err(classify_ytdlp(msg.trim().trim_start_matches("ERROR:").trim()));
        }
        let mut lines = stdout.lines();
        let path = lines
            .next()
            .map(|l| PathBuf::from(l.trim()))
            .filter(|p| p.is_file())
            .ok_or_else(|| Failed("yt-dlp downloaded nothing (the video may be over the 500 MB limit)".into()))?;
        let posted_at = lines.next().and_then(|l| l.trim().parse::<i64>().ok()).map(|s| s * 1000);
        let title: String = lines.collect::<Vec<_>>().join("\n").trim().to_string();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().trim_start_matches(&format!("{tag}-")).to_string())
            .unwrap_or_else(|| "video.mp4".into());
        if part.is_some() && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > self.max_bytes {
            let _ = std::fs::remove_file(&path);
            return Err(Failed(format!("that part is over the {} MB limit", self.max_bytes / 1_048_576)));
        }
        Ok(Fetched {
            clipped: part.is_some(),
            files: vec![FetchedFile { path, name }],
            text: Some(title).filter(|t| !t.is_empty() && t != "NA"),
            posted_at,
        })
    }

    // ------------------------------------------------------------------ http

    async fn send(&self, url: &str) -> Result<reqwest::Response, FetchError> {
        tokio::time::timeout(STALL, self.http.get(url).send())
            .await
            .map_err(|_| Retry("no answer for 60 s".into()))?
            .map_err(|e| Retry(format!("{}", without_url(e))))
    }

    async fn download(&self, url: &str, path: &Path) -> Result<(), FetchError> {
        let resp = self.send(url).await?;
        if !resp.status().is_success() {
            return Err(status_error(resp.status(), "downloading"));
        }
        self.save_body(resp, path).await
    }

    async fn save_body(&self, resp: reqwest::Response, path: &Path) -> Result<(), FetchError> {
        let too_big = || Failed(format!("the file is over {} MB", self.max_bytes / (1024 * 1024)));
        if resp.content_length().is_some_and(|n| n > self.max_bytes) {
            return Err(too_big());
        }
        let disk = |e: std::io::Error| Retry(format!("saving: {e}"));
        let mut file = tokio::fs::File::create(path).await.map_err(disk)?;
        let mut stream = resp.bytes_stream();
        let mut total = 0u64;
        let result = async {
            loop {
                let next = tokio::time::timeout(STALL, stream.next())
                    .await
                    .map_err(|_| Retry("download stalled: nothing received for 60 s".into()))?;
                let Some(chunk) = next else { break };
                let chunk = chunk.map_err(|e| Retry(format!("download interrupted: {}", without_url(e))))?;
                total += chunk.len() as u64;
                if total > self.max_bytes {
                    return Err(too_big());
                }
                file.write_all(&chunk).await.map_err(disk)?;
            }
            file.flush().await.map_err(disk)?;
            if total == 0 {
                return Err(Failed("the link gave an empty file".into()));
            }
            Ok(())
        }
        .await;
        drop(file);
        if result.is_err() {
            let _ = tokio::fs::remove_file(path).await;
        }
        result
    }
}

fn without_url(e: reqwest::Error) -> reqwest::Error {
    e.without_url()
}

fn status_error(status: StatusCode, what: &str) -> FetchError {
    let code = status.as_u16();
    if code == 408 || code == 429 || status.is_server_error() {
        Retry(format!("{what}: the server is busy ({code})"))
    } else if code == 404 || code == 410 {
        Failed(format!("{what}: not found (deleted?)"))
    } else if code == 401 || code == 403 {
        Failed(format!("{what}: access denied ({code})"))
    } else {
        Failed(format!("{what}: the server said {code}"))
    }
}

fn classify_ytdlp(msg: &str) -> FetchError {
    let m = msg.to_ascii_lowercase();
    // "…; please report this issue on https://github.com/… Confirm you are on the latest version"
    let msg = msg.split("; please report").next().unwrap_or(msg).trim();
    if m.contains("latest version") || m.contains("no video formats") || m.contains("please report this issue") {
        return Failed(format!("yt-dlp: {msg}. The site may have changed: Meme Store updates yt-dlp daily, try again tomorrow"));
    }
    if m.contains("ip address is blocked") || m.contains("not available in your country") || m.contains("geo restrict") {
        return Failed(format!("the site won't show this video to your connection or country (yt-dlp: {msg})"));
    }
    if m.contains("login required") || m.contains("log in") || m.contains("sign in to confirm") || m.contains("--cookies") || m.contains("private") {
        return Failed(format!("this post needs a login: it's private, or the site hides it from logged-out visitors (yt-dlp: {msg})"));
    }
    let temporary = [
        "timed out",
        "timeout",
        "connection",
        "network",
        "temporary failure",
        "getaddrinfo",
        "http error 5",
        "http error 429",
        "ssl",
        "reset by peer",
    ];
    if temporary.iter().any(|k| m.contains(k)) && !m.contains("404") {
        Retry(format!("yt-dlp: {msg}"))
    } else {
        Failed(format!("yt-dlp: {msg}"))
    }
}

async fn read_text(resp: reqwest::Response, max: usize) -> Result<String, FetchError> {
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while buf.len() < max {
        let next = tokio::time::timeout(STALL, stream.next()).await.map_err(|_| Retry("page stalled".into()))?;
        let Some(chunk) = next else { break };
        buf.extend_from_slice(&chunk.map_err(|e| Retry(format!("{}", without_url(e))))?);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Remove temp files a failed fetch left behind.
async fn cleanup(dir: &Path, tag: &str) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else { return };
    let prefix = format!("{tag}-");
    while let Ok(Some(e)) = rd.next_entry().await {
        if e.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = tokio::fs::remove_file(e.path()).await;
        }
    }
}

fn is_page(content_type: &str) -> bool {
    content_type.contains("html") || content_type.starts_with("text/") || content_type.contains("json") || content_type.contains("xml")
}

// ------------------------------------------------------------------ links

/// Parse a link the user pasted. `x.com/…` and `www.…` work without `https://`.
pub fn normalize_link(s: &str) -> Option<Url> {
    let s = s.trim().trim_matches(|c: char| matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | ','));
    let lower = s.to_ascii_lowercase();
    let full = if lower.starts_with("http://") || lower.starts_with("https://") {
        s.to_string()
    } else if ["x.com/", "twitter.com/", "www.", "mobile.twitter.com/", "vxtwitter.com/", "fxtwitter.com/", "fixupx.com/"]
        .iter()
        .any(|p| lower.starts_with(p))
    {
        format!("https://{s}")
    } else {
        return None;
    };
    let url = Url::parse(&full).ok()?;
    let host = url.host_str()?;
    if !matches!(url.scheme(), "http" | "https") || !host.contains('.') {
        return None;
    }
    Some(url)
}

/// Every link in a piece of text, in order, without repeats.
pub fn find_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        if let Some(u) = normalize_link(word) {
            let s = u.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

/// True when the text is nothing but links (what you get from copying a link).
pub fn is_only_links(text: &str) -> bool {
    let mut any = false;
    for word in text.split_whitespace() {
        if normalize_link(word).is_none() {
            return false;
        }
        any = true;
    }
    any
}

#[derive(Debug, Clone, PartialEq)]
pub struct PostRef {
    pub id: String,
    /// `…/video/2` or `…/photo/2` picks one picture or video of the post (1-based).
    pub index: Option<usize>,
}

/// The post an X / Twitter link points at.
pub fn tweet_ref(url: &Url) -> Option<PostRef> {
    let host = url.host_str()?.to_ascii_lowercase();
    let host = host.trim_start_matches("www.").trim_start_matches("mobile.");
    const HOSTS: [&str; 6] = ["x.com", "twitter.com", "fxtwitter.com", "vxtwitter.com", "fixupx.com", "fixvx.com"];
    if !HOSTS.contains(&host) {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let pos = segs.iter().position(|s| *s == "status" || *s == "statuses")?;
    let id = segs.get(pos + 1)?;
    if id.is_empty() || id.len() > 25 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index = match (segs.get(pos + 2), segs.get(pos + 3)) {
        (Some(&("photo" | "video")), Some(n)) => n.parse::<usize>().ok().filter(|n| *n >= 1),
        _ => None,
    };
    Some(PostRef { id: id.to_string(), index })
}

/// The token X's embed endpoint expects (the same formula X's own embed script uses).
fn syndication_token(id: &str) -> String {
    let n = id.parse::<f64>().unwrap_or(0.0) / 1e15 * std::f64::consts::PI;
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut int = n.trunc() as u64;
    let mut frac = n.fract();
    let mut s = Vec::new();
    while int > 0 {
        s.push(DIGITS[(int % 36) as usize]);
        int /= 36;
    }
    s.reverse();
    for _ in 0..11 {
        if frac <= 0.0 {
            break;
        }
        frac *= 36.0;
        let d = frac.trunc() as usize;
        s.push(DIGITS[d.min(35)]);
        frac -= d as f64;
    }
    let token: String = String::from_utf8(s).unwrap_or_default().chars().filter(|c| *c != '0').collect();
    if token.is_empty() {
        "a".into()
    } else {
        token
    }
}

struct Post {
    user: String,
    text: String,
    posted_at: Option<i64>,
    media: Vec<String>,
}

fn parse_syndication(v: &Value) -> Option<Post> {
    if v.get("__typename").and_then(|t| t.as_str()).is_some_and(|t| t != "Tweet") {
        return None; // e.g. TweetTombstone: deleted, private or marked sensitive
    }
    v.get("id_str")?;
    let media = v["mediaDetails"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| match m["type"].as_str()? {
                    "photo" => m["media_url_https"].as_str().map(|u| format!("{u}?name=orig")),
                    "video" | "animated_gif" => best_mp4(m["video_info"]["variants"].as_array()?),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Post {
        user: v["user"]["screen_name"].as_str().unwrap_or("x").to_string(),
        text: clean_post_text(v["text"].as_str().unwrap_or("")),
        posted_at: v["created_at"].as_str().and_then(parse_iso_ms),
        media,
    })
}

fn parse_fx(v: &Value) -> Option<Post> {
    let t = v.get("tweet")?;
    let media = t["media"]["all"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| match m["type"].as_str()? {
                    "photo" => m["url"].as_str().map(String::from),
                    "video" | "gif" => m["variants"]
                        .as_array()
                        .and_then(|v| best_mp4(v))
                        .or_else(|| m["url"].as_str().map(String::from)),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Post {
        user: t["author"]["screen_name"].as_str().unwrap_or("x").to_string(),
        text: clean_post_text(t["text"].as_str().unwrap_or("")),
        posted_at: t["created_timestamp"].as_i64().map(|s| s * 1000),
        media,
    })
}

fn best_mp4(variants: &[Value]) -> Option<String> {
    variants
        .iter()
        .filter(|v| v["content_type"].as_str() == Some("video/mp4"))
        .max_by_key(|v| v["bitrate"].as_u64().unwrap_or(0))
        .and_then(|v| v["url"].as_str())
        .map(String::from)
}

/// Post text without the t.co links X appends for the attached media.
fn clean_post_text(s: &str) -> String {
    s.split(' ')
        .filter(|w| !w.trim().starts_with("https://t.co/"))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

/// `2006-03-21T20:50:14.000Z` → ms since 1970.
fn parse_iso_ms(s: &str) -> Option<i64> {
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    // Days from civil (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + se * 1000)
}

fn ext_from_url(u: &str) -> Option<&'static str> {
    let path = u.split(['?', '#']).next()?.to_ascii_lowercase();
    let ext = path.rsplit('.').next()?;
    ["jpg", "jpeg", "png", "gif", "webp", "mp4", "mov", "webm", "m4v"].into_iter().find(|e| *e == ext)
}

fn safe_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect();
    if s.is_empty() {
        "x".into()
    } else {
        s
    }
}

fn file_name_from_url(url: &Url) -> String {
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("");
    let name: String = last
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .take(80)
        .collect();
    if name.trim_matches(['.', '_']).is_empty() {
        format!("{}_link", url.host_str().unwrap_or("web").replace('.', "_"))
    } else {
        name
    }
}

// ------------------------------------------------------------------ page previews

/// The picture or video a web page advertises for link previews (og:video, og:image…).
fn page_media(html: &str, base: &Url) -> Option<Url> {
    let metas = meta_tags(html);
    let get = |key: &str| metas.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str());
    let video_keys = ["og:video:secure_url", "og:video:url", "og:video", "twitter:player:stream"];
    for k in video_keys {
        if let Some(v) = get(k) {
            let l = v.to_ascii_lowercase();
            if !l.contains("/embed") && !l.ends_with(".swf") && !l.ends_with(".html") {
                if let Ok(u) = base.join(v) {
                    return Some(u);
                }
            }
        }
    }
    for k in ["og:image:secure_url", "og:image:url", "og:image", "twitter:image", "twitter:image:src"] {
        if let Some(u) = get(k).and_then(|v| base.join(v).ok()) {
            return Some(u);
        }
    }
    None
}

fn page_title(html: &str) -> Option<String> {
    meta_tags(html)
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("og:title") || k.eq_ignore_ascii_case("og:description"))
        .map(|(_, v)| v)
        .filter(|v| !v.trim().is_empty())
}

/// `(property or name, content)` of every `<meta>` tag.
fn meta_tags(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<meta") {
        let start = at + i;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
        let tag = &html[start..end];
        let key = attr(tag, "property").or_else(|| attr(tag, "name")).or_else(|| attr(tag, "itemprop"));
        if let (Some(k), Some(c)) = (key, attr(tag, "content")) {
            out.push((k, decode_entities(&c)));
        }
        at = end;
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let pos = from + i;
        from = pos + name.len();
        // Must be a whole attribute name.
        let before_ok = pos == 0 || lower.as_bytes()[pos - 1].is_ascii_whitespace();
        let rest = lower[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - rest.len() + 1;
        let v = tag[value_start..].trim_start();
        let (q, body) = match v.chars().next()? {
            q @ ('"' | '\'') => (Some(q), &v[1..]),
            _ => (None, v),
        };
        let end = match q {
            Some(q) => body.find(q)?,
            None => body.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(body.len()),
        };
        return Some(body[..end].to_string());
    }
    None
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

// ------------------------------------------------------------------ yt-dlp

/// Where the official Windows build of yt-dlp is published.
pub const YTDLP_RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";
/// Video sites change often and yt-dlp follows within days, so it is updated this often.
pub const YTDLP_UPDATE_EVERY: Duration = Duration::from_secs(20 * 60 * 60);

/// Keep the app's own yt-dlp in `dir` and up to date: on first use copy the one already
/// installed (`installed`), or download the official build; then let it update itself at most
/// once every [`YTDLP_UPDATE_EVERY`]. Returns the copy to use. An update that fails (no
/// connection) keeps the current copy.
pub async fn keep_ytdlp_current(dir: &Path, installed: Option<&Path>) -> Result<PathBuf, String> {
    let exe = ensure_ytdlp_copy(dir, installed).await?;
    if !ytdlp_update_due(dir).await {
        return Ok(exe);
    }
    match update_ytdlp(&exe).await {
        Ok(Some(v)) => tracing::info!("yt-dlp updated to {v}"),
        Ok(None) => tracing::info!("yt-dlp is up to date"),
        Err(e) => {
            tracing::warn!("yt-dlp update: {e}");
            return Ok(exe);
        }
    }
    let _ = tokio::fs::write(dir.join("updated-at"), unix_now().to_string()).await;
    Ok(exe)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The app's copy of yt-dlp in `dir`, made on first use from the installed one or downloaded.
async fn ensure_ytdlp_copy(dir: &Path, installed: Option<&Path>) -> Result<PathBuf, String> {
    let exe = dir.join(format!("yt-dlp{}", std::env::consts::EXE_SUFFIX));
    tokio::fs::create_dir_all(dir).await.map_err(|e| format!("tools folder: {e}"))?;
    if !exe.is_file() {
        match installed {
            Some(src) => {
                tokio::fs::copy(src, &exe).await.map_err(|e| format!("copying yt-dlp: {e}"))?;
            }
            None if cfg!(windows) => download_ytdlp(&exe).await?,
            None => return Err("yt-dlp isn't installed".into()),
        }
        // A copied one may be old: check for an update right away.
        let _ = tokio::fs::remove_file(dir.join("updated-at")).await;
    }
    Ok(exe)
}

async fn ytdlp_update_due(dir: &Path) -> bool {
    let last = tokio::fs::read_to_string(dir.join("updated-at")).await.ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
    unix_now().saturating_sub(last) >= YTDLP_UPDATE_EVERY.as_secs()
}

/// The newest yt-dlp release, e.g. "2026.11.30", read from where GitHub's "latest" page points.
async fn latest_ytdlp_version() -> Result<String, String> {
    let http = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(30))
        // Slow lines can take minutes even for this tiny request.
        .timeout(Duration::from_secs(5 * 60))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let resp = http.head("https://github.com/yt-dlp/yt-dlp/releases/latest").send().await.map_err(|e| format!("checking for updates: {}", without_url(e)))?;
    let to = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    to.rsplit_once("/tag/").map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty()).ok_or_else(|| format!("checking for updates: no release found ({})", resp.status()))
}

async fn ytdlp_version(exe: &Path) -> Option<String> {
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args(["--ignore-config", "--version"]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output()).await.ok()?.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Replace `exe` with the newest official build if it is older. Returns the new version.
async fn update_ytdlp(exe: &Path) -> Result<Option<String>, String> {
    let latest = latest_ytdlp_version().await?;
    if ytdlp_version(exe).await.as_deref() == Some(latest.as_str()) {
        return Ok(None);
    }
    if !cfg!(windows) {
        return Err(format!("yt-dlp {latest} is out: update it with `yt-dlp -U`"));
    }
    let new = exe.with_extension("new");
    download_ytdlp(&new).await?;
    if ytdlp_version(&new).await.is_none() {
        let _ = tokio::fs::remove_file(&new).await;
        return Err("the downloaded yt-dlp doesn't run".into());
    }
    // A running program can be renamed but not overwritten on Windows.
    let old = exe.with_extension("old");
    let _ = tokio::fs::remove_file(&old).await;
    let _ = tokio::fs::rename(exe, &old).await;
    tokio::fs::rename(&new, exe).await.map_err(|e| format!("replacing yt-dlp: {e}"))?;
    let _ = tokio::fs::remove_file(&old).await;
    Ok(Some(latest))
}

async fn download_ytdlp(exe: &Path) -> Result<(), String> {
    let http = reqwest::Client::builder().user_agent(USER_AGENT).connect_timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
    let resp = http.get(YTDLP_RELEASE).send().await.map_err(|e| format!("downloading yt-dlp: {}", without_url(e)))?;
    if !resp.status().is_success() {
        return Err(format!("downloading yt-dlp: HTTP {}", resp.status()));
    }
    let part = exe.with_extension("part");
    let mut file = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::time::timeout(STALL, stream.next()).await.map_err(|_| "downloading yt-dlp stalled".to_string())?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| format!("downloading yt-dlp: {}", without_url(e)))?;
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    tokio::fs::rename(&part, exe).await.map_err(|e| e.to_string())
}

/// Find yt-dlp on PATH or in the usual install folders.
pub fn locate_ytdlp() -> Option<PathBuf> {
    let exe = format!("yt-dlp{}", std::env::consts::EXE_SUFFIX);
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(&local).join("Microsoft").join("WinGet").join("Links"));
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(home).join("scoop").join("shims"));
    }
    dirs.push(PathBuf::from(r"C:\tools\yt-dlp"));
    dirs.into_iter().map(|d| d.join(&exe)).find(|p| p.is_file())
}

#[cfg(test)]
mod part_tests {
    use super::Part;

    #[test]
    fn parts() {
        assert_eq!(Part::new(None, None), None, "the whole video");
        assert_eq!(Part::new(Some(0), None), None);
        assert_eq!(Part::new(Some(5000), Some(5000)), None, "nothing in it");
        assert_eq!(Part::new(Some(9000), Some(4000)), None);
        let p = Part::new(Some(83_500), Some(95_000)).unwrap();
        assert_eq!(p.section(), "*83.5-95");
        assert_eq!(p.label(), "1:23.5 to 1:35");
        let p = Part::new(Some(3_725_000), None).unwrap();
        assert_eq!(p.section(), "*3725-inf");
        assert_eq!(p.label(), "from 1:02:05");
        assert_eq!(Part::new(None, Some(12_000)).unwrap().section(), "*0-12");
        assert_eq!(Part::new(Some(-5), Some(12_000)).unwrap().start_ms, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn recognises_x_links() {
        let r = |s: &str| tweet_ref(&url(s));
        assert_eq!(r("https://x.com/someone/status/1577855540407197696"), Some(PostRef { id: "1577855540407197696".into(), index: None }));
        assert_eq!(r("https://twitter.com/a/status/123?s=20&t=abc").unwrap().id, "123");
        assert_eq!(r("https://mobile.twitter.com/a/status/123").unwrap().id, "123");
        assert_eq!(r("https://x.com/i/web/status/123").unwrap().id, "123");
        assert_eq!(r("https://fxtwitter.com/a/status/9/video/2"), Some(PostRef { id: "9".into(), index: Some(2) }));
        assert_eq!(r("https://x.com/a/status/9/photo/1").unwrap().index, Some(1));
        assert_eq!(r("https://x.com/someone"), None);
        assert_eq!(r("https://example.com/a/status/123"), None);
    }

    #[test]
    fn finds_links_in_text() {
        assert_eq!(find_links("look x.com/a/status/1 and <https://i.imgur.com/b.gif>"), vec![
            "https://x.com/a/status/1".to_string(),
            "https://i.imgur.com/b.gif".to_string()
        ]);
        assert!(find_links("no links here, e.g. nothing").is_empty());
        assert!(is_only_links(" https://x.com/a/status/1\nhttps://x.com/a/status/2 "));
        assert!(!is_only_links("lol https://x.com/a/status/1"));
        assert!(!is_only_links("   "));
        assert!(normalize_link("ftp://x.com/a").is_none());
        assert!(normalize_link("javascript:alert(1)").is_none());
    }

    #[test]
    fn token_and_dates() {
        let t = syndication_token("1577855540407197696");
        assert!(!t.is_empty() && !t.contains('0') && !t.contains('.'));
        assert_eq!(parse_iso_ms("2006-03-21T20:50:14.000Z"), Some(1142974214000));
        assert_eq!(clean_post_text("gm ✨ nice https://t.co/abc"), "gm ✨ nice");
    }

    #[test]
    fn reads_page_previews() {
        let base = url("https://tenor.com/view/cat-123");
        let html = r#"<head><meta property="og:image" content="https://media.tenor.com/a.png">
            <meta content="https://media.tenor.com/a.mp4?x=1&amp;y=2" property="og:video:secure_url"/>
            <meta name="og:title" content='Cat "dance"'></head>"#;
        assert_eq!(page_media(html, &base).unwrap().as_str(), "https://media.tenor.com/a.mp4?x=1&y=2");
        assert_eq!(page_title(html).as_deref(), Some("Cat \"dance\""));
        let embed_only = r#"<meta property="og:video" content="https://www.youtube.com/embed/xyz"><meta property="og:image" content="/thumb.jpg">"#;
        assert_eq!(page_media(embed_only, &base).unwrap().as_str(), "https://tenor.com/thumb.jpg");
        assert!(page_media("<p>nothing</p>", &base).is_none());
    }

    #[test]
    fn explains_ytdlp_errors() {
        let e = classify_ytdlp("[youtube] abc: No video formats found!; please report this issue on  https://github.com/yt-dlp/yt-dlp/issues?q= , filling out the appropriate issue template. Confirm you are on the latest version using  yt-dlp -U");
        assert!(matches!(&e, Failed(m) if m.contains("No video formats found!") && m.contains("updates yt-dlp daily") && !m.contains("github")), "{e:?}");
        assert!(matches!(classify_ytdlp("Unable to download webpage: <urlopen error timed out>"), Retry(_)));
        assert!(matches!(classify_ytdlp("Unable to download webpage: HTTP Error 404: Not Found"), Failed(_)));
        assert!(matches!(classify_ytdlp("Unsupported URL: https://example.com/"), Failed(_)));
        let e = classify_ytdlp("[Instagram] DM8xyz: Requested content is not available, rate-limit reached or login required. Use --cookies");
        assert!(matches!(&e, Failed(m) if m.starts_with("this post needs a login")), "{e:?}");
        let e = classify_ytdlp("[TikTok] 6748451240264420610: Your IP address is blocked from accessing this post");
        assert!(matches!(&e, Failed(m) if m.contains("your connection or country")), "{e:?}");
    }

    #[test]
    fn names_files() {
        assert_eq!(file_name_from_url(&url("https://i.imgur.com/AbC.gif?x=1")), "AbC.gif");
        assert_eq!(file_name_from_url(&url("https://example.com/")), "example_com_link");
        assert_eq!(ext_from_url("https://pbs.twimg.com/media/F.jpg?name=orig"), Some("jpg"));
        assert_eq!(ext_from_url("https://video.twimg.com/a/vid/720x900/D.mp4?tag=12"), Some("mp4"));
    }

    #[tokio::test]
    async fn keeps_its_own_ytdlp_copy() {
        let d = tempfile::tempdir().unwrap();
        let installed = d.path().join("installed-yt-dlp.exe");
        std::fs::write(&installed, b"not really yt-dlp").unwrap();
        let tools = d.path().join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(tools.join("updated-at"), unix_now().to_string()).unwrap();
        // First use: the installed one is copied, and a copy is checked for updates soon.
        let exe = ensure_ytdlp_copy(&tools, Some(&installed)).await.unwrap();
        assert!(exe.starts_with(&tools));
        assert_eq!(std::fs::read(&exe).unwrap(), b"not really yt-dlp");
        assert!(ytdlp_update_due(&tools).await);
        // Checked lately: not due, and the copy is kept as it is.
        std::fs::write(tools.join("updated-at"), unix_now().to_string()).unwrap();
        assert!(!ytdlp_update_due(&tools).await);
        std::fs::write(&installed, b"other").unwrap();
        assert_eq!(ensure_ytdlp_copy(&tools, Some(&installed)).await.unwrap(), exe);
        assert_eq!(std::fs::read(&exe).unwrap(), b"not really yt-dlp");
    }
}

/// Download a big file whose size is known (the picture-search models), into `dst`. What was
/// already received (`dst` + `.part`) is kept when the line drops, and the next call goes on
/// from there. `progress` gets the bytes there so far.
pub async fn download_file(url: &str, dst: &Path, size: u64, mut progress: impl FnMut(u64)) -> Result<(), String> {
    if tokio::fs::metadata(dst).await.is_ok_and(|m| m.len() == size) {
        progress(size);
        return Ok(());
    }
    let mut name = dst.as_os_str().to_owned();
    name.push(".part");
    let part = PathBuf::from(name);
    let mut have = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
    if have > size {
        have = 0;
    }
    let http = reqwest::Client::builder().user_agent(USER_AGENT).connect_timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())?;
    if have < size {
        let mut req = http.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let resp = tokio::time::timeout(STALL, req.send())
            .await
            .map_err(|_| "no answer for 60 s".to_string())?
            .map_err(|e| format!("{}", without_url(e)))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        // A server that ignores the range sends the whole file again.
        let resumed = have > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if !resumed {
            have = 0;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)
            .await
            .map_err(|e| format!("saving: {e}"))?;
        let mut stream = resp.bytes_stream();
        progress(have);
        loop {
            let next = tokio::time::timeout(STALL, stream.next()).await.map_err(|_| "the download stalled: nothing received for 60 s".to_string())?;
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| format!("the download was interrupted: {}", without_url(e)))?;
            file.write_all(&chunk).await.map_err(|e| format!("saving: {e}"))?;
            have += chunk.len() as u64;
            progress(have);
            if have > size {
                break;
            }
        }
        file.flush().await.map_err(|e| format!("saving: {e}"))?;
    }
    if have != size {
        if have > size {
            let _ = tokio::fs::remove_file(&part).await;
        }
        return Err(format!("the download is incomplete ({have} of {size} bytes)"));
    }
    tokio::fs::rename(&part, dst).await.map_err(|e| format!("saving: {e}"))
}
