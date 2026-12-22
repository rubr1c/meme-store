//! Near-duplicate memes: the same picture saved twice (re-encoded, resized, reposted).
//!
//! Files that are byte-for-byte equal are already stored once. For the rest, two memes count
//! as near-duplicates when their perceptual hashes (stored for every image, GIF and video
//! frame) are close, their shapes match, and the text read from them matches too. The text
//! check matters: memes made from one template (e.g. Gartic Phone screens) look the same to a
//! perceptual hash and differ only in their words.

use crate::Library;
use anyhow::{bail, Result};
use rusqlite::params;
use std::collections::{HashMap, HashSet};

/// Hashes at most this many bits apart (of 64) can be the same picture.
const MAX_DISTANCE: u32 = 8;
/// With little or no text to compare, the pictures must be this close.
const MAX_DISTANCE_NO_TEXT: u32 = 4;
/// Share of words two texts must have in common.
const MIN_TEXT_MATCH: f64 = 0.6;

/// Changes whenever something the duplicate check looks at changes: pictures (hash, shape),
/// their text, deletions, or pairs marked "not duplicates".
const DUP_FINGERPRINT: &str = "SELECT
    (SELECT COUNT(*) || ':' || TOTAL(phash) || ':' || TOTAL(width) || ':' || TOTAL(height) || ':' || COALESCE(MAX(id), 0)
       FROM items WHERE phash IS NOT NULL AND kind != 'text' AND deleted_at IS NULL)
    || '|' || (SELECT COUNT(*) || ':' || COALESCE(MAX(done_at), 0) FROM ocr)
    || '|' || (SELECT COUNT(*) FROM not_duplicates)";

struct Candidate {
    id: i64,
    video: bool,
    aspect: f64,
    duration: Option<i64>,
    phash: u64,
    /// Words read from the picture, minus very common ones (template words, "via", "instagram").
    words: HashSet<String>,
    /// How many words it had before that.
    word_count: usize,
}

fn words_of(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_string)
        .collect()
}

fn same(a: &Candidate, b: &Candidate) -> bool {
    if a.video != b.video {
        return false;
    }
    let distance = (a.phash ^ b.phash).count_ones();
    if distance > MAX_DISTANCE {
        return false;
    }
    if (a.aspect - b.aspect).abs() / a.aspect.max(b.aspect) > 0.12 {
        return false;
    }
    if let (Some(x), Some(y)) = (a.duration, b.duration) {
        if (x - y).abs() > 2000.max(x.max(y) / 10) {
            return false;
        }
    }
    if a.word_count >= 3 || b.word_count >= 3 {
        if a.words.is_empty() && b.words.is_empty() {
            // Only template words on both: same template, maybe the same meme.
            return distance <= 2;
        }
        let shared = a.words.intersection(&b.words).count();
        let all = a.words.len() + b.words.len() - shared;
        return all > 0 && shared as f64 / all as f64 >= MIN_TEXT_MATCH;
    }
    distance <= MAX_DISTANCE_NO_TEXT
}

