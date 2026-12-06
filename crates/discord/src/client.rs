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
}

impl Channel {
    /// Text-like channels that hold messages (text, announcement, voice/stage text chats).
    pub fn has_messages(&self) -> bool {
        matches!(self.kind, 0 | 2 | 5 | 13)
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
    pub timestamp: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub embeds: Vec<Embed>,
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
        let http = reqwest::Client::builder()
            .user_agent("DiscordBot (https://github.com/meme-store, 0.1) MemeStore")
            .connect_timeout(Duration::from_secs(15))
            // No overall cap: big videos on a slow line can take many minutes. Instead a
            // transfer that stops sending data for 60 s counts as failed (and is retried).
            .read_timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self { http, token: token.trim().to_string(), base: base.trim_end_matches('/').to_string(), max_rate_limit_waits: 5 })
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
            let resp = build(req).send().await.map_err(|e| ApiError::Network(e.to_string()))?;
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
            let bytes = resp.bytes().await.map_err(|e| ApiError::Network(e.to_string()))?;
            // 204 No Content (e.g. deletes) parses as `null`, which fits `()`.
            let body: &[u8] = if bytes.is_empty() { b"null" } else { &bytes };
            let value = serde_json::from_slice::<T>(body).map_err(|e| ApiError::Network(format!("bad response: {e}")))?;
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

    /// Upload one file as a new message in `channel_id`.
    pub async fn upload(&self, channel_id: &str, path: &Path, filename: &str) -> Result<Message, ApiError> {
        let bytes = tokio::fs::read(path).await.map_err(|e| ApiError::Network(e.to_string()))?;
        let payload = serde_json::json!({ "attachments": [{ "id": 0, "filename": filename }] }).to_string();
        let filename = filename.to_string();
        self.send(Method::POST, &format!("/channels/{channel_id}/messages"), move |r| {
            let part = reqwest::multipart::Part::bytes(bytes.clone()).file_name(filename.clone());
            let form = reqwest::multipart::Form::new().text("payload_json", payload.clone()).part("files[0]", part);
            // Uploads on a slow connection need far longer than API calls.
            r.multipart(form).timeout(Duration::from_secs(60 * 60))
        })
        .await
    }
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

    #[test]
    fn parses_expiry_and_snowflake() {
        let url = "https://cdn.discordapp.com/attachments/1/2/a.png?ex=6571cb7a&is=655f567a&hm=abc&";
        assert_eq!(url_expiry_ms(url), Some(0x6571cb7a * 1000));
        assert_eq!(url_expiry_ms("https://x/y.png"), None);
        assert_eq!(snowflake_ms("175928847299117063"), Some(1462015105796));
    }
}
