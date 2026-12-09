//! Query language: free words/"phrases" are matched against title, filename, note, text,
//! tags and OCR text. Filters: `tag:x`, `folder:x` (incl. subfolders, `folder:none` = unfiled),
//! `type:image|gif|video|text`, `is:fav|untagged|local|synced|recent`, `has:ocr|text`.
//! `is:recent` lists memes copied lately, most recent first.
//! Prefix any filter or word with `-` to exclude it.

use rusqlite::types::Value;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    #[default]
    Auto,
    Newest,
    Oldest,
    PostedNewest,
    PostedOldest,
    Title,
    Largest,
    Random,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SearchRequest {
    #[serde(default)]
    pub query: String,
    /// Restrict to this folder (and its subfolders).
    pub folder_id: Option<i64>,
    #[serde(default)]
    pub sort: Sort,
    #[serde(default)]
    pub offset: i64,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Term {
    Text { value: String, negate: bool },
    Filter { key: String, value: String, negate: bool },
}

const FILTER_KEYS: &[&str] = &["tag", "folder", "type", "is", "has"];

/// Split a query into terms, honouring double quotes (`tag:"funny cat"`, `"exact phrase"`).
pub fn parse(query: &str) -> Vec<Term> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in query.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    tokens
        .into_iter()
        .filter_map(|tok| {
            let (negate, body) = match tok.strip_prefix('-') {
                Some(rest) if !rest.is_empty() => (true, rest.to_string()),
                _ => (false, tok),
            };
            if let Some((k, v)) = body.split_once(':') {
                let k = k.to_lowercase();
                if FILTER_KEYS.contains(&k.as_str()) && !v.is_empty() {
                    return Some(Term::Filter { key: k, value: v.to_string(), negate });
                }
            }
            let value = body.trim().to_string();
            (!value.is_empty()).then_some(Term::Text { value, negate })
        })
        .collect()
}

/// A WHERE clause + params ready to be combined with a SELECT.
pub struct Built {
    pub join_fts: bool,
    pub fts_match: Option<String>,
    pub where_sql: String,
    pub params: Vec<Value>,
    pub order_sql: String,
}

