//! CLIP's tokenizer: lower-case byte-pair encoding, as in OpenAI's `simple_tokenizer.py`.
//! Text becomes at most 77 numbers: a start mark, the word pieces, an end mark.

use anyhow::{Context, Result};
use regex::Regex;
use std::collections::HashMap;
use std::path::Path;

/// How many tokens the text model takes.
pub const CONTEXT: usize = 77;
const START: i64 = 49406;
const END: i64 = 49407;

pub struct Tokenizer {
    ids: HashMap<String, i64>,
    /// How early a pair of pieces is joined (lower joins first).
    ranks: HashMap<(String, String), u32>,
    /// Bytes are spelled as printable characters, as in GPT-2's vocabulary.
    bytes: [char; 256],
    split: Regex,
}

impl Tokenizer {
    pub fn load(vocab: &Path, merges: &Path) -> Result<Self> {
        let ids: HashMap<String, i64> =
            serde_json::from_str(&std::fs::read_to_string(vocab).with_context(|| format!("reading {}", vocab.display()))?)
                .context("the vocabulary file is damaged")?;
        let text = std::fs::read_to_string(merges).with_context(|| format!("reading {}", merges.display()))?;
        let mut ranks = HashMap::new();
        for line in text.lines().filter(|l| !l.starts_with("#version") && !l.trim().is_empty()) {
            if let Some((a, b)) = line.split_once(' ') {
                let n = ranks.len() as u32;
                ranks.insert((a.to_string(), b.to_string()), n);
            }
        }
        anyhow::ensure!(ids.len() > 40_000 && ranks.len() > 40_000, "the tokenizer files are incomplete");
        Ok(Self {
            ids,
            ranks,
            bytes: byte_chars(),
            split: Regex::new(r"<\|startoftext\|>|<\|endoftext\|>|'s|'t|'re|'ve|'m|'ll|'d|[\p{L}]+|[\p{N}]|[^\s\p{L}\p{N}]+").unwrap(),
        })
    }

    /// The text as the model reads it: always [`CONTEXT`] numbers, padded with the end mark.
    pub fn encode(&self, text: &str) -> Vec<i64> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        let mut out = vec![START];
        'words: for m in self.split.find_iter(&text) {
            let word: String = m.as_str().bytes().map(|b| self.bytes[b as usize]).collect();
            for piece in self.pieces(&word) {
                if out.len() == CONTEXT - 1 {
                    break 'words;
                }
                // Every piece of a known alphabet is in the vocabulary; skip what is not.
                if let Some(id) = self.ids.get(&piece) {
                    out.push(*id);
                }
            }
        }
        out.push(END);
        out.resize(CONTEXT, END);
        out
    }

    /// Join the letters of a word into the biggest pieces the vocabulary knows.
    fn pieces(&self, word: &str) -> Vec<String> {
        let mut parts: Vec<String> = word.chars().map(String::from).collect();
        match parts.last_mut() {
            Some(last) => last.push_str("</w>"),
            None => return parts,
        }
        while parts.len() > 1 {
            // The pair that was learned first.
            let best = parts
                .windows(2)
                .filter_map(|w| self.ranks.get(&(w[0].clone(), w[1].clone())).map(|r| (*r, w[0].clone(), w[1].clone())))
                .min_by_key(|(r, ..)| *r);
            let Some((_, a, b)) = best else { break };
            let mut joined = Vec::with_capacity(parts.len());
            let mut i = 0;
            while i < parts.len() {
                if i + 1 < parts.len() && parts[i] == a && parts[i + 1] == b {
                    joined.push(format!("{a}{b}"));
                    i += 2;
                } else {
                    joined.push(std::mem::take(&mut parts[i]));
                    i += 1;
                }
            }
            parts = joined;
        }
        parts
    }
}

/// GPT-2's way to write any byte as a visible character.
fn byte_chars() -> [char; 256] {
    let shown = |b: u32| (0x21..=0x7e).contains(&b) || (0xa1..=0xac).contains(&b) || (0xae..=0xff).contains(&b);
    let mut out = ['\0'; 256];
    let mut extra = 0;
    for b in 0..256u32 {
        out[b as usize] = if shown(b) {
            char::from_u32(b).unwrap()
        } else {
            extra += 1;
            char::from_u32(256 + extra - 1).unwrap()
        };
    }
    out
}
