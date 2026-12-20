//! Minimal Discord REST client (API v10) with rate-limit handling.

use anyhow::Result;
use reqwest::{header, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

pub const API_BASE: &str = "https://discord.com/api/v10";

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Discord rejected the bot token (check it in Settings)")]
    Unauthorized,
    #[error("the bot can't see that ({0}); check its channel permissions")]
    Forbidden(String),
    #[error("not found on Discord")]
    NotFound,
    #[error("rate limited, retry in {0} ms")]
    RateLimited(i64),
    #[error("file too large for this server's upload limit")]
    TooLarge,
    #[error("Discord error {status}: {body}")]
    Http { status: u16, body: String },
    #[error("network error: {0}")]
    Network(String),
}

impl ApiError {
    /// Worth retrying later (as opposed to a problem that needs the user to act).
    pub fn is_transient(&self) -> bool {
        match self {
            ApiError::RateLimited(_) | ApiError::Network(_) => true,
            ApiError::Http { status, .. } => *status >= 500,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct User {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub bot: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Guild {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub premium_tier: Option<u8>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Channel {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub position: Option<i64>,
    /// Threads only.
    #[serde(default)]
    pub thread_metadata: Option<ThreadMeta>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ThreadMeta {
    /// When the thread was closed (the key for paging through old threads).
    #[serde(default)]
    pub archive_timestamp: Option<String>,
}

/// Forum and media channels hold posts (threads) and no messages of their own.
pub fn is_forum_kind(kind: i64) -> bool {
    matches!(kind, 15 | 16)
}

impl Channel {
    /// Text-like channels that hold messages (text, announcement, voice/stage text chats).
    pub fn has_messages(&self) -> bool {
        matches!(self.kind, 0 | 2 | 5 | 13)
    }

    /// Channels whose memes can be imported: those with messages, and forums (their posts).
    pub fn importable(&self) -> bool {
        self.has_messages() || is_forum_kind(i64::from(self.kind))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub filename: String,
    #[serde(default)]
    pub size: i64,
    pub url: String,
    #[serde(default)]
    pub content_type: Option<String>,
    /// Only voice messages have one (Discord's drawing of the recording).
    #[serde(default)]
    pub waveform: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmbedMedia {
    pub url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Embed {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub image: Option<EmbedMedia>,
    #[serde(default)]
    pub video: Option<EmbedMedia>,
    #[serde(default)]
    pub thumbnail: Option<EmbedMedia>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    pub id: String,
    pub channel_id: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub embeds: Vec<Embed>,
    #[serde(default)]
    pub author: Option<User>,
}

/// How long an upload may go without sending any bytes before it counts as failed.
pub const UPLOAD_STALL: Duration = Duration::from_secs(60);
/// How long to wait for Discord's answer once the whole file is sent.
pub const UPLOAD_ANSWER_WAIT: Duration = Duration::from_secs(180);

/// How far the current upload is, for a progress bar. Reset at the start of every attempt.
#[derive(Debug, Default)]
pub struct UploadProgress {
    pub sent: std::sync::atomic::AtomicU64,
    pub total: std::sync::atomic::AtomicU64,
}

/// Tracks when an upload body last handed bytes to the connection.
struct Progress {
    start: std::time::Instant,
    last_ms: std::sync::atomic::AtomicU64,
    done: std::sync::atomic::AtomicBool,
    done_ms: std::sync::atomic::AtomicU64,
}

/// Why an upload was given up.
enum Stalled {
    Sending,
    Answer,
}

impl Progress {
    fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            start: std::time::Instant::now(),
            last_ms: Default::default(),
            done: Default::default(),
            done_ms: Default::default(),
        })
    }
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn tick(&self) {
        self.last_ms.store(self.now_ms(), std::sync::atomic::Ordering::Relaxed);
    }
    fn finish(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        self.done_ms.store(self.now_ms(), Relaxed);
        self.done.store(true, Relaxed);
    }
    /// Resolves once the body has sent nothing for `limit`, or once it is fully sent and
    /// Discord hasn't answered within `answer`.
    async fn stalled(&self, limit: Duration, answer: Duration) -> Stalled {
        use std::sync::atomic::Ordering::Relaxed;
        loop {
            tokio::time::sleep(Duration::from_secs(2).min(limit).min(answer)).await;
            let now = self.now_ms();
            if self.done.load(Relaxed) {
                if now - self.done_ms.load(Relaxed) >= answer.as_millis() as u64 {
                    return Stalled::Answer;
                }
                continue;
            }
            if now - self.last_ms.load(Relaxed) >= limit.as_millis() as u64 {
                return Stalled::Sending;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct RateLimitBody {
    retry_after: f64,
}

#[derive(Debug, Deserialize)]
struct RefreshResponse {
    refreshed_urls: Vec<RefreshedUrl>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RefreshedUrl {
    pub original: String,
    pub refreshed: String,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    /// Uploads get their own client without a read timeout: reqwest's read timeout keeps
    /// running while a request body is being sent, so it cut off every upload that took
    /// longer than a minute (any big video on a slow line). The stall watchdog covers them.
    upload_http: reqwest::Client,
    upload_progress: Option<std::sync::Arc<UploadProgress>>,
    token: String,
    base: String,
    max_rate_limit_waits: u32,
}

/// Which page of a channel's history to fetch.
#[derive(Debug, Clone, Copy)]
pub enum Page<'a> {
    Latest,
    Before(&'a str),
    After(&'a str),
}

impl Client {
    pub fn new(token: &str) -> Result<Self> {
        Self::with_base(token, API_BASE)
    }

    pub fn with_base(token: &str, base: &str) -> Result<Self> {
        Self::with_read_timeout(token, base, Duration::from_secs(60))
    }

    /// Like [`Client::with_base`], with another read timeout for API calls and downloads.
    pub fn with_read_timeout(token: &str, base: &str, read_timeout: Duration) -> Result<Self> {
        const UA: &str = "DiscordBot (https://github.com/meme-store, 0.1) MemeStore";
        let http = reqwest::Client::builder()
            .user_agent(UA)
            .connect_timeout(Duration::from_secs(15))
            // No overall cap: big videos on a slow line can take many minutes. Instead a
            // download that receives nothing for 60 s counts as failed (and is retried).
            .read_timeout(read_timeout)
            .build()?;
        let upload_http = reqwest::Client::builder().user_agent(UA).connect_timeout(Duration::from_secs(15)).build()?;
        Ok(Self {
            http,
            upload_http,
            upload_progress: None,
            token: token.trim().to_string(),
            base: base.trim_end_matches('/').to_string(),
            max_rate_limit_waits: 5,
        })
    }

    /// A copy of this client whose uploads report how far they are.
    pub fn with_upload_progress(&self, progress: std::sync::Arc<UploadProgress>) -> Self {
        let mut c = self.clone();
        c.upload_progress = Some(progress);
        c
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        build: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<T, ApiError> {
        let mut waits = 0;
        loop {
            let req = self
                .http
                .request(method.clone(), format!("{}{}", self.base, path))
                .header(header::AUTHORIZATION, format!("Bot {}", self.token))
                .timeout(Duration::from_secs(120));
            let resp = build(req).send().await.map_err(net)?;
            let status = resp.status();

            // Pre-emptively wait when this bucket is exhausted.
            let remaining = header_f64(&resp, "x-ratelimit-remaining");
            let reset_after = header_f64(&resp, "x-ratelimit-reset-after");

            if status == StatusCode::TOO_MANY_REQUESTS {
                let body: Option<RateLimitBody> = resp.json().await.ok();
                let wait_ms = body.map(|b| (b.retry_after * 1000.0) as i64).unwrap_or(1000).max(50);
                waits += 1;
                if waits > self.max_rate_limit_waits {
                    return Err(ApiError::RateLimited(wait_ms));
                }
                tracing::debug!(path, wait_ms, "rate limited");
                tokio::time::sleep(Duration::from_millis(wait_ms as u64)).await;
                continue;
            }
            let value = read_body::<T>(resp, path).await?;
            if remaining == Some(0.0) {
                if let Some(r) = reset_after {
                    tokio::time::sleep(Duration::from_millis((r * 1000.0) as u64)).await;
                }
            }
            return Ok(value);
        }
    }

    pub async fn me(&self) -> Result<User, ApiError> {
        self.send(Method::GET, "/users/@me", |r| r).await
    }

    pub async fn guilds(&self) -> Result<Vec<Guild>, ApiError> {
        self.send(Method::GET, "/users/@me/guilds", |r| r).await
    }

    pub async fn guild(&self, guild_id: &str) -> Result<Guild, ApiError> {
        self.send(Method::GET, &format!("/guilds/{guild_id}"), |r| r).await
    }

    pub async fn channels(&self, guild_id: &str) -> Result<Vec<Channel>, ApiError> {
        self.send(Method::GET, &format!("/guilds/{guild_id}/channels"), |r| r).await
    }

    /// Every open thread (and forum post) of a server the bot can see.
    pub async fn active_threads(&self, guild_id: &str) -> Result<Vec<Channel>, ApiError> {
        #[derive(Deserialize)]
        struct Threads {
            #[serde(default)]
            threads: Vec<Channel>,
        }
        let t: Threads = self.send(Method::GET, &format!("/guilds/{guild_id}/threads/active"), |r| r).await?;
        Ok(t.threads)
    }

    /// One page of a channel's closed public threads, latest closed first, and whether there
    /// are more. `before` is the `archive_timestamp` of the last thread of the page before.
    pub async fn archived_threads(&self, channel_id: &str, before: Option<&str>) -> Result<(Vec<Channel>, bool), ApiError> {
        #[derive(Deserialize)]
        struct Threads {
            #[serde(default)]
            threads: Vec<Channel>,
            #[serde(default)]
            has_more: bool,
        }
        let t: Threads = self
            .send(Method::GET, &format!("/channels/{channel_id}/threads/archived/public"), |r| match before {
                Some(b) => r.query(&[("limit", "100"), ("before", b)]),
                None => r.query(&[("limit", "100")]),
            })
            .await?;
        Ok((t.threads, t.has_more))
    }

    /// Up to 100 messages, newest first.
    pub async fn messages(&self, channel_id: &str, page: Page<'_>) -> Result<Vec<Message>, ApiError> {
        let query = match page {
            Page::Latest => String::new(),
            Page::Before(id) => format!("&before={id}"),
            Page::After(id) => format!("&after={id}"),
        };
        self.send(Method::GET, &format!("/channels/{channel_id}/messages?limit=100{query}"), |r| r).await
    }

    pub async fn message(&self, channel_id: &str, message_id: &str) -> Result<Message, ApiError> {
        self.send(Method::GET, &format!("/channels/{channel_id}/messages/{message_id}"), |r| r).await
    }

    /// Get freshly signed CDN URLs (1–50 per call).
    pub async fn refresh_urls(&self, urls: &[String]) -> Result<Vec<RefreshedUrl>, ApiError> {
        let body = serde_json::json!({ "attachment_urls": urls });
        let r: RefreshResponse = self.send(Method::POST, "/attachments/refresh-urls", |r| r.json(&body)).await?;
        Ok(r.refreshed_urls)
    }

    pub async fn delete_message(&self, channel_id: &str, message_id: &str) -> Result<(), ApiError> {
        self.send(Method::DELETE, &format!("/channels/{channel_id}/messages/{message_id}"), |r| r).await
    }

    /// Mark a message with an emoji (needs "Add Reactions" when nobody used that emoji yet).
    pub async fn react(&self, channel_id: &str, message_id: &str, emoji: &str) -> Result<(), ApiError> {
        let emoji: String = emoji.bytes().map(|b| format!("%{b:02X}")).collect();
        self.send(Method::PUT, &format!("/channels/{channel_id}/messages/{message_id}/reactions/{emoji}/@me"), |r| r)
            .await
    }

    // ------------------------------------------------------------ commands (bot.rs)

    /// The bot's own application: its id, owner and where it can be installed.
    pub async fn application(&self) -> Result<serde_json::Value, ApiError> {
        self.send(Method::GET, "/applications/@me", |r| r).await
    }

    pub async fn edit_application(&self, body: &serde_json::Value) -> Result<serde_json::Value, ApiError> {
        self.send(Method::PATCH, "/applications/@me", |r| r.json(body)).await
    }

    /// Replace the bot's whole list of global commands.
    pub async fn set_commands(&self, app_id: &str, commands: &serde_json::Value) -> Result<serde_json::Value, ApiError> {
        self.send(Method::PUT, &format!("/applications/{app_id}/commands"), |r| r.json(commands)).await
    }

    /// Address of the live connection (`wss://…`).
    pub async fn gateway_url(&self) -> Result<String, ApiError> {
        let v: serde_json::Value = self.send(Method::GET, "/gateway/bot", |r| r).await?;
        v.get("url").and_then(|u| u.as_str()).map(str::to_string).ok_or_else(|| ApiError::Network("Discord sent no gateway address".into()))
    }

    /// Answer a command, a suggestion request or a button press. Discord wants this within 3 s.
    pub async fn interaction_callback(&self, id: &str, token: &str, body: &serde_json::Value) -> Result<(), ApiError> {
        self.send(Method::POST, &format!("/interactions/{id}/{token}/callback"), |r| r.json(body)).await
    }

    /// Fill in an answer that was put off with "thinking…".
    pub async fn edit_original(&self, app_id: &str, token: &str, body: &serde_json::Value) -> Result<(), ApiError> {
        let _: serde_json::Value = self.send(Method::PATCH, &format!("/webhooks/{app_id}/{token}/messages/@original"), |r| r.json(body)).await?;
        Ok(())
    }

    pub async fn delete_original(&self, app_id: &str, token: &str) -> Result<(), ApiError> {
        self.send(Method::DELETE, &format!("/webhooks/{app_id}/{token}/messages/@original"), |r| r).await
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// Upload one file as a new message in `channel_id`. One attempt: the caller's job queue
    /// retries.
    ///
    /// `nonce` makes a quick retry safe: with `enforce_nonce`, Discord answers a repeat of the
    /// same nonce from the same bot (within a few minutes) with the message it already made,
    /// instead of posting the file again. A connection that sends nothing for
    /// [`UPLOAD_STALL`] is abandoned instead of hanging until the hour-long timeout.
    pub async fn upload(&self, channel_id: &str, path: &Path, filename: &str, content: &str, nonce: &str) -> Result<Message, ApiError> {
        self.upload_with_stall(channel_id, path, filename, content, nonce, UPLOAD_STALL).await
    }

    pub async fn upload_with_stall(
        &self,
        channel_id: &str,
        path: &Path,
        filename: &str,
        content: &str,
        nonce: &str,
        stall: Duration,
    ) -> Result<Message, ApiError> {
        let bytes = bytes::Bytes::from(tokio::fs::read(path).await.map_err(|e| ApiError::Network(e.to_string()))?);
        let len = bytes.len() as u64;
        let payload = serde_json::json!({
            "content": content,
            "nonce": nonce,
            "enforce_nonce": true,
            "attachments": [{ "id": 0, "filename": filename }],
        })
        .to_string();

        // Feed the file in 64 KB chunks; each chunk pulled means the previous one went out.
        use std::sync::atomic::Ordering::Relaxed;
        let progress = Progress::new();
        let p = progress.clone();
        let shown = self.upload_progress.clone();
        if let Some(s) = &shown {
            s.sent.store(0, Relaxed);
            s.total.store(len, Relaxed);
        }
        const CHUNK: usize = 64 * 1024;
        let chunks: Vec<bytes::Bytes> = (0..bytes.len()).step_by(CHUNK).map(|i| bytes.slice(i..(i + CHUNK).min(bytes.len()))).collect();
        let total = chunks.len();
        let stream = futures_util::stream::iter(chunks.into_iter().enumerate().map(move |(i, c)| {
            p.tick();
            if let Some(s) = &shown {
                // The last chunk handed over means the whole file is on its way.
                let sent = if i + 1 == total { len } else { (i * CHUNK) as u64 };
                s.sent.store(sent, Relaxed);
            }
            if i + 1 == total {
                p.finish();
            }
            Ok::<_, std::io::Error>(c)
        }));
        if total == 0 {
            progress.finish();
        }
        let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), len).file_name(filename.to_string());
        let form = reqwest::multipart::Form::new().text("payload_json", payload).part("files[0]", part);

        let path = format!("/channels/{channel_id}/messages");
        let req = self
            .upload_http
            .post(format!("{}{}", self.base, path))
            .header(header::AUTHORIZATION, format!("Bot {}", self.token))
            // Uploads on a slow connection need far longer than API calls.
            .timeout(Duration::from_secs(60 * 60))
            .multipart(form);
        progress.tick();
        let resp = tokio::select! {
            r = req.send() => r.map_err(net)?,
            why = progress.stalled(stall, UPLOAD_ANSWER_WAIT) => {
                return Err(ApiError::Network(match why {
                    Stalled::Sending => format!("upload stalled: nothing sent for {} s", stall.as_secs()),
                    Stalled::Answer => format!("Discord didn't answer within {} s of the upload finishing", UPLOAD_ANSWER_WAIT.as_secs()),
                }));
            }
        };
        if let Some(s) = &self.upload_progress {
            s.sent.store(len, Relaxed);
        }
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            let body: Option<RateLimitBody> = resp.json().await.ok();
            return Err(ApiError::RateLimited(body.map(|b| (b.retry_after * 1000.0) as i64).unwrap_or(1000).max(50)));
        }
        read_body(resp, &path).await
    }
}

/// A network error with its cause ("error sending request … (timed out)").
fn net(e: reqwest::Error) -> ApiError {
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        source = s.source();
    }
    ApiError::Network(msg)
}

/// Turn a non-429 response into a value or the matching error.
async fn read_body<T: DeserializeOwned>(resp: reqwest::Response, path: &str) -> Result<T, ApiError> {
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(match status {
            StatusCode::UNAUTHORIZED => ApiError::Unauthorized,
            StatusCode::FORBIDDEN => ApiError::Forbidden(path.to_string()),
            StatusCode::NOT_FOUND => ApiError::NotFound,
            StatusCode::PAYLOAD_TOO_LARGE => ApiError::TooLarge,
            s => ApiError::Http { status: s.as_u16(), body: body.chars().take(300).collect() },
        });
    }
    let bytes = resp.bytes().await.map_err(net)?;
    // 204 No Content (e.g. deletes) parses as `null`, which fits `()`.
    let body: &[u8] = if bytes.is_empty() { b"null" } else { &bytes };
    serde_json::from_slice::<T>(body).map_err(|e| ApiError::Network(format!("bad response: {e}")))
}

fn header_f64(resp: &reqwest::Response, name: &str) -> Option<f64> {
    resp.headers().get(name)?.to_str().ok()?.parse().ok()
}

/// Expiry (ms since epoch) encoded in a signed CDN URL's `ex` hex parameter.
pub fn url_expiry_ms(url: &str) -> Option<i64> {
    let query = url.split_once('?')?.1;
    let ex = query.split('&').find_map(|kv| kv.strip_prefix("ex="))?;
    i64::from_str_radix(ex, 16).ok().map(|s| s * 1000)
}

pub fn is_discord_cdn(url: &str) -> bool {
    url.starts_with("https://cdn.discordapp.com/") || url.starts_with("https://media.discordapp.net/")
}

/// Discord snowflake → Unix ms.
pub fn snowflake_ms(id: &str) -> Option<i64> {
    id.parse::<u64>().ok().map(|v| ((v >> 22) + 1_420_070_400_000) as i64)
}

/// Max upload size in bytes for a guild boost tier.
pub fn upload_limit(premium_tier: Option<u8>) -> i64 {
    const MB: i64 = 1024 * 1024;
    match premium_tier.unwrap_or(0) {
        3 => 100 * MB,
        2 => 50 * MB,
        _ => 20 * MB,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stall_watchdog_fires_only_while_sending() {
        let p = Progress::new();
        p.tick();
        let t = std::time::Instant::now();
        assert!(matches!(p.stalled(Duration::from_millis(300), Duration::from_secs(60)).await, Stalled::Sending));
        assert!(t.elapsed() >= Duration::from_millis(300));

        // Once the body is fully sent, only a missing answer makes it fire.
        let p = Progress::new();
        p.finish();
        let r = tokio::time::timeout(Duration::from_millis(400), p.stalled(Duration::from_millis(50), Duration::from_secs(60))).await;
        assert!(r.is_err());
        let p = Progress::new();
        p.finish();
        assert!(matches!(p.stalled(Duration::from_millis(50), Duration::from_millis(200)).await, Stalled::Answer));
    }

    #[test]
    fn parses_expiry_and_snowflake() {
        let url = "https://cdn.discordapp.com/attachments/1/2/a.png?ex=6571cb7a&is=655f567a&hm=abc&";
        assert_eq!(url_expiry_ms(url), Some(0x6571cb7a * 1000));
        assert_eq!(url_expiry_ms("https://x/y.png"), None);
        assert_eq!(snowflake_ms("175928847299117063"), Some(1462015105796));
    }
}