fn fts_phrase(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('%');
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

const FTS_ALL_COLS: &str = "(items_fts.title || ' ' || items_fts.note || ' ' || items_fts.body || ' ' || items_fts.tags || ' ' || items_fts.ocr)";
const FOLDER_TREE_BY_ID: &str = "WITH RECURSIVE sub(id) AS (SELECT id FROM folders WHERE id = ? UNION ALL SELECT f.id FROM folders f JOIN sub ON f.parent_id = sub.id) SELECT id FROM sub";
const FOLDER_TREE_BY_NAME: &str = "WITH RECURSIVE sub(id) AS (SELECT id FROM folders WHERE name = ? COLLATE NOCASE UNION ALL SELECT f.id FROM folders f JOIN sub ON f.parent_id = sub.id) SELECT id FROM sub";

pub fn build(req: &SearchRequest) -> Built {
    let terms = parse(&req.query);
    let mut wheres: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    let mut match_parts: Vec<String> = Vec::new();
    let mut join_fts = false;
    let mut by_use = false;

    if let Some(fid) = req.folder_id {
        wheres.push(format!("EXISTS (SELECT 1 FROM item_folders m WHERE m.item_id = i.id AND m.folder_id IN ({FOLDER_TREE_BY_ID}))"));
        params.push(Value::Integer(fid));
    }

    for term in &terms {
        match term {
            Term::Text { value, negate } => {
                let long = value.chars().count() >= 3;
                match (long, negate) {
                    (true, false) => match_parts.push(fts_phrase(value)),
                    (true, true) => {
                        wheres.push("i.id NOT IN (SELECT rowid FROM items_fts WHERE items_fts MATCH ?)".into());
                        params.push(Value::Text(fts_phrase(value)));
                    }
                    (false, negate) => {
                        // Trigram index needs ≥3 chars; short words fall back to LIKE.
                        let not = if *negate { "NOT " } else { "" };
                        wheres.push(format!(
                            "i.id {not}IN (SELECT rowid FROM items_fts WHERE {FTS_ALL_COLS} LIKE ? ESCAPE '\\')"
                        ));
                        params.push(Value::Text(like_escape(value)));
                    }
                }
            }
            Term::Filter { key, value, negate } => {
                let not = if *negate { "NOT " } else { "" };
                let v = value.to_lowercase();
                match key.as_str() {
                    "tag" => {
                        if let Some(prefix) = v.strip_suffix('*') {
                            wheres.push(format!(
                                "i.id {not}IN (SELECT it.item_id FROM item_tags it JOIN tags t ON t.id = it.tag_id WHERE t.name LIKE ? ESCAPE '\\')"
                            ));
                            let mut p = like_escape(prefix);
                            p.remove(0);
                            params.push(Value::Text(p));
                        } else {
                            wheres.push(format!(
                                "i.id {not}IN (SELECT it.item_id FROM item_tags it JOIN tags t ON t.id = it.tag_id WHERE t.name = ?)"
                            ));
                            params.push(Value::Text(v));
                        }
                    }
                    "folder" => {
                        if v == "none" || v == "unfiled" {
                            let any = "EXISTS (SELECT 1 FROM item_folders m WHERE m.item_id = i.id)";
                            wheres.push(if *negate { any.to_string() } else { format!("NOT {any}") });
                        } else {
                            wheres.push(format!(
                                "{not}EXISTS (SELECT 1 FROM item_folders m WHERE m.item_id = i.id AND m.folder_id IN ({FOLDER_TREE_BY_NAME}))"
                            ));
                            params.push(Value::Text(value.clone()));
                        }
                    }
                    "type" => {
                        let kinds: Vec<&str> = v
                            .split(',')
                            .filter_map(|k| crate::Kind::parse(k.trim()).map(|k| k.as_str()))
                            .collect();
                        if kinds.is_empty() {
                            wheres.push("0".into());
                        } else {
                            let ph = vec!["?"; kinds.len()].join(",");
                            wheres.push(format!("i.kind {not}IN ({ph})"));
                            params.extend(kinds.into_iter().map(|k| Value::Text(k.into())));
                        }
                    }
                    "is" | "has" => {
                        if matches!(v.as_str(), "recent" | "used") && !*negate {
                            by_use = true;
                        }
                        let cond = match v.as_str() {
                            "recent" | "used" => "i.last_used_at IS NOT NULL",
                            "fav" | "favorite" | "favourite" | "starred" => "i.favorite = 1",
                            "untagged" => "NOT EXISTS (SELECT 1 FROM item_tags it WHERE it.item_id = i.id)",
                            "tagged" | "tags" => "EXISTS (SELECT 1 FROM item_tags it WHERE it.item_id = i.id)",
                            "local" => "NOT EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = i.id)",
                            "synced" | "discord" => "EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = i.id)",
                            "ocr" => "EXISTS (SELECT 1 FROM ocr o WHERE o.item_id = i.id AND length(trim(o.text)) > 0)",
                            "noocr" => "NOT EXISTS (SELECT 1 FROM ocr o WHERE o.item_id = i.id)",
                            "text" => "(length(i.text_body) > 0 OR EXISTS (SELECT 1 FROM ocr o WHERE o.item_id = i.id AND length(trim(o.text)) > 0))",
                            "unfiled" => "NOT EXISTS (SELECT 1 FROM item_folders m WHERE m.item_id = i.id)",
                            _ => "0",
                        };
                        wheres.push(format!("{not}({cond})"));
                    }
                    _ => {}
                }
            }
        }
    }

    let fts_match = if match_parts.is_empty() {
        None
    } else {
        join_fts = true;
        Some(match_parts.join(" "))
    };

    let order_sql = match req.sort {
        Sort::Auto if by_use => "i.last_used_at DESC, i.id DESC".to_string(),
        Sort::Auto if join_fts => "items_fts.rank, i.added_at DESC".to_string(),
        Sort::Auto | Sort::Newest => "i.added_at DESC, i.id DESC".to_string(),
        Sort::Oldest => "i.added_at ASC, i.id ASC".to_string(),
        Sort::PostedNewest => "i.created_at DESC, i.id DESC".to_string(),
        Sort::PostedOldest => "i.created_at ASC, i.id ASC".to_string(),
        Sort::Title => "CASE WHEN i.title = '' THEN 1 ELSE 0 END, i.title COLLATE NOCASE, i.source_name COLLATE NOCASE".to_string(),
        Sort::Largest => "i.size DESC".to_string(),
        Sort::Random => "random()".to_string(),
    };

    Built {
        join_fts,
        fts_match,
        where_sql: if wheres.is_empty() { "1".into() } else { wheres.join(" AND ") },
        params,
        order_sql,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_filters_quotes_and_negation() {
        let t = parse(r#"crying cat tag:"funny cat" -type:video folder:gaming "when you" -is:fav"#);
        assert_eq!(
            t,
            vec![
                Term::Text { value: "crying".into(), negate: false },
                Term::Text { value: "cat".into(), negate: false },
                Term::Filter { key: "tag".into(), value: "funny cat".into(), negate: false },
                Term::Filter { key: "type".into(), value: "video".into(), negate: true },
                Term::Filter { key: "folder".into(), value: "gaming".into(), negate: false },
                Term::Text { value: "when you".into(), negate: false },
                Term::Filter { key: "is".into(), value: "fav".into(), negate: true },
            ]
        );
    }

    #[test]
    fn unknown_key_is_text() {
        assert_eq!(parse("http://x"), vec![Term::Text { value: "http://x".into(), negate: false }]);
        assert_eq!(parse("-"), vec![Term::Text { value: "-".into(), negate: false }]);
    }
}
