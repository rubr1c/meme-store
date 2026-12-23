use crate::models::*;
use crate::search::{self, SearchRequest};
use crate::storage::{Storage, Stored};
use crate::{db, fts, jobs, now_ms, tags};
use anyhow::{anyhow, bail, Result};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// The whole meme library: one SQLite database plus the content-addressed file store.
pub struct Library {
    pub storage: Storage,
    conn: Mutex<Connection>,
    /// Read-only connections for the UI (search, details, lists). With WAL they read while
    /// `conn` writes, so the UI never waits behind background jobs, imports or backups.
    readers: Vec<Mutex<Connection>>,
    /// Duplicate groups, kept until the pictures or their text change.
    pub(crate) dup_cache: Mutex<Option<(String, Vec<Vec<i64>>)>>,
}

#[derive(Debug, Clone, Default)]
pub struct AddOptions {
    pub folder_id: Option<i64>,
    pub tags: Vec<String>,
    pub tag_source: Option<&'static str>,
    /// Original timestamp (file mtime, Discord post time). Defaults to now.
    pub created_at: Option<i64>,
    pub source_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub kind: Kind,
    pub hash: Option<String>,
    pub media_path: Option<String>,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddOutcome {
    pub item_id: i64,
    /// False when the same file was already in the library.
    pub created: bool,
    pub kind: Kind,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub items: Vec<ItemSummary>,
    pub total: i64,
    /// Nothing matched exactly, so these are close matches (words read a bit differently,
    /// e.g. `C0DE` for `code`).
    pub fuzzy: bool,
    /// These were found by what the pictures show, not by words.
    pub look: bool,
}

/// At most this many close matches are listed.
const FUZZY_MAX: usize = 1000;

/// Read-only connections kept open for the UI.
const READERS: usize = 2;

const SUMMARY_COLS: &str = "i.id, i.kind, i.hash, i.ext, i.width, i.height, i.duration_ms, i.title, i.source_name,
    i.favorite, i.has_thumb, substr(i.text_body, 1, 280),
    EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = i.id), i.size, i.pinned_at IS NOT NULL,
    i.template_at IS NOT NULL";

