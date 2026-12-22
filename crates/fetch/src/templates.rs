//! Popular blank meme pictures, from imgflip's public list (no key, no login). Used by the
//! meme maker's "From a template".

use crate::{read_text, FetchError, Fetcher};
use reqwest::Url;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use FetchError::{Failed, Retry};

pub const TEMPLATE_BASE: &str = "https://api.imgflip.com";
const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ANSWER: usize = 2 * 1024 * 1024;
/// Where the pictures may come from.
const HOST: &str = "i.imgflip.com";

#[derive(Debug, Clone, PartialEq)]
pub struct PopularTemplate {
    pub id: String,
    pub name: String,
    pub url: String,
    pub width: i64,
    pub height: i64,
}

impl Fetcher {
    /// The blank memes used most right now (about a hundred), most used first.
    pub async fn popular_templates(&self) -> Result<Vec<PopularTemplate>, FetchError> {
        let url = format!("{}/get_memes", self.template_base);
        let answer = async {
            let resp = self.send(&url).await?;
            if !resp.status().is_success() {
                return Err(Retry(format!("the template list isn't answering ({})", resp.status().as_u16())));
            }
            let body = read_text(resp, MAX_ANSWER).await?;
            let v: Value = serde_json::from_str(&body).map_err(|_| Failed("the template list gave an answer Meme Store can't read".into()))?;
            Ok(parse(&v).into_iter().filter(|t| self.template_address(&t.url).is_some()).collect())
        };
        match tokio::time::timeout(TIMEOUT, answer).await {
            Ok(r) => r,
            Err(_) => Err(Retry("the template list isn't answering: check your connection".into())),
        }
    }

    /// Download a template's picture. Only from the list's own picture site.
    pub async fn template_download(&self, url: &str, path: &Path) -> Result<(), FetchError> {
        let url = self.template_address(url).ok_or_else(|| Failed("that picture isn't from the template list".into()))?;
        self.download(url.as_str(), path).await
    }

    fn template_address(&self, url: &str) -> Option<Url> {
        let u = Url::parse(url).ok()?;
        // (The list's own server: how the tests reach their fake one.)
        let own = Url::parse(&self.template_base).is_ok_and(|b| b.origin() == u.origin());
        (own || (u.scheme() == "https" && u.host_str() == Some(HOST))).then_some(u)
    }
}

fn parse(v: &Value) -> Vec<PopularTemplate> {
    v.pointer("/data/memes")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let text = |k: &str| m.get(k).and_then(|x| x.as_str()).unwrap_or_default().trim().to_string();
            let number = |k: &str| m.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
            let (id, name, url) = (text("id"), text("name"), text("url"));
            (!id.is_empty() && !name.is_empty() && !url.is_empty()).then(|| PopularTemplate { id, name, url, width: number("width"), height: number("height") })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list() {
        let v: Value = serde_json::from_str(
            r#"{"success":true,"data":{"memes":[
                {"id":"181913649","name":"Drake Hotline Bling","url":"https://i.imgflip.com/30b1gx.jpg","width":1200,"height":1200,"box_count":2},
                {"id":"","name":"no id","url":"https://i.imgflip.com/x.jpg"},
                {"id":"5","name":"Two Buttons","url":"https://i.imgflip.com/1g8my4.jpg","width":600,"height":908}
            ]}}"#,
        )
        .unwrap();
        let list = parse(&v);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], PopularTemplate { id: "181913649".into(), name: "Drake Hotline Bling".into(), url: "https://i.imgflip.com/30b1gx.jpg".into(), width: 1200, height: 1200 });
        assert!(parse(&serde_json::json!({"success": false})).is_empty());
    }

    #[test]
    fn pictures_only_from_the_list_site() {
        let f = Fetcher::new(None, None);
        assert!(f.template_address("https://i.imgflip.com/30b1gx.jpg").is_some());
        assert!(f.template_address("http://i.imgflip.com/30b1gx.jpg").is_none(), "https only");
        assert!(f.template_address("https://i.imgflip.com.evil.example/a.jpg").is_none());
        assert!(f.template_address("https://example.com/a.jpg").is_none());
    }
}
