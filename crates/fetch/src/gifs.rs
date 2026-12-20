//! GIF search through Discord's own GIF picker endpoint. It answers without a key or a login,
//! so none is ever sent (not the bot's token either). It is undocumented: if Discord closes it,
//! only the search stops working.

use crate::{read_text, FetchError, Fetcher};
use reqwest::{StatusCode, Url};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use FetchError::{Failed, Retry};

pub const GIF_BASE: &str = "https://discord.com/api/v9/gifs";
/// Someone is waiting for the answer: give up much sooner than a download does.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(12);
/// "Too many requests" for at most this long is waited out (the trending list has a limit
/// shared by everybody, which is hit often and is over after a second).
const SHORT_WAIT: Duration = Duration::from_secs(3);
const TRIES: u32 = 4;
const MAX_ANSWER: usize = 4 * 1024 * 1024;
const LIMIT: usize = 50;
/// Where GIF files may come from (these domains and their subdomains).
const HOSTS: [&str; 5] = ["klipy.com", "tenor.com", "giphy.com", "discordapp.net", "discordapp.com"];

/// One GIF found. The addresses are the same animation in different formats.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FoundGif {
    pub id: String,
    pub title: String,
    /// Its web page: pasted in Discord this shows the GIF.
    pub url: String,
    pub mp4: String,
    /// Empty when only the other formats are known.
    pub gif: String,
    pub webp: String,
    pub width: i64,
    pub height: i64,
}

impl Fetcher {
    pub async fn gif_search(&self, query: &str) -> Result<Vec<FoundGif>, FetchError> {
        self.gif_list("search", Some(query)).await
    }

    pub async fn gif_trending(&self) -> Result<Vec<FoundGif>, FetchError> {
        self.gif_list("trending-gifs", None).await
    }

    /// Both formats are asked for at once: the MP4 addresses (needed) and the .gif ones.
    async fn gif_list(&self, what: &str, query: Option<&str>) -> Result<Vec<FoundGif>, FetchError> {
        let (mp4, gif) = tokio::join!(self.gif_request(what, query, "mp4"), self.gif_request(what, query, "gif"));
        let gifs: HashMap<String, String> = match gif {
            Ok(v) => parse(&v).into_iter().map(|(g, src)| (g.id, src)).collect(),
            Err(e) => {
                tracing::debug!("gif addresses: {e}");
                HashMap::new()
            }
        };
        let mut seen = std::collections::HashSet::new();
        Ok(parse(&mp4?)
            .into_iter()
            .filter(|(g, src)| self.gif_address(src).is_some() && seen.insert(g.id.clone()))
            .map(|(g, src)| FoundGif { gif: gifs.get(&g.id).cloned().unwrap_or_default(), mp4: src, ..g })
            .collect())
    }

    async fn gif_request(&self, what: &str, query: Option<&str>, format: &str) -> Result<Value, FetchError> {
        let mut url = Url::parse(&format!("{}/{what}", self.gif_base)).map_err(|e| Failed(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            if let Some(text) = query {
                q.append_pair("q", text);
            }
            q.append_pair("media_format", format).append_pair("provider", "tenor").append_pair("locale", "en-US");
            q.append_pair("limit", &LIMIT.to_string());
        }
        let answer = async {
            let mut tries = 1;
            let resp = loop {
                let resp = self.send(url.as_str()).await?;
                if resp.status() != StatusCode::TOO_MANY_REQUESTS {
                    break resp;
                }
                let secs = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<f64>().ok())
                    .map_or(5, |s| s.ceil().clamp(1.0, 3600.0) as u64);
                if tries == TRIES || Duration::from_secs(secs) > SHORT_WAIT {
                    return Err(Retry(format!("too many GIF searches: try again in {secs} s")));
                }
                tries += 1;
                tokio::time::sleep(Duration::from_secs(secs)).await;
            };
            let status = resp.status();
            if !status.is_success() {
                return Err(Retry(format!("GIF search isn't answering (Discord said {})", status.as_u16())));
            }
            let body = read_text(resp, MAX_ANSWER).await?;
            let v: Value = serde_json::from_str(&body).map_err(|_| Failed("GIF search gave an answer Meme Store can't read".into()))?;
            if v.is_array() {
                Ok(v)
            } else {
                Err(Failed("GIF search gave an answer Meme Store can't read".into()))
            }
        };
        match tokio::time::timeout(SEARCH_TIMEOUT, answer).await {
            Ok(r) => r,
            Err(_) => Err(Retry("GIF search isn't answering: check your connection".into())),
        }
    }

    /// Download one of a GIF's files. Only from the known GIF sites.
    pub async fn gif_download(&self, url: &str, path: &Path) -> Result<(), FetchError> {
        let url = self.gif_address(url).ok_or_else(|| Failed("that GIF isn't on a known GIF site".into()))?;
        self.download(url.as_str(), path).await
    }

    fn gif_address(&self, url: &str) -> Option<Url> {
        let u = Url::parse(url).ok()?;
        // (The search's own server: how the tests reach their fake one.)
        let own = Url::parse(&self.gif_base).is_ok_and(|b| b.origin() == u.origin());
        (own || is_gif_site(&u)).then_some(u)
    }
}

fn is_gif_site(u: &Url) -> bool {
    u.scheme() == "https"
        && u.host_str().is_some_and(|h| HOSTS.iter().any(|d| h == *d || h.strip_suffix(d).is_some_and(|rest| rest.ends_with('.'))))
}

/// The answer's GIFs, each with its `src` (the address in the format asked for).
fn parse(v: &Value) -> Vec<(FoundGif, String)> {
    let text = |g: &Value, k: &str| {
        let s = g.get(k).and_then(|x| x.as_str()).unwrap_or_default().trim();
        if s.starts_with("//") { format!("https:{s}") } else { s.to_string() }
    };
    let number = |g: &Value, k: &str| g.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let id = match g.get("id")? {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let src = text(g, "src");
            if id.is_empty() || src.is_empty() {
                return None;
            }
            let found = FoundGif {
                id,
                title: text(g, "title"),
                url: text(g, "url"),
                webp: text(g, "gif_src"),
                width: number(g, "width"),
                height: number(g, "height"),
                ..Default::default()
            };
            Some((found, src))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_gif_sites() {
        let ok = |s: &str| is_gif_site(&Url::parse(s).unwrap());
        assert!(ok("https://static.klipy.com/ii/a.mp4"));
        assert!(ok("https://media.tenor.com/a.gif"));
        assert!(ok("https://images-ext-1.discordapp.net/external/x.gif"));
        assert!(!ok("http://static.klipy.com/a.mp4"), "https only");
        assert!(!ok("https://notklipy.com/a.mp4"));
        assert!(!ok("https://klipy.com.evil.example/a.mp4"));
        assert!(!ok("https://127.0.0.1/a.mp4"));
    }
}