impl Library {
    /// Groups of memes that look like the same meme, newest group first. Pairs the user marked
    /// "not duplicates" are left apart.
    pub fn duplicate_groups(&self) -> Result<Vec<Vec<i64>>> {
        // Recomputed only when pictures, their text or the "not duplicates" list changed.
        let key: String = self.read().query_row(DUP_FINGERPRINT, [], |r| r.get(0))?;
        if let Some((k, groups)) = &*self.dup_cache.lock().unwrap_or_else(|e| e.into_inner()) {
            if *k == key {
                return Ok(groups.clone());
            }
        }
        let groups = self.compute_duplicate_groups()?;
        *self.dup_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, groups.clone()));
        Ok(groups)
    }

    fn compute_duplicate_groups(&self) -> Result<Vec<Vec<i64>>> {
        let (mut items, apart) = {
            let conn = self.read();
            let mut st = conn.prepare(
                "SELECT i.id, i.kind, i.width, i.height, i.duration_ms, i.phash, COALESCE(o.text, '')
                 FROM items i LEFT JOIN ocr o ON o.item_id = i.id
                 WHERE i.phash IS NOT NULL AND i.kind != 'text' AND i.deleted_at IS NULL",
            )?;
            let items = st
                .query_map([], |r| {
                    let (w, h): (Option<i64>, Option<i64>) = (r.get(2)?, r.get(3)?);
                    let text: String = r.get(6)?;
                    let words = words_of(&text);
                    Ok(Candidate {
                        id: r.get(0)?,
                        video: r.get::<_, String>(1)? == "video",
                        aspect: w.unwrap_or(1).max(1) as f64 / h.unwrap_or(1).max(1) as f64,
                        duration: r.get(4)?,
                        phash: r.get::<_, i64>(5)? as u64,
                        word_count: words.len(),
                        words,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut st = conn.prepare("SELECT a, b FROM not_duplicates")?;
            let apart: HashSet<(i64, i64)> =
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            (items, apart)
        };

        // Words on lots of memes say nothing about which meme it is.
        let mut df: HashMap<String, usize> = HashMap::new();
        for c in &items {
            for w in &c.words {
                *df.entry(w.clone()).or_default() += 1;
            }
        }
        let common = 15.max(items.len() / 100);
        for c in &mut items {
            c.words.retain(|w| df.get(w).copied().unwrap_or(0) <= common);
        }

        // The bit-distance check rules out almost every pair; keep the hashes side by side so
        // that loop stays fast as the library grows.
        let hashes: Vec<u64> = items.iter().map(|c| c.phash).collect();
        let mut parent: Vec<usize> = (0..items.len()).collect();
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        for i in 0..items.len() {
            let hi = hashes[i];
            for j in i + 1..items.len() {
                if (hi ^ hashes[j]).count_ones() > MAX_DISTANCE {
                    continue;
                }
                let (a, b) = (&items[i], &items[j]);
                if !same(a, b) {
                    continue;
                }
                if apart.contains(&(a.id.min(b.id), a.id.max(b.id))) {
                    continue;
                }
                let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
                parent[ri] = rj;
            }
        }
        let mut groups: HashMap<usize, Vec<i64>> = HashMap::new();
        for i in 0..items.len() {
            let r = root(&mut parent, i);
            groups.entry(r).or_default().push(items[i].id);
        }
        let mut out: Vec<Vec<i64>> = groups.into_values().filter(|g| g.len() > 1).collect();
        for g in &mut out {
            g.sort_unstable();
        }
        out.sort_by_key(|g| std::cmp::Reverse(*g.last().unwrap()));
        Ok(out)
    }

    /// Remember that these memes are different, so they aren't shown as duplicates again.
    pub fn mark_not_duplicates(&self, ids: &[i64]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut st = tx.prepare_cached("INSERT OR IGNORE INTO not_duplicates(a, b) VALUES (?1, ?2)")?;
            for (n, a) in ids.iter().enumerate() {
                for b in &ids[n + 1..] {
                    st.execute(params![a.min(b), a.max(b)])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Keep `keep` and delete `others`, after giving `keep` everything they had: folders, tags,
    /// favorite, title and note (when `keep` has none), the earliest post date, and their
    /// Discord copies (so links keep working without a new upload).
    pub fn merge_duplicates(&self, keep: i64, others: &[i64]) -> Result<()> {
        let others: Vec<i64> = others.iter().copied().filter(|o| *o != keep).collect();
        if others.is_empty() {
            return Ok(());
        }
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let exists: i64 = tx.query_row("SELECT COUNT(*) FROM items WHERE id = ?1", [keep], |r| r.get(0))?;
            if exists == 0 {
                bail!("that meme no longer exists");
            }
            for o in &others {
                tx.execute(
                    "INSERT OR IGNORE INTO item_folders(item_id, folder_id, added_at) SELECT ?1, folder_id, added_at FROM item_folders WHERE item_id = ?2",
                    params![keep, o],
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO item_tags(item_id, tag_id, source) SELECT ?1, tag_id, source FROM item_tags WHERE item_id = ?2",
                    params![keep, o],
                )?;
                tx.execute(
                    "UPDATE items SET
                       favorite = MAX(favorite, (SELECT favorite FROM items WHERE id = ?2)),
                       pinned_at = COALESCE(pinned_at, (SELECT pinned_at FROM items WHERE id = ?2)),
                       template_at = COALESCE(template_at, (SELECT template_at FROM items WHERE id = ?2)),
                       template_layout = COALESCE(template_layout, (SELECT template_layout FROM items WHERE id = ?2)),
                       title = CASE WHEN title = '' THEN (SELECT title FROM items WHERE id = ?2) ELSE title END,
                       note = CASE WHEN note = '' THEN (SELECT note FROM items WHERE id = ?2) ELSE note END,
                       created_at = MIN(created_at, (SELECT created_at FROM items WHERE id = ?2)),
                       last_used_at = MAX(COALESCE(last_used_at, 0), COALESCE((SELECT last_used_at FROM items WHERE id = ?2), 0))
                     WHERE id = ?1",
                    params![keep, o],
                )?;
                tx.execute("UPDATE items SET last_used_at = NULL WHERE id = ?1 AND last_used_at = 0", [keep])?;
                tx.execute("UPDATE discord_refs SET item_id = ?1 WHERE item_id = ?2", params![keep, o])?;
            }
            crate::fts::reindex_item(&tx, keep)?;
            tx.commit()?;
        }
        // To the trash, so a wrong pick can be undone.
        self.trash_items(&others)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> (tempfile::TempDir, Library) {
        let d = tempfile::tempdir().unwrap();
        let l = Library::open(d.path().join("lib")).unwrap();
        (d, l)
    }

    /// A picture meme with a perceptual hash and the text read from it.
    fn meme(lib: &Library, id: i64, phash: u64, size: (i64, i64), text: &str) {
        let conn = lib.conn();
        conn.execute(
            "INSERT INTO items(id, kind, hash, ext, size, width, height, phash, created_at, added_at) VALUES (?1, 'image', ?2, 'png', 1, ?3, ?4, ?5, ?1, ?1)",
            params![id, format!("{id:064x}"), size.0, size.1, phash as i64],
        )
        .unwrap();
        if !text.is_empty() {
            conn.execute("INSERT INTO ocr(item_id, text, engine, done_at) VALUES (?1, ?2, 'manual', 0)", params![id, text]).unwrap();
        }
    }

    #[test]
    fn finds_reposts_but_not_different_text_on_one_template() {
        let (_d, lib) = lib();
        let base = 0x5a5a_1234_f0f0_0ff0u64;
        // A repost: same picture (2 bits off after re-encoding), resized, same words.
        meme(&lib, 1, base, (720, 600), "the opps forced him to get squeaky clean");
        meme(&lib, 2, base ^ 0b11, (1080, 900), "the opps forced him to get squeaky clean");
        // One template, other words: not the same meme.
        meme(&lib, 3, base ^ (0xff << 32), (770, 525), "gartic phone moh and rubric having a party");
        meme(&lib, 4, base ^ (0xff << 32) ^ 1, (770, 525), "gartic phone sally the girl car in cars");
        // Pictures without text: only near-identical ones count.
        meme(&lib, 5, 0x1111_0000_ffff_0000, (500, 500), "");
        meme(&lib, 6, 0x1111_0000_ffff_0007, (500, 500), "");
        meme(&lib, 7, 0x1111_0000_ffff_03ff, (500, 500), "");
        // Same picture, different shape (a crop): not a duplicate.
        meme(&lib, 8, base, (300, 900), "the opps forced him to get squeaky clean");

        assert_eq!(lib.duplicate_groups().unwrap(), vec![vec![5, 6], vec![1, 2]]);

        lib.mark_not_duplicates(&[5, 6]).unwrap();
        assert_eq!(lib.duplicate_groups().unwrap(), vec![vec![1, 2]]);
    }

    #[test]
    fn merging_keeps_folders_tags_and_discord_copy() {
        let (_d, lib) = lib();
        meme(&lib, 1, 7, (100, 100), "");
        meme(&lib, 2, 7, (100, 100), "");
        let f = lib.create_folder("reactions", None).unwrap();
        lib.add_to_folders(&[2], &[f]).unwrap();
        lib.add_tags(&[2], &["cat".into()], "manual").unwrap();
        lib.set_favorite(&[2], true).unwrap();
        lib.set_pinned(&[2], true).unwrap();
        lib.mark_used(&[2]).unwrap();
        lib.conn()
            .execute(
                "INSERT INTO discord_refs(item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, origin, posted_at)
                 VALUES (2, 'g', 'c', 'm', 'a', 'x.png', 1, 'https://cdn.discordapp.com/x.png', 'imported', 0)",
                [],
            )
            .unwrap();

        lib.merge_duplicates(1, &[2]).unwrap();
        let kept = lib.get_item(1).unwrap();
        assert_eq!(lib.trashed_ids(None).unwrap(), vec![2], "the other copy goes to the trash");
        assert!(lib.duplicate_groups().unwrap().is_empty(), "and out of the duplicates");
        assert_eq!(kept.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["reactions"]);
        assert_eq!(kept.tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["cat"]);
        assert!(kept.summary.favorite);
        assert!(kept.summary.pinned, "a pin on the copy stays with the kept meme");
        assert_eq!(kept.discord.len(), 1, "the Discord copy now belongs to the kept meme");
        assert_eq!(lib.recently_used(10).unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(lib.search(&crate::search::SearchRequest { query: "tag:cat".into(), ..Default::default() }).unwrap().items[0].id, 1);
    }
}