impl Library {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let storage = Storage::new(&root)?;
        storage.clean_tmp();
        let path = root.join("library.db");
        let conn = db::open(&path)?;
        jobs::reset_running(&conn)?;
        let readers = (0..READERS).map(|_| db::open_reader(&path).map(Mutex::new)).collect::<Result<Vec<_>>>()?;
        Ok(Self { storage, conn: Mutex::new(conn), readers, dup_cache: Mutex::new(None) })
    }

    pub fn root(&self) -> &Path {
        self.storage.root()
    }

    // ------------------------------------------------------------- backup / restore

    /// Grows by one on every change worth backing up (items, tags, folders, text, Discord links).
    pub fn change_counter(&self) -> Result<i64> {
        Ok(self.read().query_row("SELECT n FROM change_counter WHERE id = 1", [], |r| r.get(0))?)
    }

    /// Write a consistent, compacted copy of the database to `dest`.
    pub fn snapshot_db(&self, dest: &Path) -> Result<()> {
        let _ = std::fs::remove_file(dest);
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        // VACUUM INTO needs a writable connection (it can't run on the read-only ones).
        // The library is a few MB, so this holds the writer for milliseconds.
        self.conn().execute("VACUUM INTO ?1", [dest.to_string_lossy()])?;
        Ok(())
    }

    /// Replace this library's database with the backup at `src` (upgraded to the current
    /// schema first). Media files are left alone; see [`Library::items_missing_files`].
    pub fn restore_db(&self, src: &Path) -> Result<()> {
        // Opening runs the migrations on the copy and refuses one from a newer app version.
        drop(db::open_no_backup(src)?);
        let src_conn = Connection::open(src)?;
        let mut conn = self.conn();
        {
            let backup = rusqlite::backup::Backup::new(&src_conn, &mut conn)?;
            backup.run_to_completion(2000, std::time::Duration::ZERO, None)?;
        }
        jobs::reset_running(&conn)?;
        drop(conn);
        *self.dup_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    /// Items whose file isn't on this computer (e.g. after restoring on a new PC).
    pub fn items_missing_files(&self) -> Result<Vec<i64>> {
        let rows: Vec<(i64, String, String)> = {
            let conn = self.read();
            let mut stmt = conn.prepare("SELECT id, hash, ext FROM items WHERE hash IS NOT NULL AND deleted_at IS NULL")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<_, _>>()?
        };
        Ok(rows.into_iter().filter(|(_, h, e)| !self.storage.media_path(h, e).exists()).map(|(id, _, _)| id).collect())
    }

    /// Lock the database. Keep the guard short-lived; never hold it across slow work.
    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A read-only connection (a free one if there is one). Sees everything `conn` committed.
    pub fn read(&self) -> MutexGuard<'_, Connection> {
        for r in &self.readers {
            if let Ok(g) = r.try_lock() {
                return g;
            }
        }
        self.readers[0].lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------------------------------------------------------------- adding

    /// Copy a file into the library (or reuse the existing copy) and register it.
    pub fn add_file(&self, src: &Path, opts: &AddOptions) -> Result<AddOutcome> {
        let stored = self.storage.ingest_copy(src)?;
        let mut opts = opts.clone();
        if opts.source_name.is_none() {
            opts.source_name = src.file_name().map(|n| n.to_string_lossy().into_owned());
        }
        if opts.created_at.is_none() {
            opts.created_at = std::fs::metadata(src)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
        }
        self.register_stored(&stored, &opts)
    }

    /// Register a file that is already in the store (e.g. a finished download).
    pub fn register_stored(&self, stored: &Stored, opts: &AddOptions) -> Result<AddOutcome> {
        let (width, height) = match stored.kind {
            Kind::Image | Kind::Gif => imagesize::size(&stored.path)
                .map(|s| (Some(s.width as i64), Some(s.height as i64)))
                .unwrap_or((None, None)),
            _ => (None, None),
        };
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let existing: Option<(i64, String)> = tx
            .query_row("SELECT id, kind FROM items WHERE hash = ?1", [&stored.hash], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let (item_id, created, kind) = match existing {
            Some((id, kind)) => {
                // Adding a meme that is in the trash takes it out again, as if new.
                tx.execute(
                    "UPDATE items SET deleted_at = NULL, added_at = ?2 WHERE id = ?1 AND deleted_at IS NOT NULL",
                    params![id, now_ms()],
                )?;
                // Already organised memes stay where the user put them.
                if let Some(folder) = opts.folder_id {
                    tx.execute(
                        "INSERT INTO item_folders(item_id, folder_id, added_at) SELECT ?1, ?2, ?3
                         WHERE NOT EXISTS (SELECT 1 FROM item_folders WHERE item_id = ?1)",
                        params![id, folder, now_ms()],
                    )?;
                }
                // An earlier occurrence (e.g. older Discord post) keeps the oldest timestamp.
                if let Some(ts) = opts.created_at {
                    tx.execute("UPDATE items SET created_at = MIN(created_at, ?2) WHERE id = ?1", params![id, ts])?;
                }
                (id, false, Kind::parse(&kind).unwrap_or(stored.kind))
            }
            None => {
                let now = now_ms();
                tx.execute(
                    "INSERT INTO items(kind, hash, ext, size, width, height, source_name, created_at, added_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        stored.kind.as_str(),
                        stored.hash,
                        stored.ext,
                        stored.size,
                        width,
                        height,
                        opts.source_name.clone().unwrap_or_default(),
                        opts.created_at.unwrap_or(now),
                        now
                    ],
                )?;
                let id = tx.last_insert_rowid();
                if let Some(folder) = opts.folder_id {
                    tx.execute("INSERT INTO item_folders(item_id, folder_id, added_at) VALUES (?1, ?2, ?3)", params![id, folder, now])?;
                }
                jobs::enqueue(&tx, jobs::THUMB, Some(id), serde_json::Value::Null)?;
                // A sound has no picture to read text from.
                if stored.kind != Kind::Audio {
                    jobs::enqueue(&tx, jobs::OCR, Some(id), serde_json::Value::Null)?;
                }
                (id, true, stored.kind)
            }
        };
        add_tags_tx(&tx, &[item_id], &opts.tags, opts.tag_source.unwrap_or("manual"))?;
        fts::reindex_item(&tx, item_id)?;
        tx.commit()?;
        Ok(AddOutcome { item_id, created, kind })
    }

    pub fn add_text(&self, title: &str, body: &str, folder_id: Option<i64>, tag_names: &[String]) -> Result<i64> {
        if body.trim().is_empty() {
            bail!("text is empty");
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        tx.execute(
            "INSERT INTO items(kind, title, text_body, created_at, added_at) VALUES ('text', ?1, ?2, ?3, ?3)",
            params![title.trim(), body, now],
        )?;
        let id = tx.last_insert_rowid();
        if let Some(folder) = folder_id {
            tx.execute("INSERT INTO item_folders(item_id, folder_id, added_at) VALUES (?1, ?2, ?3)", params![id, folder, now])?;
        }
        add_tags_tx(&tx, &[id], tag_names, "manual")?;
        fts::reindex_item(&tx, id)?;
        tx.commit()?;
        Ok(id)
    }

    // ---------------------------------------------------------------- reading

    pub fn search(&self, req: &SearchRequest) -> Result<SearchResult> {
        let built = search::build(req);
        let limit = req.limit.unwrap_or(200).clamp(1, 5000);
        let conn = self.read();

        let (from, mut params) = if let Some(m) = &built.fts_match {
            (
                "items i JOIN items_fts ON items_fts.rowid = i.id AND items_fts MATCH ?".to_string(),
                vec![rusqlite::types::Value::Text(m.clone())],
            )
        } else {
            ("items i".to_string(), vec![])
        };
        params.extend(built.params.iter().cloned());

        let count_sql = format!("SELECT COUNT(*) FROM {from} WHERE {}", built.where_sql);
        let total: i64 = conn.query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;

        let sql = format!(
            "SELECT {SUMMARY_COLS} FROM {from} WHERE {} ORDER BY {} LIMIT {limit} OFFSET {}",
            built.where_sql,
            built.order_sql,
            req.offset.max(0)
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let items = stmt
            .query_map(params_from_iter(params.iter()), |r| self.summary_from_row(r))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if total == 0 {
            if let Some(r) = self.search_fuzzy(&conn, req, limit)? {
                return Ok(r);
            }
        }
        Ok(SearchResult { items, total, fuzzy: false, look: false })
    }

    /// When nothing matches exactly: memes whose text contains every typed word give or take
    /// a letter or two (OCR often misreads one). Filters still apply.
    fn search_fuzzy(&self, conn: &Connection, req: &SearchRequest, limit: i64) -> Result<Option<SearchResult>> {
        let terms = search::parse(&req.query);
        let mut words: Vec<(Vec<char>, usize)> = Vec::new();
        let mut rest = Vec::new();
        for t in terms {
            match t {
                search::Term::Text { value, negate: false } => {
                    words.push((search::fold_for_fuzzy(&value), search::fuzzy_budget(&value)));
                }
                other => rest.push(other),
            }
        }
        if words.iter().all(|(_, budget)| *budget == 0) {
            return Ok(None); // only short words: a loose match would find everything
        }
        let built = search::build_terms(&rest, req);
        let sql = format!(
            "SELECT i.id, items_fts.title || ' ' || items_fts.note || ' ' || items_fts.body || ' ' || items_fts.tags || ' ' || items_fts.ocr
             FROM items i JOIN items_fts ON items_fts.rowid = i.id WHERE {} ORDER BY i.added_at DESC, i.id DESC",
            built.where_sql
        );
        let mut hits: Vec<(usize, i64)> = Vec::new();
        {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(built.params.iter()))?;
            while let Some(r) = rows.next()? {
                let text = search::fold_for_fuzzy(&r.get::<_, String>(1)?);
                let mut score = 0;
                let all = words.iter().all(|(w, budget)| {
                    let d = search::substring_distance(w, &text);
                    score += d;
                    d <= *budget
                });
                if all {
                    hits.push((score, r.get(0)?));
                }
            }
        }
        if hits.is_empty() {
            return Ok(None);
        }
        // Closest first; the list is already newest first, and the sort keeps that order.
        hits.sort_by_key(|(score, _)| *score);
        hits.truncate(FUZZY_MAX);
        let total = hits.len() as i64;
        let page: Vec<i64> = hits.iter().skip(req.offset.max(0) as usize).take(limit as usize).map(|(_, id)| *id).collect();
        let items = self.summaries_with(conn, &page)?;
        Ok(Some(SearchResult { items, total, fuzzy: true, look: false }))
    }

    /// The memes among `ranked` (content hashes, best first) that pass the query's filters
    /// (`type:`, `is:`, the folder…), in that order. The query's plain words are left out:
    /// the ranking stands in for them (picture search).
    pub fn search_ranked(&self, req: &SearchRequest, ranked: &[String]) -> Result<SearchResult> {
        let terms: Vec<search::Term> =
            search::parse(&req.query).into_iter().filter(|t| !matches!(t, search::Term::Text { negate: false, .. })).collect();
        let built = search::build_terms(&terms, req);
        let limit = req.limit.unwrap_or(200).clamp(1, 5000) as usize;
        let conn = self.read();
        let sql = format!(
            "SELECT {SUMMARY_COLS} FROM items i JOIN items_fts ON items_fts.rowid = i.id
             WHERE {} AND i.hash IN (SELECT value FROM json_each(?))",
            built.where_sql
        );
        let mut params = built.params.clone();
        params.push(rusqlite::types::Value::Text(serde_json::to_string(ranked)?));
        let place: std::collections::HashMap<&str, usize> = ranked.iter().enumerate().map(|(i, h)| (h.as_str(), i)).collect();
        let mut stmt = conn.prepare(&sql)?;
        let mut found = stmt
            .query_map(params_from_iter(params.iter()), |r| {
                let hash: Option<String> = r.get(2)?;
                Ok((hash.and_then(|h| place.get(h.as_str()).copied()).unwrap_or(usize::MAX), self.summary_from_row(r)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        found.sort_by_key(|(at, _)| *at);
        let total = found.len() as i64;
        let items = found.into_iter().skip(req.offset.max(0) as usize).take(limit).map(|(_, i)| i).collect();
        Ok(SearchResult { items, total, fuzzy: false, look: true })
    }

    /// Every meme with a picture to look at: (content hash, the thumbnail's file, in the trash).
    pub fn pictures(&self) -> Result<Vec<(String, PathBuf, bool)>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT hash, deleted_at IS NOT NULL FROM items
             WHERE hash IS NOT NULL AND has_thumb = 1 AND kind IN ('image', 'gif', 'video') ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let hash: String = r.get(0)?;
            let thumb = self.storage.thumb_path(&hash);
            Ok((hash, thumb, r.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A meme's content hash (text memes have none).
    pub fn hash_of(&self, id: i64) -> Result<Option<String>> {
        Ok(self.read().query_row("SELECT hash FROM items WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    /// The start of the text read from each of these memes' pictures (memes without any are
    /// left out).
    pub fn ocr_snippets(&self, ids: &[i64], chars: usize) -> Result<std::collections::HashMap<i64, String>> {
        let conn = self.read();
        let list = serde_json::to_string(ids)?;
        let mut stmt = conn.prepare_cached("SELECT o.item_id, substr(o.text, 1, ?2) FROM json_each(?1) j JOIN ocr o ON o.item_id = j.value")?;
        let rows = stmt.query_map(rusqlite::params![list, chars as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Grid entries for these memes, in this order (missing ones are left out).
    pub fn summaries(&self, ids: &[i64]) -> Result<Vec<ItemSummary>> {
        self.summaries_with(&self.read(), ids)
    }

    fn summaries_with(&self, conn: &Connection, ids: &[i64]) -> Result<Vec<ItemSummary>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let list = serde_json::to_string(ids)?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {SUMMARY_COLS} FROM json_each(?1) j JOIN items i ON i.id = j.value ORDER BY j.key"
        ))?;
        let rows = stmt.query_map([list], |r| self.summary_from_row(r))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn summary_from_row(&self, r: &Row) -> rusqlite::Result<ItemSummary> {
        let kind: String = r.get(1)?;
        let kind = Kind::parse(&kind).unwrap_or(Kind::Image);
        let hash: Option<String> = r.get(2)?;
        let ext: String = r.get(3)?;
        let has_thumb: bool = r.get(10)?;
        let media_path = hash
            .as_deref()
            .map(|h| self.storage.media_path(h, &ext).to_string_lossy().into_owned());
        let thumb_path = match (&hash, has_thumb) {
            (Some(h), true) => Some(self.storage.thumb_path(h).to_string_lossy().into_owned()),
            _ => None,
        };
        Ok(ItemSummary {
            id: r.get(0)?,
            kind,
            ext,
            width: r.get(4)?,
            height: r.get(5)?,
            duration_ms: r.get(6)?,
            title: r.get(7)?,
            source_name: r.get(8)?,
            favorite: r.get(9)?,
            media_path,
            thumb_path,
            text_preview: r.get(11)?,
            on_discord: r.get(12)?,
            size: r.get(13)?,
            pinned: r.get(14)?,
            template: r.get(15)?,
        })
    }

    pub fn get_item(&self, id: i64) -> Result<ItemDetail> {
        let conn = self.read();
        let (summary, hash, size, note, text_body, created_at, added_at, template_layout) = conn
            .query_row(
                &format!(
                    "SELECT {SUMMARY_COLS}, i.note, i.text_body, i.created_at, i.added_at, i.template_layout
                     FROM items i WHERE i.id = ?1"
                ),
                [id],
                |r| {
                    Ok((
                        self.summary_from_row(r)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(13)?, // i.size, a summary column
                        // After the summary's 16 columns:
                        r.get::<_, String>(16)?,
                        r.get::<_, String>(17)?,
                        r.get::<_, i64>(18)?,
                        r.get::<_, i64>(19)?,
                        r.get::<_, Option<String>>(20)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| anyhow!("item {id} not found"))?;

        let tags = {
            let mut stmt = conn.prepare(
                "SELECT t.name, it.source FROM item_tags it JOIN tags t ON t.id = it.tag_id
                 WHERE it.item_id = ?1 ORDER BY it.source = 'ocr', t.name",
            )?;
            let rows = stmt.query_map([id], |r| Ok(ItemTag { name: r.get(0)?, source: r.get(1)? }))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let ocr_text: Option<String> =
            conn.query_row("SELECT text FROM ocr WHERE item_id = ?1", [id], |r| r.get(0)).optional()?;
        let discord = discord_refs_for(&conn, id)?;
        let (upload_state, upload_error): (Option<String>, Option<String>) = if discord.is_empty() {
            conn.query_row(
                "SELECT status, last_error FROM jobs WHERE kind = 'upload' AND item_id = ?1 ORDER BY id DESC LIMIT 1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .map(|(status, error)| {
                let failed = status == "failed";
                (Some(status), error.filter(|e| failed && !e.is_empty()))
            })
            .unwrap_or((None, None))
        } else {
            (None, None)
        };
        let folder_ids: Vec<i64> = {
            let mut stmt = conn.prepare("SELECT folder_id FROM item_folders WHERE item_id = ?1 ORDER BY added_at")?;
            let rows = stmt.query_map([id], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut folders = Vec::new();
        for fid in folder_ids {
            let path = folder_path(&conn, Some(fid))?;
            if let Some(last) = path.last() {
                folders.push(ItemFolder {
                    id: fid,
                    name: last.name.clone(),
                    path: path.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(" › "),
                });
            }
        }

        Ok(ItemDetail {
            summary,
            hash,
            size,
            note,
            text_body,
            folders,
            tags,
            ocr_text,
            discord,
            upload_state,
            upload_error,
            created_at,
            added_at,
            template_layout,
        })
    }

    /// Absolute path of an item's media file (None for text items).
    pub fn media_path(&self, id: i64) -> Result<Option<(PathBuf, Kind)>> {
        let conn = self.read();
        let row: (String, Option<String>, String) = conn.query_row(
            "SELECT kind, hash, ext FROM items WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let kind = Kind::parse(&row.0).unwrap_or(Kind::Image);
        Ok(row.1.map(|h| (self.storage.media_path(&h, &row.2), kind)))
    }

    pub fn stats(&self) -> Result<LibraryStats> {
        let conn = self.read();
        Ok(conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(kind = 'image'), 0), COALESCE(SUM(kind = 'gif'), 0),
                    COALESCE(SUM(kind = 'video'), 0), COALESCE(SUM(kind = 'text'), 0),
                    COALESCE(SUM(favorite), 0),
                    COALESCE(SUM(NOT EXISTS (SELECT 1 FROM item_tags it WHERE it.item_id = items.id)), 0),
                    COALESCE(SUM(NOT EXISTS (SELECT 1 FROM item_folders m WHERE m.item_id = items.id)), 0),
                    COALESCE(SUM(EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = items.id)), 0),
                    COALESCE(SUM(size), 0),
                    (SELECT COUNT(*) FROM items WHERE deleted_at IS NOT NULL),
                    COALESCE(SUM(kind != 'text' AND NOT EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = items.id)), 0),
                    COALESCE(SUM(kind = 'audio'), 0),
                    COALESCE(SUM(pinned_at IS NOT NULL), 0),
                    COALESCE(SUM(template_at IS NOT NULL), 0)
             FROM items WHERE deleted_at IS NULL",
            [],
            |r| {
                Ok(LibraryStats {
                    items: r.get(0)?,
                    images: r.get(1)?,
                    gifs: r.get(2)?,
                    videos: r.get(3)?,
                    texts: r.get(4)?,
                    favorites: r.get(5)?,
                    untagged: r.get(6)?,
                    unfiled: r.get(7)?,
                    on_discord: r.get(8)?,
                    not_on_discord: r.get(11)?,
                    sounds: r.get(12)?,
                    pinned: r.get(13)?,
                    templates: r.get(14)?,
                    bytes: r.get(9)?,
                    trashed: r.get(10)?,
                })
            },
        )?)
    }

    // ---------------------------------------------------------------- editing

    pub fn update_item(&self, id: i64, patch: &ItemPatch) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if let Some(t) = &patch.title {
            tx.execute("UPDATE items SET title = ?2 WHERE id = ?1", params![id, t.trim()])?;
        }
        if let Some(n) = &patch.note {
            tx.execute("UPDATE items SET note = ?2 WHERE id = ?1", params![id, n])?;
        }
        if let Some(b) = &patch.text_body {
            tx.execute("UPDATE items SET text_body = ?2 WHERE id = ?1", params![id, b])?;
        }
        if let Some(f) = patch.favorite {
            tx.execute("UPDATE items SET favorite = ?2 WHERE id = ?1", params![id, f])?;
        }
        fts::reindex_item(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Note that these memes were just used (copied, pasted from the picker), for "Recent".
    pub fn mark_used(&self, ids: &[i64]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        {
            let mut st = tx.prepare_cached("UPDATE items SET last_used_at = ?2, use_count = use_count + 1 WHERE id = ?1")?;
            for id in ids {
                st.execute(params![id, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The memes used before, those used often and lately first (the quick picker's list).
    pub fn recently_used(&self, limit: i64) -> Result<Vec<ItemSummary>> {
        Ok(self
            .search(&SearchRequest { query: "is:recent".into(), limit: Some(limit), sort: search::Sort::Frecent, ..Default::default() })?
            .items)
    }

    /// Pin memes to the top of the quick picker, or take them off. Pins keep the order they
    /// were made in; pinning one that is pinned already leaves it where it is.
    pub fn set_pinned(&self, ids: &[i64], pinned: bool) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let now = now_ms();
            let mut st = tx.prepare_cached(if pinned {
                "UPDATE items SET pinned_at = ?2 WHERE id = ?1 AND pinned_at IS NULL"
            } else {
                "UPDATE items SET pinned_at = NULL WHERE id = ?1 AND ?2 IS NOT NULL"
            })?;
            for (n, id) in ids.iter().enumerate() {
                st.execute(params![id, now + n as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Make a meme a template for the meme maker (or stop it being one). `layout` is where its
    /// texts go, as the meme maker wrote it; None keeps the layout it has.
    pub fn set_template(&self, id: i64, on: bool, layout: Option<&str>) -> Result<()> {
        let conn = self.conn();
        if on {
            conn.execute(
                "UPDATE items SET template_at = COALESCE(template_at, ?2), template_layout = COALESCE(?3, template_layout) WHERE id = ?1",
                params![id, now_ms(), layout],
            )?;
        } else {
            conn.execute("UPDATE items SET template_at = NULL, template_layout = NULL WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn set_favorite(&self, ids: &[i64], favorite: bool) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut st = tx.prepare_cached("UPDATE items SET favorite = ?2 WHERE id = ?1")?;
            for id in ids {
                st.execute(params![id, favorite])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_tags(&self, ids: &[i64], names: &[String], source: &str) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        add_tags_tx(&tx, ids, names, source)?;
        for id in ids {
            fts::reindex_item(&tx, *id)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_tags(&self, ids: &[i64], names: &[String]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for id in ids {
            for name in names.iter().filter_map(|n| tags::normalize(n)) {
                tx.execute(
                    "DELETE FROM item_tags WHERE item_id = ?1 AND tag_id = (SELECT id FROM tags WHERE name = ?2)",
                    params![id, name],
                )?;
            }
            fts::reindex_item(&tx, *id)?;
        }
        prune_tags(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Replace OCR text and OCR-sourced tags for an item (manual tags are untouched).
    pub fn set_ocr(&self, id: i64, text: &str, engine: &str, confidence: Option<f32>) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO ocr(item_id, text, engine, confidence, done_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(item_id) DO UPDATE SET text = excluded.text, engine = excluded.engine,
               confidence = excluded.confidence, done_at = excluded.done_at",
            params![id, text, engine, confidence, now_ms()],
        )?;
        fts::reindex_item(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Move memes out of `from` (that folder and its subfolders; every folder when None) and
    /// into `to` (None = take them out, leaving them unfiled if nothing else holds them).
    pub fn move_items(&self, ids: &[i64], from: Option<i64>, to: Option<i64>) -> Result<()> {
        if from.is_some() && from == to {
            return Ok(());
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        {
            let mut out_of_subtree = tx.prepare_cached(&format!("DELETE FROM item_folders WHERE item_id = ?1 AND folder_id IN ({SUBTREE})"))?;
            let mut out_of_all = tx.prepare_cached("DELETE FROM item_folders WHERE item_id = ?1")?;
            let mut put = tx.prepare_cached("INSERT OR IGNORE INTO item_folders(item_id, folder_id, added_at) VALUES (?1, ?2, ?3)")?;
            for id in ids {
                match from {
                    Some(f) => out_of_subtree.execute(params![id, f])?,
                    None => out_of_all.execute([id])?,
                };
                if let Some(t) = to {
                    put.execute(params![id, t, now])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Put memes into these folders as well. Nothing is copied: one file, many folders.
    pub fn add_to_folders(&self, ids: &[i64], folder_ids: &[i64]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        {
            let mut put = tx.prepare_cached("INSERT OR IGNORE INTO item_folders(item_id, folder_id, added_at) VALUES (?1, ?2, ?3)")?;
            for id in ids {
                for f in folder_ids {
                    put.execute(params![id, f, now])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Take memes out of these folders (exactly these, not subfolders).
    pub fn remove_from_folders(&self, ids: &[i64], folder_ids: &[i64]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut take = tx.prepare_cached("DELETE FROM item_folders WHERE item_id = ?1 AND folder_id = ?2")?;
            for id in ids {
                for f in folder_ids {
                    take.execute(params![id, f])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// (item, folder) pairs for these memes, e.g. to undo a move.
    pub fn memberships(&self, ids: &[i64]) -> Result<Vec<(i64, i64)>> {
        let conn = self.read();
        let mut stmt = conn.prepare("SELECT item_id, folder_id FROM item_folders WHERE item_id = ?1")?;
        let mut out = Vec::new();
        for id in ids {
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    /// Replace the folders of these memes with exactly `pairs` (undo of a move).
    pub fn set_memberships(&self, ids: &[i64], pairs: &[(i64, i64)]) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        for id in ids {
            tx.execute("DELETE FROM item_folders WHERE item_id = ?1", [id])?;
        }
        for (item, folder) in pairs.iter().filter(|(i, _)| ids.contains(i)) {
            tx.execute(
                "INSERT OR IGNORE INTO item_folders(item_id, folder_id, added_at)
                 SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM folders WHERE id = ?2)",
                params![item, folder, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// For each folder holding any of these memes: how many of them it holds.
    pub fn folder_counts_for(&self, ids: &[i64]) -> Result<Vec<(i64, i64)>> {
        let mut counts = std::collections::HashMap::<i64, i64>::new();
        for (_, f) in self.memberships(ids)? {
            *counts.entry(f).or_default() += 1;
        }
        Ok(counts.into_iter().collect())
    }

    /// Move memes to the trash. They keep their folders, tags and Discord copy, so
    /// restoring brings everything back. Returns how many were moved.
    pub fn trash_items(&self, ids: &[i64]) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let now = now_ms();
        let mut n = 0;
        {
            let mut st = tx.prepare_cached("UPDATE items SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL")?;
            for id in ids {
                n += st.execute(params![id, now])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    pub fn is_trashed(&self, id: i64) -> Result<bool> {
        Ok(self
            .read()
            .query_row("SELECT deleted_at IS NOT NULL FROM items WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(true))
    }

    /// Take memes back out of the trash.
    pub fn restore_items(&self, ids: &[i64]) -> Result<usize> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut n = 0;
        {
            let mut st = tx.prepare_cached("UPDATE items SET deleted_at = NULL WHERE id = ?1 AND deleted_at IS NOT NULL")?;
            for id in ids {
                n += st.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// An edited copy (`to`) of a meme (`from`) gets its folders, tags, title, note and favourite.
    /// With `replace` it takes the original's place as well (when it was added, how often it was
    /// used) and the original goes to the trash, so restoring it undoes the edit.
    pub fn adopt_details(&self, from: i64, to: i64, replace: bool) -> Result<()> {
        if from == to {
            bail!("the edit came out the same as the original");
        }
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let now = now_ms();
            tx.execute(
                "INSERT OR IGNORE INTO item_folders(item_id, folder_id, added_at) SELECT ?1, folder_id, ?3 FROM item_folders WHERE item_id = ?2",
                params![to, from, now],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO item_tags(item_id, tag_id, source) SELECT ?1, tag_id, source FROM item_tags WHERE item_id = ?2",
                params![to, from],
            )?;
            let n = tx.execute(
                "UPDATE items SET (favorite, title, note) = (SELECT favorite, title, note FROM items WHERE id = ?2) WHERE id = ?1",
                params![to, from],
            )?;
            if n == 0 {
                bail!("that meme no longer exists");
            }
            if replace {
                tx.execute(
                    "UPDATE items SET (created_at, added_at, last_used_at, use_count, pinned_at) =
                       (SELECT created_at, added_at, last_used_at, use_count, pinned_at FROM items WHERE id = ?2) WHERE id = ?1",
                    params![to, from],
                )?;
            }
            fts::reindex_item(&tx, to)?;
            tx.commit()?;
        }
        if replace {
            self.trash_items(&[from])?;
        }
        Ok(())
    }

    /// Memes in the trash, oldest first; `before` limits it to ones trashed before then.
    pub fn trashed_ids(&self, before: Option<i64>) -> Result<Vec<i64>> {
        let conn = self.read();
        let mut st = conn.prepare(
            "SELECT id FROM items WHERE deleted_at IS NOT NULL AND deleted_at < ?1 ORDER BY deleted_at",
        )?;
        let rows = st.query_map([before.unwrap_or(i64::MAX)], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Delete memes that have been in the trash longer than `days` days, for good.
    pub fn purge_trash(&self, days: i64) -> Result<usize> {
        let ids = self.trashed_ids(Some(now_ms() - days * 86_400_000))?;
        if ids.is_empty() {
            return Ok(0);
        }
        self.delete_items(&ids)
    }

    /// Delete memes for good: the database rows and the files (Discord copies stay).
    pub fn delete_items(&self, ids: &[i64]) -> Result<usize> {
        let mut removed: Vec<(String, String)> = Vec::new();
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            for id in ids {
                let row: Option<(Option<String>, String)> = tx
                    .query_row("SELECT hash, ext FROM items WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                tx.execute("DELETE FROM items_fts WHERE rowid = ?1", [id])?;
                tx.execute("DELETE FROM items WHERE id = ?1", [id])?;
                if let Some((Some(h), ext)) = row {
                    removed.push((h, ext));
                }
            }
            prune_tags(&tx)?;
            tx.commit()?;
        }
        for (h, ext) in &removed {
            self.storage.remove(h, ext);
        }
        Ok(ids.len())
    }

    /// What background jobs need to know about a meme's file (one cheap query).
    pub fn media_info(&self, id: i64) -> Result<Option<MediaInfo>> {
        let row = self
            .read()
            .query_row("SELECT kind, hash, ext, duration_ms FROM items WHERE id = ?1", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<i64>>(3)?))
            })
            .optional()?;
        Ok(row.map(|(kind, hash, ext, duration_ms)| MediaInfo {
            kind: Kind::parse(&kind).unwrap_or(Kind::Image),
            media_path: hash.as_deref().map(|h| self.storage.media_path(h, &ext).to_string_lossy().into_owned()),
            hash,
            duration_ms,
        }))
    }

    /// A "video" that turned out to hold only sound becomes a sound.
    pub fn set_kind(&self, id: i64, kind: Kind) -> Result<()> {
        self.conn().execute("UPDATE items SET kind = ?2 WHERE id = ?1", params![id, kind.as_str()])?;
        Ok(())
    }

    /// Store what making the thumbnail found out, in one write.
    /// `phash` is None for sounds: their thumbnail is a drawing of the sound, not a picture
    /// to compare (it would make every quiet clip a "duplicate" of the next).
    pub fn set_thumb_info(&self, id: i64, width: Option<i64>, height: Option<i64>, duration_ms: Option<i64>, phash: Option<i64>) -> Result<()> {
        self.conn().execute(
            "UPDATE items SET has_thumb = 1, width = COALESCE(?2, width), height = COALESCE(?3, height),
             duration_ms = COALESCE(?4, duration_ms), phash = ?5 WHERE id = ?1",
            params![id, width, height, duration_ms, phash],
        )?;
        Ok(())
    }

    /// Make every thumbnail again once when their size changed (e.g. sharper ones in a new
    /// version). The old thumbnails stay on screen until the new ones are ready.
    pub fn requeue_thumbs_if_size_changed(&self, size: u32) -> Result<usize> {
        let size = size.to_string();
        if self.get_setting("thumb_size")?.as_deref() == Some(size.as_str()) {
            return Ok(0);
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let n = tx.execute(
            "INSERT INTO jobs(kind, item_id, payload, status, next_run_at, created_at, updated_at)
             SELECT 'thumb', i.id, 'null', 'queued', ?1, ?1, ?1 FROM items i
             WHERE i.kind != 'text' AND i.hash IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.kind = 'thumb' AND j.item_id = i.id AND j.status IN ('queued', 'running'))",
            [now_ms()],
        )?;
        tx.execute(
            "INSERT INTO settings(key, value) VALUES ('thumb_size', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [&size],
        )?;
        tx.commit()?;
        Ok(n)
    }

    pub fn mark_thumb(&self, id: i64, has_thumb: bool) -> Result<()> {
        self.conn().execute("UPDATE items SET has_thumb = ?2 WHERE id = ?1", params![id, has_thumb])?;
        Ok(())
    }

    pub fn set_media_info(&self, id: i64, width: Option<i64>, height: Option<i64>, duration_ms: Option<i64>) -> Result<()> {
        self.conn().execute(
            "UPDATE items SET width = COALESCE(?2, width), height = COALESCE(?3, height),
             duration_ms = COALESCE(?4, duration_ms) WHERE id = ?1",
            params![id, width, height, duration_ms],
        )?;
        Ok(())
    }

    pub fn set_phash(&self, id: i64, phash: i64) -> Result<()> {
        self.conn().execute("UPDATE items SET phash = ?2 WHERE id = ?1", params![id, phash])?;
        Ok(())
    }

    // ---------------------------------------------------------------- folders

    pub fn list_folders(&self) -> Result<Vec<Folder>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT f.id, f.parent_id, f.name,
                    (SELECT COUNT(*) FROM item_folders m JOIN items i ON i.id = m.item_id
                      WHERE m.folder_id = f.id AND i.deleted_at IS NULL)
             FROM folders f ORDER BY f.name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Folder { id: r.get(0)?, parent_id: r.get(1)?, name: r.get(2)?, count: r.get(3)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn create_folder(&self, name: &str, parent_id: Option<i64>) -> Result<i64> {
        let name = clean_name(name)?;
        let conn = self.conn();
        if let Some(id) = find_folder(&conn, &name, parent_id)? {
            return Ok(id);
        }
        conn.execute(
            "INSERT INTO folders(parent_id, name, created_at) VALUES (?1, ?2, ?3)",
            params![parent_id, name, now_ms()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Find or create a nested folder path like `["discord", "memes-channel"]`.
    pub fn ensure_folder_path(&self, path: &[&str]) -> Result<Option<i64>> {
        let mut parent = None;
        for name in path {
            parent = Some(self.create_folder(name, parent)?);
        }
        Ok(parent)
    }

    pub fn rename_folder(&self, id: i64, name: &str) -> Result<()> {
        let name = clean_name(name)?;
        self.conn().execute("UPDATE folders SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    pub fn move_folder(&self, id: i64, new_parent: Option<i64>) -> Result<()> {
        let conn = self.conn();
        if let Some(p) = new_parent {
            // Refuse to move a folder into itself or one of its descendants.
            let is_descendant: bool = conn.query_row(
                "WITH RECURSIVE sub(id) AS (SELECT ?1 UNION ALL SELECT f.id FROM folders f JOIN sub ON f.parent_id = sub.id)
                 SELECT EXISTS (SELECT 1 FROM sub WHERE id = ?2)",
                params![id, p],
                |r| r.get(0),
            )?;
            if is_descendant {
                bail!("can't move a folder into itself");
            }
        }
        conn.execute("UPDATE folders SET parent_id = ?2 WHERE id = ?1", params![id, new_parent])?;
        Ok(())
    }

    /// Delete a folder. Its items and subfolders move up to the parent folder.
    pub fn delete_folder(&self, id: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let parent: Option<i64> = tx.query_row("SELECT parent_id FROM folders WHERE id = ?1", [id], |r| r.get(0))?;
        if let Some(p) = parent {
            tx.execute(
                "INSERT OR IGNORE INTO item_folders(item_id, folder_id, added_at)
                 SELECT item_id, ?2, added_at FROM item_folders WHERE folder_id = ?1",
                params![id, p],
            )?;
        }
        tx.execute("DELETE FROM item_folders WHERE folder_id = ?1", [id])?;
        tx.execute("UPDATE folders SET parent_id = ?2 WHERE parent_id = ?1", params![id, parent])?;
        tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    // ---------------------------------------------------------------- tags

    pub fn list_tags(&self) -> Result<Vec<TagCount>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT t.id, t.name, COUNT(i.id) FROM tags t
               JOIN item_tags it ON it.tag_id = t.id
               JOIN items i ON i.id = it.item_id AND i.deleted_at IS NULL
             GROUP BY t.id ORDER BY COUNT(i.id) DESC, t.name",
        )?;
        let rows = stmt.query_map([], |r| Ok(TagCount { id: r.get(0)?, name: r.get(1)?, count: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Tags on any of these memes, with how many of them carry each (most common first).
    pub fn tags_for(&self, ids: &[i64]) -> Result<Vec<(String, i64)>> {
        let conn = self.read();
        let mut stmt = conn.prepare_cached(
            "SELECT t.name, COUNT(*) FROM item_tags it JOIN tags t ON t.id = it.tag_id
             WHERE it.item_id IN (SELECT value FROM json_each(?1))
             GROUP BY t.id ORDER BY COUNT(*) DESC, t.name",
        )?;
        let rows = stmt.query_map([serde_json::to_string(ids)?], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Rename a tag; if the new name exists the two tags are merged.
    pub fn rename_tag(&self, id: i64, new_name: &str) -> Result<()> {
        let name = tags::normalize(new_name).ok_or_else(|| anyhow!("empty tag"))?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let affected: Vec<i64> = {
            let mut s = tx.prepare("SELECT item_id FROM item_tags WHERE tag_id = ?1")?;
            let rows = s.query_map([id], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let other: Option<i64> =
            tx.query_row("SELECT id FROM tags WHERE name = ?1 AND id != ?2", params![name, id], |r| r.get(0)).optional()?;
        match other {
            Some(target) => {
                tx.execute(
                    "INSERT OR IGNORE INTO item_tags(item_id, tag_id, source) SELECT item_id, ?2, source FROM item_tags WHERE tag_id = ?1",
                    params![id, target],
                )?;
                tx.execute("DELETE FROM tags WHERE id = ?1", [id])?;
            }
            None => {
                tx.execute("UPDATE tags SET name = ?2 WHERE id = ?1", params![id, name])?;
            }
        }
        for item in affected {
            fts::reindex_item(&tx, item)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_tag(&self, id: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let affected: Vec<i64> = {
            let mut s = tx.prepare("SELECT item_id FROM item_tags WHERE tag_id = ?1")?;
            let rows = s.query_map([id], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        tx.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        for item in affected {
            fts::reindex_item(&tx, item)?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---------------------------------------------------------------- saved searches & settings

    pub fn list_saved_searches(&self) -> Result<Vec<SavedSearch>> {
        let conn = self.read();
        let mut stmt = conn.prepare("SELECT id, name, query FROM saved_searches ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |r| Ok(SavedSearch { id: r.get(0)?, name: r.get(1)?, query: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn save_search(&self, name: &str, query: &str) -> Result<i64> {
        let name = clean_name(name)?;
        let conn = self.conn();
        conn.execute("INSERT INTO saved_searches(name, query) VALUES (?1, ?2)", params![name, query])?;
        Ok(conn.last_insert_rowid())
    }

    pub fn delete_saved_search(&self, id: i64) -> Result<()> {
        self.conn().execute("DELETE FROM saved_searches WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.read().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

// -------------------------------------------------------------------- helpers

fn clean_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("name can't be empty");
    }
    Ok(n.chars().take(120).collect())
}

fn find_folder(conn: &Connection, name: &str, parent: Option<i64>) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM folders WHERE name = ?1 COLLATE NOCASE AND parent_id IS ?2",
            params![name, parent],
            |r| r.get(0),
        )
        .optional()?)
}

/// A folder and all folders below it; `?2` is the folder id.
const SUBTREE: &str = "WITH RECURSIVE sub(id) AS (SELECT ?2 UNION ALL SELECT f.id FROM folders f JOIN sub ON f.parent_id = sub.id) SELECT id FROM sub";

fn folder_path(conn: &Connection, mut folder: Option<i64>) -> Result<Vec<FolderRef>> {
    let mut path = Vec::new();
    while let Some(id) = folder {
        let row: Option<(String, Option<i64>)> = conn
            .query_row("SELECT name, parent_id FROM folders WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((name, parent)) = row else { break };
        path.push(FolderRef { id, name });
        folder = parent;
        if path.len() > 64 {
            break;
        }
    }
    path.reverse();
    Ok(path)
}

fn add_tags_tx(conn: &Connection, ids: &[i64], names: &[String], source: &str) -> Result<()> {
    for name in names.iter().filter_map(|n| tags::normalize(n)) {
        conn.execute("INSERT OR IGNORE INTO tags(name) VALUES (?1)", [&name])?;
        let tag_id: i64 = conn.query_row("SELECT id FROM tags WHERE name = ?1", [&name], |r| r.get(0))?;
        for id in ids {
            // A manual tag wins over an automatic one with the same name.
            conn.execute(
                "INSERT INTO item_tags(item_id, tag_id, source) VALUES (?1, ?2, ?3)
                 ON CONFLICT(item_id, tag_id) DO UPDATE SET source = CASE WHEN excluded.source = 'manual' THEN 'manual' ELSE item_tags.source END",
                params![id, tag_id, source],
            )?;
        }
    }
    Ok(())
}

fn prune_tags(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM tags WHERE NOT EXISTS (SELECT 1 FROM item_tags it WHERE it.tag_id = tags.id)", [])?;
    Ok(())
}

pub fn discord_refs_for(conn: &Connection, item_id: i64) -> Result<Vec<DiscordRef>> {
    let mut stmt = conn.prepare(
        "SELECT id, guild_id, channel_id, message_id, attachment_id, filename, cdn_url, url_expires_at, origin, posted_at, size, shrunk
         FROM discord_refs WHERE item_id = ?1 ORDER BY shrunk, origin = 'uploaded' DESC, posted_at ASC",
    )?;
    let rows = stmt.query_map([item_id], |r| {
        Ok(DiscordRef {
            id: r.get(0)?,
            guild_id: r.get(1)?,
            channel_id: r.get(2)?,
            message_id: r.get(3)?,
            attachment_id: r.get(4)?,
            filename: r.get(5)?,
            cdn_url: r.get(6)?,
            url_expires_at: r.get(7)?,
            origin: r.get(8)?,
            posted_at: r.get(9)?,
            size: r.get(10)?,
            shrunk: r.get(11)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Sort;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path().join("lib")).unwrap();
        (dir, lib)
    }

    fn q(lib: &Library, query: &str) -> Vec<i64> {
        lib.search(&SearchRequest { query: query.into(), sort: Sort::Oldest, ..Default::default() })
            .unwrap()
            .items
            .into_iter()
            .map(|i| i.id)
            .collect()
    }

    /// An MP3 as ffmpeg writes it: an ID3 tag, then sound.
    fn mp3(n: u8) -> Vec<u8> {
        let mut b = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        b.extend([0xFF, 0xFB, 0x90, 0x64]);
        b.extend(std::iter::repeat(n).take(600));
        b
    }

    #[test]
    fn sounds_are_memes_without_picture_text_or_duplicates() {
        let (d, lib) = lib();
        let file = d.path().join("vine boom.mp3");
        std::fs::write(&file, mp3(1)).unwrap();
        let boom = lib.add_file(&file, &AddOptions::default()).unwrap();
        assert!(boom.created);
        let png = d.path().join("pic.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR not really a picture").unwrap();
        let pic = lib.add_file(&png, &AddOptions::default()).unwrap().item_id;
        let text = lib.add_text("pasta", "words", None, &[]).unwrap();

        let item = lib.get_item(boom.item_id).unwrap();
        assert_eq!(item.summary.kind, Kind::Audio);
        assert_eq!(item.summary.ext, "mp3");
        assert_eq!(item.summary.source_name, "vine boom.mp3");
        // A thumbnail (the waveform) is made; nothing is read from it.
        let jobs = |id: i64| -> Vec<String> {
            let conn = lib.conn();
            let mut st = conn.prepare("SELECT kind FROM jobs WHERE item_id = ?1 ORDER BY kind").unwrap();
            let kinds = st.query_map([id], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
            kinds
        };
        assert_eq!(jobs(boom.item_id), vec![jobs::THUMB]);
        assert_eq!(jobs(pic), vec![jobs::OCR, jobs::THUMB]);

        assert_eq!(q(&lib, "type:audio"), vec![boom.item_id]);
        assert_eq!(q(&lib, "type:sound"), vec![boom.item_id]);
        assert_eq!(q(&lib, "-type:sound"), vec![pic, text]);
        assert_eq!(q(&lib, "boom"), vec![boom.item_id], "found by its name");
        let stats = lib.stats().unwrap();
        assert_eq!((stats.items, stats.sounds, stats.images, stats.texts), (3, 1, 1, 1));
        assert_eq!(q(&lib, "is:nodiscord"), vec![boom.item_id, pic], "a sound is a file to keep on Discord too");

        // The thumbnail job stores the length and no fingerprint, so the duplicate finder
        // never pairs two sounds by their drawings.
        lib.set_thumb_info(boom.item_id, None, None, Some(1500), None).unwrap();
        let other = d.path().join("bruh.mp3");
        std::fs::write(&other, mp3(2)).unwrap();
        let bruh = lib.add_file(&other, &AddOptions::default()).unwrap().item_id;
        lib.set_thumb_info(bruh, None, None, Some(1500), None).unwrap();
        assert_eq!(lib.get_item(boom.item_id).unwrap().summary.duration_ms, Some(1500));
        assert!(lib.duplicate_groups().unwrap().is_empty());

        // A "video" found to hold only sound becomes one.
        lib.set_kind(pic, Kind::Audio).unwrap();
        assert_eq!(q(&lib, "type:sound"), vec![boom.item_id, pic, bruh]);
    }

    #[test]
    fn ranked_search_keeps_the_order_and_the_filters() {
        let (d, lib) = lib();
        let mut hashes = Vec::new();
        for name in ["a.png", "b.png", "c.png", "d.png"] {
            let src = d.path().join(name);
            std::fs::write(&src, [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR picture ".as_slice(), name.as_bytes()].concat()).unwrap();
            let id = lib.add_file(&src, &AddOptions::default()).unwrap().item_id;
            hashes.push((id, lib.hash_of(id).unwrap().unwrap()));
        }
        lib.set_favorite(&[hashes[0].0, hashes[2].0], true).unwrap();
        lib.trash_items(&[hashes[3].0]).unwrap();
        // Best first: d, c, a, b (and one the library doesn't have).
        let ranked: Vec<String> = vec![hashes[3].1.clone(), hashes[2].1.clone(), "missing".into(), hashes[0].1.clone(), hashes[1].1.clone()];
        let ids = |q: &str| {
            let req = SearchRequest { query: q.into(), ..Default::default() };
            let r = lib.search_ranked(&req, &ranked).unwrap();
            assert!(r.look);
            r.items.iter().map(|i| i.id).collect::<Vec<_>>()
        };
        // The trashed one is left out; the plain words don't narrow anything.
        assert_eq!(ids("some words"), [hashes[2].0, hashes[0].0, hashes[1].0]);
        assert_eq!(ids("is:favorite cat"), [hashes[2].0, hashes[0].0]);
        assert_eq!(ids("is:trash"), [hashes[3].0]);
        assert_eq!(search::plain_words("is:favorite cat -dog \"on a mat\""), "cat on a mat");
        // Pages.
        let req = SearchRequest { offset: 1, limit: Some(1), ..Default::default() };
        let page = lib.search_ranked(&req, &ranked).unwrap();
        assert_eq!((page.total, page.items[0].id), (3, hashes[0].0));
        assert_eq!(lib.pictures().unwrap().len(), 0, "no thumbnails were made here");
    }

    #[test]
    fn templates_keep_their_layout() {
        let (_d, lib) = lib();
        let a = lib.add_text("a", "one", None, &[]).unwrap();
        let b = lib.add_text("b", "two", None, &[]).unwrap();
        let q = |lib: &Library, s: &str| -> Vec<i64> {
            lib.search(&SearchRequest { query: s.into(), ..Default::default() }).unwrap().items.into_iter().map(|i| i.id).collect()
        };
        assert!(q(&lib, "is:template").is_empty());
        lib.set_template(a, true, Some("{\"texts\":[]}")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        lib.set_template(b, true, None).unwrap();
        assert_eq!(q(&lib, "is:template"), vec![b, a], "the newest template first");
        assert_eq!(q(&lib, "-is:template"), Vec::<i64>::new());
        assert_eq!(lib.stats().unwrap().templates, 2);
        let item = lib.get_item(a).unwrap();
        assert!(item.summary.template);
        assert_eq!(item.template_layout.as_deref(), Some("{\"texts\":[]}"));
        // Keeping it a template without a new layout leaves the layout and its place alone.
        lib.set_template(a, true, None).unwrap();
        assert_eq!(lib.get_item(a).unwrap().template_layout.as_deref(), Some("{\"texts\":[]}"));
        assert_eq!(q(&lib, "is:template"), vec![b, a]);
        lib.set_template(a, false, None).unwrap();
        let item = lib.get_item(a).unwrap();
        assert!(!item.summary.template && item.template_layout.is_none());
        assert_eq!(q(&lib, "is:template"), vec![b]);
    }

    #[test]
    fn pins_lead_in_the_order_they_were_made() {
        let (_d, lib) = lib();
        let a = lib.add_text("a", "one", None, &[]).unwrap();
        let b = lib.add_text("b", "two", None, &[]).unwrap();
        let c = lib.add_text("c", "three", None, &[]).unwrap();
        let pinned = |lib: &Library| -> Vec<i64> {
            lib.search(&SearchRequest { query: "is:pinned".into(), ..Default::default() }).unwrap().items.into_iter().map(|i| i.id).collect()
        };
        assert!(pinned(&lib).is_empty());

        lib.set_pinned(&[c], true).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        lib.set_pinned(&[a, b], true).unwrap();
        assert_eq!(pinned(&lib), vec![c, a, b]);
        assert!(lib.get_item(a).unwrap().summary.pinned);
        assert_eq!(lib.stats().unwrap().pinned, 3);

        // Pinning again doesn't move it; unpinning takes it off; the rest keep their places.
        std::thread::sleep(std::time::Duration::from_millis(3));
        lib.set_pinned(&[c], true).unwrap();
        assert_eq!(pinned(&lib), vec![c, a, b]);
        lib.set_pinned(&[a], false).unwrap();
        assert_eq!(pinned(&lib), vec![c, b]);
        assert!(!lib.get_item(a).unwrap().summary.pinned);
        assert_eq!(q(&lib, "-is:pinned"), vec![a]);

        // A pin is a change worth backing up; a trashed meme leaves the list.
        let before: i64 = lib.conn().query_row("SELECT n FROM change_counter", [], |r| r.get(0)).unwrap();
        lib.set_pinned(&[a], true).unwrap();
        let after: i64 = lib.conn().query_row("SELECT n FROM change_counter", [], |r| r.get(0)).unwrap();
        assert!(after > before);
        lib.trash_items(&[c]).unwrap();
        assert_eq!(pinned(&lib), vec![b, a]);
    }

    #[test]
    fn search_text_tags_folders_and_ocr() {
        let (_d, lib) = lib();
        let gaming = lib.create_folder("Gaming", None).unwrap();
        let mc = lib.create_folder("Minecraft", Some(gaming)).unwrap();
        let a = lib.add_text("Navy seal", "What the heck did you just say about me", Some(mc), &["copypasta".into()]).unwrap();
        let b = lib.add_text("", "ok", None, &["Reaction".into(), "#short".into()]).unwrap();
        let c = lib.add_text("crying", "sad hamster", Some(gaming), &[]).unwrap();
        lib.set_ocr(c, "WHEN THE CODE COMPILES", "test", None).unwrap();

        assert_eq!(q(&lib, ""), vec![a, b, c]);
        assert_eq!(q(&lib, "heck"), vec![a]);
        assert_eq!(q(&lib, "HECK say"), vec![a]);
        assert_eq!(q(&lib, "\"just say\""), vec![a]);
        assert_eq!(q(&lib, "ok"), vec![b], "short words use LIKE");
        assert_eq!(q(&lib, "tag:reaction"), vec![b]);
        assert_eq!(q(&lib, "tag:react*"), vec![b]);
        assert_eq!(q(&lib, "-tag:reaction"), vec![a, c]);
        assert_eq!(q(&lib, "folder:gaming"), vec![a, c], "includes subfolders");
        assert_eq!(q(&lib, "folder:minecraft"), vec![a]);
        assert_eq!(q(&lib, "-folder:minecraft"), vec![b, c]);
        assert_eq!(q(&lib, "folder:none"), vec![b]);
        assert_eq!(q(&lib, "code compiles"), vec![c], "OCR text is searchable");
        assert_eq!(q(&lib, "has:ocr"), vec![c]);
        assert_eq!(q(&lib, "is:untagged"), vec![c], "text in the image is not a tag");
        assert_eq!(q(&lib, "tag:compiles"), Vec::<i64>::new());
        assert_eq!(q(&lib, "type:text"), vec![a, b, c]);
        assert_eq!(q(&lib, "type:video"), Vec::<i64>::new());
        assert_eq!(q(&lib, "-hamster"), vec![a, b]);

        let r = lib.search(&SearchRequest { folder_id: Some(gaming), ..Default::default() }).unwrap();
        assert_eq!(r.total, 2);

        // Re-reading the text replaces it and leaves your tags alone.
        lib.add_tags(&[c], &["Compiles".into(), "programming".into()], "manual").unwrap();
        lib.set_ocr(c, "new text", "test", None).unwrap();
        let tags: Vec<String> = lib.get_item(c).unwrap().tags.into_iter().map(|t| t.name).collect();
        assert_eq!(tags, vec!["compiles", "programming"]);
        assert_eq!(q(&lib, "code compiles"), Vec::<i64>::new());
        assert_eq!(q(&lib, "new text"), vec![c]);
    }

    #[test]
    fn close_matches_when_nothing_matches_exactly() {
        let (_d, lib) = lib();
        let a = lib.add_text("", "placeholder", None, &[]).unwrap();
        let b = lib.add_text("", "other", None, &["cats".into()]).unwrap();
        lib.set_ocr(a, "WHEN THE C0DE COMPILES FIRST TRY", "test", None).unwrap();
        let r = lib.search(&SearchRequest { query: "code compiles".into(), ..Default::default() }).unwrap();
        assert!(r.fuzzy);
        assert_eq!(r.items.iter().map(|i| i.id).collect::<Vec<_>>(), vec![a]);
        // Filters still apply to close matches.
        assert_eq!(lib.search(&SearchRequest { query: "c0mpiles tag:cats".into(), ..Default::default() }).unwrap().total, 0);
        // An exact hit is never mixed with loose ones.
        let r = lib.search(&SearchRequest { query: "compiles".into(), ..Default::default() }).unwrap();
        assert!(!r.fuzzy && r.total == 1);
        // Short words are never matched loosely.
        assert_eq!(lib.search(&SearchRequest { query: "cot".into(), ..Default::default() }).unwrap().total, 0);
        assert_eq!(lib.summaries(&[b, 999, a]).unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), vec![b, a]);
    }

    #[test]
    fn random_order_holds_across_pages() {
        let (_d, lib) = lib();
        let ids: Vec<i64> = (0..50).map(|n| lib.add_text("", &format!("meme {n}"), None, &[]).unwrap()).collect();
        let page = |seed: i64, offset: i64| -> Vec<i64> {
            lib.search(&SearchRequest { sort: Sort::Random, seed: Some(seed), offset, limit: Some(20), ..Default::default() })
                .unwrap()
                .items
                .into_iter()
                .map(|i| i.id)
                .collect()
        };
        let mut all: Vec<i64> = [0, 20, 40].iter().flat_map(|o| page(7, *o)).collect();
        assert_eq!(page(7, 0), page(7, 0), "same seed, same order");
        assert_ne!(&all, &ids, "shuffled");
        assert_ne!(page(7, 0), page(8, 0), "another seed, another order");
        all.sort();
        assert_eq!(all, ids, "every meme exactly once over the pages");
    }

    #[test]
    fn tag_rename_merges_and_folder_delete_moves_up() {
        let (_d, lib) = lib();
        let parent = lib.create_folder("A", None).unwrap();
        let child = lib.create_folder("B", Some(parent)).unwrap();
        let x = lib.add_text("", "one", Some(child), &["cat".into()]).unwrap();
        let y = lib.add_text("", "two", None, &["kitty".into()]).unwrap();
        let kitty = lib.list_tags().unwrap().into_iter().find(|t| t.name == "kitty").unwrap();
        lib.rename_tag(kitty.id, "Cat").unwrap();
        assert_eq!(q(&lib, "tag:cat"), vec![x, y]);
        assert_eq!(lib.list_tags().unwrap().len(), 1);

        lib.delete_folder(child).unwrap();
        assert_eq!(lib.get_item(x).unwrap().folders.iter().map(|f| f.id).collect::<Vec<_>>(), vec![parent]);
        assert!(lib.move_folder(parent, Some(parent)).is_err());
        assert_eq!(lib.ensure_folder_path(&["A"]).unwrap(), Some(parent));
    }

    #[test]
    fn one_meme_in_many_folders() {
        let (_d, lib) = lib();
        let funny = lib.create_folder("Funny", None).unwrap();
        let cats = lib.create_folder("Cats", None).unwrap();
        let chan = lib.ensure_folder_path(&["Discord", "#cars"]).unwrap().unwrap();
        let discord = lib.list_folders().unwrap().into_iter().find(|f| f.name == "Discord").unwrap().id;
        let a = lib.add_text("", "car meme", Some(chan), &[]).unwrap();
        let b = lib.add_text("", "other", None, &[]).unwrap();

        // Add to two more folders: still one item, found in all three.
        lib.add_to_folders(&[a], &[funny, cats]).unwrap();
        assert_eq!(lib.stats().unwrap().items, 2);
        for f in ["Funny", "Cats", "#cars", "Discord"] {
            assert_eq!(q(&lib, &format!("folder:\"{f}\"")), vec![a], "{f}");
        }
        assert_eq!(q(&lib, "folder:none"), vec![b]);
        assert_eq!(q(&lib, "-folder:none"), vec![a]);
        assert_eq!(q(&lib, "-folder:cats"), vec![b]);
        let counts: std::collections::HashMap<i64, i64> = lib.folder_counts_for(&[a, b]).unwrap().into_iter().collect();
        assert_eq!(counts.len(), 3);

        // Moving while looking at "Discord" takes it out of Discord and its subfolders only.
        let before = lib.memberships(&[a]).unwrap();
        lib.move_items(&[a], Some(discord), Some(funny)).unwrap();
        let mut now: Vec<i64> = lib.get_item(a).unwrap().folders.iter().map(|f| f.id).collect();
        now.sort();
        assert_eq!(now, { let mut v = vec![funny, cats]; v.sort(); v });
        // Undo restores exactly what it was.
        lib.set_memberships(&[a], &before).unwrap();
        assert_eq!(lib.get_item(a).unwrap().folders.len(), 3);
        assert_eq!(lib.get_item(a).unwrap().folders.iter().find(|f| f.id == chan).unwrap().path, "Discord › #cars");

        // Moving from "All memes" puts it in exactly one folder; remove empties it.
        lib.move_items(&[a], None, Some(cats)).unwrap();
        assert_eq!(lib.get_item(a).unwrap().folders.iter().map(|f| f.id).collect::<Vec<_>>(), vec![cats]);
        lib.remove_from_folders(&[a], &[cats]).unwrap();
        assert_eq!(q(&lib, "folder:none"), vec![a, b]);

        // Deleting a folder hands its memes to the parent.
        lib.add_to_folders(&[a], &[chan]).unwrap();
        lib.delete_folder(chan).unwrap();
        assert_eq!(lib.get_item(a).unwrap().folders.iter().map(|f| f.id).collect::<Vec<_>>(), vec![discord]);
        assert_eq!(lib.list_folders().unwrap().iter().find(|f| f.id == discord).unwrap().count, 1);
    }

    #[test]
    fn edited_copies_take_over_the_details() {
        let (_dir, lib) = lib();
        let f = lib.create_folder("Clips", None).unwrap();
        let g = lib.create_folder("Best", None).unwrap();
        let a = lib.add_text("Funny", "the original", Some(f), &["cat".into(), "loud".into()]).unwrap();
        lib.add_to_folders(&[a], &[g]).unwrap();
        lib.set_favorite(&[a], true).unwrap();
        lib.update_item(a, &ItemPatch { note: Some("from x.com".into()), ..Default::default() }).unwrap();
        lib.mark_used(&[a]).unwrap();
        lib.mark_used(&[a]).unwrap();
        lib.conn().execute("UPDATE items SET added_at = 5, created_at = 4 WHERE id = ?1", [a]).unwrap();

        // Saved as a copy: same folders, tags, title, note, favourite; the original stays.
        let copy = lib.add_text("", "a copy", None, &[]).unwrap();
        lib.adopt_details(a, copy, false).unwrap();
        let c = lib.get_item(copy).unwrap();
        assert_eq!((c.folders.len(), c.tags.len(), c.summary.favorite), (2, 2, true));
        assert_eq!((c.summary.title.as_str(), c.note.as_str()), ("Funny", "from x.com"));
        assert!(!lib.is_trashed(a).unwrap());
        assert!(q(&lib, "is:recent").contains(&a) && !q(&lib, "is:recent").contains(&copy));
        lib.set_pinned(&[a], true).unwrap();
        assert_eq!(q(&lib, "is:pinned"), vec![a], "a copy beside the original is not pinned with it");

        // Saved over it: the edit takes its place and the original goes to the trash.
        let edit = lib.add_text("", "the edit", None, &[]).unwrap();
        lib.adopt_details(a, edit, true).unwrap();
        assert_eq!(q(&lib, "is:pinned"), vec![edit], "the pin moves to what replaced it");
        assert!(lib.is_trashed(a).unwrap());
        let (added, used): (i64, i64) =
            lib.conn().query_row("SELECT added_at, use_count FROM items WHERE id = ?1", [edit], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((added, used), (5, 2));
        assert_eq!(q(&lib, "is:recent"), vec![edit]);
        let mut tagged = q(&lib, "loud");
        tagged.sort();
        assert_eq!(tagged, vec![copy, edit], "the tag search finds both, not the trashed original");
        assert!(lib.adopt_details(edit, edit, true).is_err());
    }

    #[test]
    fn trash_hides_memes_and_restores_them_whole() {
        let (dir, lib) = lib();
        let f = lib.create_folder("Cats", None).unwrap();
        let a = lib.add_text("", "first cat", Some(f), &["cat".into()]).unwrap();
        let b = lib.add_text("", "second cat", Some(f), &["cat".into()]).unwrap();
        lib.set_favorite(&[a], true).unwrap();
        lib.mark_used(&[a]).unwrap();

        assert_eq!(lib.trash_items(&[a]).unwrap(), 1);
        assert_eq!(lib.trash_items(&[a]).unwrap(), 0, "already in the trash");
        assert_eq!(q(&lib, ""), vec![b]);
        assert_eq!(q(&lib, "cat"), vec![b], "text search skips the trash");
        assert_eq!(q(&lib, "is:fav"), Vec::<i64>::new());
        assert_eq!(q(&lib, "is:trash"), vec![a]);
        assert_eq!(q(&lib, "is:trash first"), vec![a], "search inside the trash");
        assert!(lib.recently_used(10).unwrap().is_empty());
        let st = lib.stats().unwrap();
        assert_eq!((st.items, st.trashed, st.favorites), (1, 1, 0));
        assert_eq!(lib.list_folders().unwrap()[0].count, 1);
        assert_eq!(lib.list_tags().unwrap()[0].count, 1);

        assert_eq!(lib.restore_items(&[a]).unwrap(), 1);
        let item = lib.get_item(a).unwrap();
        assert!(item.summary.favorite);
        assert_eq!(item.folders.len(), 1);
        assert_eq!(item.tags.len(), 1);
        assert_eq!(q(&lib, ""), vec![a, b]);

        // Old trash goes for good; fresh trash stays.
        lib.trash_items(&[a, b]).unwrap();
        lib.conn().execute("UPDATE items SET deleted_at = 1 WHERE id = ?1", [a]).unwrap();
        assert_eq!(lib.purge_trash(30).unwrap(), 1);
        assert!(lib.get_item(a).is_err());
        assert_eq!(lib.trashed_ids(None).unwrap(), vec![b]);

        // Adding the same file again takes it out of the trash.
        let gif = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
        let p = dir.path().join("x.gif");
        std::fs::write(&p, gif).unwrap();
        let g = lib.add_file(&p, &AddOptions::default()).unwrap().item_id;
        lib.trash_items(&[g]).unwrap();
        std::fs::write(&p, gif).unwrap();
        assert_eq!(lib.add_file(&p, &AddOptions::default()).unwrap().item_id, g);
        assert_eq!(q(&lib, "is:trash"), vec![b]);
    }

    #[test]
    fn use_counts_rank_the_picker() {
        let (_d, lib) = lib();
        let a = lib.add_text("", "a", None, &[]).unwrap();
        let b = lib.add_text("", "b", None, &[]).unwrap();
        lib.mark_used(&[a]).unwrap();
        lib.mark_used(&[a]).unwrap();
        lib.mark_used(&[a]).unwrap();
        lib.mark_used(&[b]).unwrap();
        let ids = |sort: Sort| -> Vec<i64> {
            lib.search(&SearchRequest { query: "is:recent".into(), sort, ..Default::default() })
                .unwrap()
                .items
                .into_iter()
                .map(|i| i.id)
                .collect()
        };
        assert_eq!(ids(Sort::MostUsed), vec![a, b]);
        assert_eq!(ids(Sort::Frecent), vec![a, b], "used 3 times beats used once just now");
        // A meme used often long ago falls behind one used once today.
        lib.conn().execute("UPDATE items SET last_used_at = last_used_at - 60 * 86400000 WHERE id = ?1", [a]).unwrap();
        assert_eq!(ids(Sort::Frecent), vec![b, a]);
    }

    #[test]
    fn duplicate_files_register_once() {
        let (dir, lib) = lib();
        let gif = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
        let p1 = dir.path().join("one.gif");
        let p2 = dir.path().join("copy of one.gif");
        std::fs::write(&p1, gif).unwrap();
        std::fs::write(&p2, gif).unwrap();
        let first = lib.add_file(&p1, &AddOptions::default()).unwrap();
        let second = lib.add_file(&p2, &AddOptions { tags: vec!["dup".into()], ..Default::default() }).unwrap();
        assert!(first.created && !second.created);
        assert_eq!(first.item_id, second.item_id);
        assert_eq!(first.kind, Kind::Gif);
        let item = lib.get_item(first.item_id).unwrap();
        assert_eq!(item.summary.width, Some(1));
        assert_eq!(item.tags.len(), 1);
        assert_eq!(q(&lib, "one.gif"), vec![first.item_id], "filename is searchable");

        lib.delete_items(&[first.item_id]).unwrap();
        assert!(!lib.storage.media_path(item.hash.as_deref().unwrap(), "gif").exists());
        assert_eq!(lib.stats().unwrap().items, 0);
    }
}
