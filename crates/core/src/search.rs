//! Query language: free words/"phrases" are matched against title, filename, note, text,
//! tags and OCR text. Filters: `tag:x`, `folder:x` (incl. subfolders, `folder:none` = unfiled),
//! `type:image|gif|video|text|audio`, `is:fav|pinned|template|untagged|local|synced|nodiscord|recent`, `has:ocr|text`.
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
    /// Used most often first.
    MostUsed,
    /// Used often and lately first (the quick picker).
    Frecent,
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
    /// Shuffle for `Sort::Random`. The same seed gives the same order, so scrolling (which
    /// loads more pages) neither repeats nor skips memes.
    #[serde(default)]
    pub seed: Option<i64>,
    /// Search by what the pictures show, not by their words (the app does that; the library
    /// itself only knows words).
    #[serde(default)]
    pub look: bool,
    /// Memes that look like this one ("More like this").
    #[serde(default)]
    pub like: Option<i64>,
    /// When the words find fewer memes than asked for, add the ones that show them (the
    /// quick picker).
    #[serde(default)]
    pub fill: bool,
}

/// The plain words of a query (no filters, nothing negated), as one line.
pub fn plain_words(query: &str) -> String {
    let words: Vec<String> = parse(query)
        .into_iter()
        .filter_map(|t| match t {
            Term::Text { value, negate: false } => Some(value),
            _ => None,
        })
        .collect();
    words.join(" ")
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
    build_terms(&parse(&req.query), req)
}

/// Like [`build`], for terms that were already parsed (and maybe filtered).
pub fn build_terms(terms: &[Term], req: &SearchRequest) -> Built {
    let mut wheres: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    let mut match_parts: Vec<String> = Vec::new();
    let mut join_fts = false;
    let mut by_use = false;
    let mut by_pin = false;
    let mut by_template = false;
    let mut in_trash = false;

    if let Some(fid) = req.folder_id {
        wheres.push(format!("EXISTS (SELECT 1 FROM item_folders m WHERE m.item_id = i.id AND m.folder_id IN ({FOLDER_TREE_BY_ID}))"));
        params.push(Value::Integer(fid));
    }

    for term in terms {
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
                        if matches!(v.as_str(), "trash" | "trashed" | "deleted") {
                            // Handled below: every search is either in the trash or out of it.
                            in_trash = !*negate;
                            continue;
                        }
                        if matches!(v.as_str(), "pinned" | "pin") && !*negate {
                            by_pin = true;
                        }
                        if matches!(v.as_str(), "template" | "templates") && !*negate {
                            by_template = true;
                        }
                        let cond = match v.as_str() {
                            "pinned" | "pin" => "i.pinned_at IS NOT NULL",
                            "template" | "templates" => "i.template_at IS NOT NULL",
                            "recent" | "used" => "i.last_used_at IS NOT NULL",
                            "fav" | "favorite" | "favourite" | "starred" => "i.favorite = 1",
                            "untagged" => "NOT EXISTS (SELECT 1 FROM item_tags it WHERE it.item_id = i.id)",
                            "tagged" | "tags" => "EXISTS (SELECT 1 FROM item_tags it WHERE it.item_id = i.id)",
                            "local" => "NOT EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = i.id)",
                            // Memes with a file that have no copy on Discord (text memes have no file to upload).
                            "nodiscord" | "notondiscord" => "(i.kind != 'text' AND NOT EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = i.id))",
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

    wheres.push(if in_trash { "i.deleted_at IS NOT NULL" } else { "i.deleted_at IS NULL" }.into());

    let fts_match = if match_parts.is_empty() {
        None
    } else {
        join_fts = true;
        Some(match_parts.join(" "))
    };

    let order_sql = match req.sort {
        Sort::Auto if in_trash => "i.deleted_at DESC, i.id DESC".to_string(),
        // Pins keep the order they were made in.
        Sort::Auto if by_pin => "i.pinned_at ASC, i.id ASC".to_string(),
        // The template made last comes first.
        Sort::Auto if by_template => "i.template_at DESC, i.id DESC".to_string(),
        Sort::Auto if by_use => "i.last_used_at DESC, i.id DESC".to_string(),
        Sort::Auto if join_fts => "items_fts.rank, i.added_at DESC".to_string(),
        Sort::Auto | Sort::Newest => "i.added_at DESC, i.id DESC".to_string(),
        Sort::Oldest => "i.added_at ASC, i.id ASC".to_string(),
        Sort::PostedNewest => "i.created_at DESC, i.id DESC".to_string(),
        Sort::PostedOldest => "i.created_at ASC, i.id ASC".to_string(),
        Sort::Title => "CASE WHEN i.title = '' THEN 1 ELSE 0 END, i.title COLLATE NOCASE, i.source_name COLLATE NOCASE".to_string(),
        Sort::Largest => "i.size DESC".to_string(),
        Sort::Random => format!("seeded_rank(i.id, {}), i.id", req.seed.unwrap_or_else(crate::now_ms)),
        // Never used: the newest first, by the meme's own date.
        Sort::MostUsed => "i.use_count DESC, i.last_used_at DESC, i.created_at DESC, i.id DESC".to_string(),
        // Uses count less the longer ago the last one was (half after about 3 days).
        Sort::Frecent => format!(
            "(i.use_count + 0.5) / (1.0 + ({} - COALESCE(i.last_used_at, 0)) / 259200000.0) DESC, i.added_at DESC",
            crate::now_ms()
        ),
    };

    Built {
        join_fts,
        fts_match,
        where_sql: if wheres.is_empty() { "1".into() } else { wheres.join(" AND ") },
        params,
        order_sql,
    }
}

// ------------------------------------------------------------------ close matches

/// Most mistakes allowed when a word is matched loosely: none for short words (they would
/// match almost anything), one for most words, two for long ones.
pub fn fuzzy_budget(word: &str) -> usize {
    match word.chars().count() {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// Letters OCR mixes up, folded together so `C0DE` matches `code` and `l1fe` matches `life`.
pub fn fold_for_fuzzy(s: &str) -> Vec<char> {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            '0' => 'o',
            '1' | 'l' | '|' | '!' => 'i',
            '5' | '$' => 's',
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .collect()
}

/// Fewest edits (insert, delete, change a letter) that turn `pattern` into some part of
/// `text`. 0 when it appears as is.
pub fn substring_distance(pattern: &[char], text: &[char]) -> usize {
    let m = pattern.len();
    if m == 0 {
        return 0;
    }
    // Column per text position; the match may start anywhere (top row all zeros).
    let mut col: Vec<usize> = (0..=m).collect();
    let mut best = m;
    for &t in text {
        let mut diag = col[0]; // D[i-1][j-1]
        col[0] = 0;
        for i in 1..=m {
            let up = col[i]; // D[i][j-1]
            let v = (diag + usize::from(pattern[i - 1] != t)).min(up + 1).min(col[i - 1] + 1);
            diag = up;
            col[i] = v;
        }
        best = best.min(col[m]);
        if best == 0 {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_matching_forgives_ocr_slips() {
        let d = |p: &str, t: &str| substring_distance(&fold_for_fuzzy(p), &fold_for_fuzzy(t));
        assert_eq!(d("code", "WHEN THE C0DE COMPILES"), 0, "0 read as O");
        assert_eq!(d("compiles", "when the code compiez"), 2, "a missing letter and a wrong one");
        assert_eq!(d("surprised", "SUPRISED PIKACHU"), 1, "a missing letter");
        assert_eq!(d("monday", "ME ON MONDAV MORNING"), 1);
        assert_eq!(d("hamster", "sad hamster"), 0);
        assert!(d("pizza", "sad hamster") > fuzzy_budget("pizza"));
        assert_eq!(fuzzy_budget("cat"), 0);
    }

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
