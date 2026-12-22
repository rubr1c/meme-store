use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::Path;

/// One schema step: SQL, plus an optional Rust step run in the same transaction.
struct Migration {
    sql: &'static str,
    after: Option<fn(&Connection) -> Result<()>>,
}

/// Ordered list of migrations. Index + 1 is the schema version stored in `PRAGMA user_version`.
/// Never edit or reorder a migration that has shipped: add a new one at the end.
const MIGRATIONS: &[Migration] = &[
    Migration { sql: include_str!("../migrations/001_init.sql"), after: None },
    Migration { sql: include_str!("../migrations/002_manual_tags_backup.sql"), after: Some(reindex_all) },
    Migration { sql: include_str!("../migrations/003_multi_folder.sql"), after: None },
    Migration { sql: include_str!("../migrations/004_recent_and_duplicates.sql"), after: Some(recent_from_picker) },
    Migration { sql: include_str!("../migrations/005_trash_and_use_count.sql"), after: None },
    Migration { sql: include_str!("../migrations/006_gifs.sql"), after: None },
    Migration { sql: include_str!("../migrations/007_threads_and_shrunk.sql"), after: None },
    Migration { sql: include_str!("../migrations/008_pins_and_sounds.sql"), after: Some(allow_audio) },
    Migration { sql: include_str!("../migrations/009_templates.sql"), after: None },
];

/// Let `items.kind` be 'audio'. The kinds are a CHECK on the table, and SQLite has no
/// statement that changes one. Rebuilding the table instead is not an option here: the
/// migration runs inside a transaction, where foreign keys can't be switched off, so dropping
/// the old `items` would delete every tag, folder and Discord link of every meme. So the
/// stored table definition is edited in place, which is the way SQLite's own documentation
/// gives for changes that don't touch the stored rows (https://sqlite.org/lang_altertable.html,
/// "making other kinds of table schema changes", second procedure).
fn allow_audio(conn: &Connection) -> Result<()> {
    const OLD: &str = "CHECK (kind IN ('image','gif','video','text'))";
    const NEW: &str = "CHECK (kind IN ('image','gif','video','text','audio'))";
    let sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'items'", [], |r| r.get(0))?;
    if sql.contains(NEW) {
        return Ok(());
    }
    anyhow::ensure!(sql.matches(OLD).count() == 1, "the items table is not laid out as expected");
    let version: i64 = conn.query_row("PRAGMA schema_version", [], |r| r.get(0))?;
    conn.pragma_update(None, "writable_schema", true)?;
    let changed = conn.execute("UPDATE sqlite_master SET sql = ?1 WHERE type = 'table' AND name = 'items'", [sql.replace(OLD, NEW)]);
    // Bumping the schema version makes every connection (this one too) read the new definition.
    let bumped = changed.and_then(|n| conn.pragma_update(None, "schema_version", version + 1).map(|_| n));
    conn.pragma_update(None, "writable_schema", false)?;
    anyhow::ensure!(bumped? == 1, "the items table was not found");
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    anyhow::ensure!(check == "ok", "the library failed its check after the change: {check}");
    Ok(())
}

/// The quick picker (0.1.10) kept its recent picks in a setting: move them into
/// `items.last_used_at`, newest first.
fn recent_from_picker(conn: &Connection) -> Result<()> {
    use rusqlite::OptionalExtension;
    let saved: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = 'picker_recent'", [], |r| r.get(0)).optional()?;
    let ids: Vec<i64> = saved.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let now = crate::now_ms();
    for (i, id) in ids.iter().enumerate() {
        conn.execute("UPDATE items SET last_used_at = ?2 WHERE id = ?1", rusqlite::params![id, now - i as i64 * 1000])?;
    }
    conn.execute("DELETE FROM settings WHERE key = 'picker_recent'", [])?;
    Ok(())
}

/// Schema version of a fully migrated library.
pub const SCHEMA_VERSION: usize = MIGRATIONS.len();

fn reindex_all(conn: &Connection) -> Result<()> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM items")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for id in ids {
        crate::fts::reindex_item(conn, id)?;
    }
    Ok(())
}

/// Open (and upgrade) a library database. Before upgrading an existing library, a copy is
/// saved to `backups/before-schema-N-<time>.db` next to it.
pub fn open(path: &Path) -> Result<Connection> {
    open_inner(path, true)
}

/// Open and upgrade without the safety copy (for temporary files such as a backup being restored).
pub fn open_no_backup(path: &Path) -> Result<Connection> {
    open_inner(path, false)
}

fn open_inner(path: &Path, backup: bool) -> Result<Connection> {
    let mut conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
    configure(&conn)?;
    let current = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
    if backup && current > 0 && current < MIGRATIONS.len() {
        let dir = path.parent().unwrap_or(Path::new(".")).join("backups");
        std::fs::create_dir_all(&dir)?;
        let dest = dir.join(format!("before-schema-{}-{}.db", MIGRATIONS.len(), crate::now_ms()));
        conn.execute("VACUUM INTO ?1", [dest.to_string_lossy()]).context("saving a copy before upgrading the library")?;
        tracing::info!(from = current, to = MIGRATIONS.len(), copy = %dest.display(), "upgrading library");
    }
    migrate(&mut conn)?;
    Ok(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    let mut conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA temp_store = MEMORY;",
    )?;
    add_functions(conn)?;
    Ok(())
}

/// A read-only connection to an already opened (and migrated) library. WAL lets it read while
/// the main connection writes, so searches never wait behind background work or backups.
pub fn open_reader(path: &Path) -> Result<Connection> {
    use rusqlite::OpenFlags;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
    )
    .with_context(|| format!("opening {} for reading", path.display()))?;
    conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA temp_store = MEMORY; PRAGMA query_only = ON;")?;
    add_functions(&conn)?;
    Ok(conn)
}

/// SQL functions the queries use.
/// `seeded_rank(id, seed)`: a stable shuffle, so "Random" keeps one order while you scroll.
fn add_functions(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    conn.create_scalar_function(
        "seeded_rank",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let id: i64 = ctx.get(0)?;
            let seed: i64 = ctx.get(1)?;
            Ok(seeded_rank(id, seed))
        },
    )?;
    Ok(())
}

/// splitmix64 of (id, seed): a well-mixed, repeatable sort key.
pub fn seeded_rank(id: i64, seed: i64) -> i64 {
    let mut z = (id as u64).wrapping_add((seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) as i64
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let current: usize = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
    if current > MIGRATIONS.len() {
        anyhow::bail!("this library was made by a newer version of Meme Store (schema {current}); update the app");
    }
    for (i, m) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(m.sql).with_context(|| format!("migration {}", i + 1))?;
        if let Some(after) = m.after {
            after(&tx).with_context(|| format!("migration {} (data step)", i + 1))?;
        }
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library at schema 1 with the kinds of data a real one had, migrated to the latest.
    #[test]
    fn migrates_v1_library() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        conn.execute_batch(MIGRATIONS[0].sql).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute_batch(
            "INSERT INTO folders(id, parent_id, name, created_at) VALUES (1, NULL, 'Discord', 0);
             INSERT INTO items(id, kind, hash, ext, size, folder_id, created_at, added_at) VALUES (1, 'image', 'h1', 'png', 10, 1, 0, 5);
             INSERT INTO tags(id, name) VALUES (1, 'cat'), (2, 'compiles');
             INSERT INTO item_tags(item_id, tag_id, source) VALUES (1, 1, 'manual'), (1, 2, 'ocr');
             INSERT INTO ocr(item_id, text, engine, done_at) VALUES (1, 'WHEN THE CODE COMPILES', 'x', 0);
             INSERT INTO discord_refs(id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, origin, posted_at)
               VALUES (1, 'g', 'c', 'm1', 'a1', 'big.mp4', 90000000, 'u', 'imported', 0),
                      (2, 'g', 'c', 'm2', 'a2', 'pic.jpg', 2000000, 'u', 'imported', 0);
             INSERT INTO jobs(kind, payload, status, attempts, next_run_at, last_error, created_at, updated_at) VALUES
               ('download', '{\"ref_id\":1}', 'queued', 2, 99999999999999, 'x', 0, 0),
               ('download', '{\"ref_id\":2}', 'failed', 8, 99999999999999, 'incomplete download (5 of 2 bytes)', 0, 0);",
        )
        .unwrap();
        crate::fts::reindex_item(&conn, 1).unwrap();

        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);

        let tags: Vec<String> =
            conn.prepare("SELECT name FROM tags").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(tags, vec!["cat"], "OCR tags removed, manual kept");
        let fts_tags: String = conn.query_row("SELECT tags FROM items_fts WHERE rowid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(fts_tags, "cat");
        let hits: i64 =
            conn.query_row("SELECT COUNT(*) FROM items_fts WHERE items_fts MATCH 'compiles'", [], |r| r.get(0)).unwrap();
        assert_eq!(hits, 1, "still found through the image text");

        let jobs: Vec<(String, String, i64)> = conn
            .prepare("SELECT kind, status, attempts FROM jobs ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(jobs, vec![("download_big".into(), "queued".into(), 2), ("download".into(), "queued".into(), 0)]);

        let before: i64 = conn.query_row("SELECT n FROM change_counter", [], |r| r.get(0)).unwrap();
        conn.execute("UPDATE items SET title = 'x' WHERE id = 1", []).unwrap();
        conn.execute("UPDATE jobs SET attempts = 3", []).unwrap();
        let after: i64 = conn.query_row("SELECT n FROM change_counter", [], |r| r.get(0)).unwrap();
        assert_eq!(after, before + 1, "item edits count, job churn doesn't");

        // 003: the folder moved into the many-to-many table.
        let member: (i64, i64, i64) = conn
            .query_row("SELECT item_id, folder_id, added_at FROM item_folders", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!(member, (1, 1, 5));
        let old: Option<i64> = conn.query_row("SELECT folder_id FROM items WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(old, None);

        // Running again is a no-op.
        migrate(&mut conn).unwrap();
    }

    /// 004: the picker's recent picks become `last_used_at`, newest first.
    #[test]
    fn migrates_picker_recent_into_items() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        for m in &MIGRATIONS[..3] {
            conn.execute_batch(m.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.execute_batch(
            "INSERT INTO items(id, kind, hash, ext, size, created_at, added_at) VALUES
               (1, 'image', 'h1', 'png', 10, 0, 5), (2, 'gif', 'h2', 'gif', 10, 0, 6), (3, 'video', 'h3', 'mp4', 10, 0, 7);
             INSERT INTO settings(key, value) VALUES ('picker_recent', '[3,1,99]'), ('picker_hotkey', 'Ctrl+Shift+Space');",
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);
        let order: Vec<i64> = conn
            .prepare("SELECT id FROM items WHERE last_used_at IS NOT NULL ORDER BY last_used_at DESC")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(order, vec![3, 1]);
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM settings WHERE key = 'picker_recent'", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        let hotkey: String = conn.query_row("SELECT value FROM settings WHERE key = 'picker_hotkey'", [], |r| r.get(0)).unwrap();
        assert_eq!(hotkey, "Ctrl+Shift+Space", "other settings stay");
        conn.execute("INSERT INTO not_duplicates(a, b) VALUES (1, 2)", []).unwrap();
        conn.execute("DELETE FROM items WHERE id = 2", []).unwrap();
        let pairs: i64 = conn.query_row("SELECT COUNT(*) FROM not_duplicates", [], |r| r.get(0)).unwrap();
        assert_eq!(pairs, 0, "pairs go with their memes");
    }

    /// 005: a v4 library gets the trash column (nothing in it) and use counts from its history.
    #[test]
    fn migrates_v4_library_to_trash_and_use_counts() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        for m in &MIGRATIONS[..4] {
            conn.execute_batch(m.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 4).unwrap();
        conn.execute_batch(
            "INSERT INTO items(id, kind, hash, ext, size, created_at, added_at, favorite, last_used_at) VALUES
               (1, 'image', 'h1', 'png', 10, 0, 5, 1, 1000), (2, 'gif', 'h2', 'gif', 10, 0, 6, 0, NULL),
               (3, 'video', 'h3', 'mp4', 10, 0, 7, 0, 2000);
             INSERT INTO folders(id, parent_id, name, created_at) VALUES (1, NULL, 'reactions', 0);
             INSERT INTO item_folders(item_id, folder_id, added_at) VALUES (1, 1, 0), (2, 1, 0);
             INSERT INTO tags(id, name) VALUES (1, 'cat');
             INSERT INTO item_tags(item_id, tag_id, source) VALUES (2, 1, 'manual');",
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);
        let rows: Vec<(i64, Option<i64>, i64, i64)> = conn
            .prepare("SELECT id, deleted_at, use_count, favorite FROM items ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(rows, vec![(1, None, 1, 1), (2, None, 0, 0), (3, None, 1, 0)], "nothing trashed, used ones count once");
        let kept: (i64, i64) = conn
            .query_row("SELECT (SELECT COUNT(*) FROM item_folders), (SELECT COUNT(*) FROM item_tags)", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(kept, (2, 1), "folders and tags untouched");
    }

    /// 006: the GIF table is added; nothing already in the library changes.
    #[test]
    fn migrates_v5_library_to_gifs() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        for m in &MIGRATIONS[..5] {
            conn.execute_batch(m.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 5).unwrap();
        conn.execute_batch(
            "INSERT INTO items(id, kind, hash, ext, size, created_at, added_at, favorite, last_used_at, use_count, deleted_at) VALUES
               (1, 'image', 'h1', 'png', 10, 0, 5, 1, 1000, 4, NULL), (2, 'gif', 'h2', 'gif', 10, 0, 6, 0, NULL, 0, NULL),
               (3, 'video', 'h3', 'mp4', 10, 0, 7, 0, 2000, 1, 3000);
             INSERT INTO folders(id, parent_id, name, created_at) VALUES (1, NULL, 'reactions', 0);
             INSERT INTO item_folders(item_id, folder_id, added_at) VALUES (1, 1, 0), (2, 1, 0);
             INSERT INTO tags(id, name) VALUES (1, 'cat');
             INSERT INTO item_tags(item_id, tag_id, source) VALUES (2, 1, 'manual');
             INSERT INTO settings(key, value) VALUES ('picker_hotkey', 'Ctrl+Alt+M');",
        )
        .unwrap();
        // Every row of every table, as text.
        let everything = |conn: &Connection| -> Vec<String> {
            let mut out = Vec::new();
            for table in ["items", "folders", "item_folders", "tags", "item_tags", "settings", "change_counter", "jobs", "discord_refs"] {
                // Memes by the columns they had then (later versions add more).
                let cols = if table == "items" {
                    "id, kind, hash, ext, size, width, height, duration_ms, title, note, text_body, source_name, folder_id, phash, favorite, has_thumb, created_at, added_at, last_used_at, deleted_at, use_count"
                } else {
                    "*"
                };
                let mut st = conn.prepare(&format!("SELECT {cols} FROM {table}")).unwrap();
                let n = st.column_count();
                let rows = st
                    .query_map([], |r| (0..n).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect::<Result<Vec<_>, _>>())
                    .unwrap()
                    .map(|r| format!("{table}: {:?}", r.unwrap()));
                out.extend(rows);
            }
            out
        };
        let before = everything(&conn);

        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);
        assert_eq!(everything(&conn), before, "memes, folders, tags and settings untouched");
        let gifs: i64 = conn.query_row("SELECT COUNT(*) FROM gifs", [], |r| r.get(0)).unwrap();
        assert_eq!(gifs, 0);
    }

    /// A library at schema 6 with imported channels and Discord copies, migrated to the latest:
    /// channels keep their progress and get the thread columns, copies count as full-size.
    #[test]
    fn migrates_v6_library_to_threads_and_shrunk() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        for m in &MIGRATIONS[..6] {
            conn.execute_batch(m.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 6).unwrap();
        conn.execute_batch(
            "INSERT INTO items(id, kind, hash, ext, size, created_at, added_at) VALUES (1, 'image', 'h1', 'png', 10, 0, 5), (2, 'video', 'h2', 'mp4', 90000000, 0, 6);
             INSERT INTO import_cursors(channel_id, guild_id, name, oldest_seen_id, newest_seen_id, backfill_done, watch) VALUES
               ('c1', 'g', 'memes', '100', '900', 1, 1), ('c2', 'g', 'general', '50', '60', 0, 0);
             INSERT INTO discord_refs(id, item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at) VALUES
               (1, 1, 'g', 'c1', 'm1', 'a1', 'pic.png', 10, 'https://cdn/a1', 123, 'imported', 7),
               (2, NULL, 'g', 'c1', 'm2', 'a2', 'big.mp4', 90000000, 'https://cdn/a2', NULL, 'imported', 8);
             INSERT INTO jobs(kind, item_id, payload, status, attempts, next_run_at, last_error, created_at, updated_at) VALUES
               ('upload', 2, 'null', 'failed', 1, 0, 'too big for Discord', 0, 0);",
        )
        .unwrap();
        let old = |conn: &Connection, sql: &str| -> Vec<String> {
            let mut st = conn.prepare(sql).unwrap();
            let n = st.column_count();
            st.query_map([], |r| (0..n).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect::<Result<Vec<_>, _>>()).unwrap().map(|r| format!("{:?}", r.unwrap())).collect()
        };
        let cursors = "SELECT channel_id, guild_id, name, oldest_seen_id, newest_seen_id, backfill_done, watch FROM import_cursors ORDER BY channel_id";
        let refs = "SELECT id, item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at FROM discord_refs ORDER BY id";
        let (cursors_before, refs_before, jobs_before) = (old(&conn, cursors), old(&conn, refs), old(&conn, "SELECT * FROM jobs"));

        migrate(&mut conn).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);
        assert_eq!(old(&conn, cursors), cursors_before, "import progress kept");
        assert_eq!(old(&conn, refs), refs_before, "Discord copies kept");
        assert_eq!(old(&conn, "SELECT * FROM jobs"), jobs_before);

        // Channels imported before: not threads, plain text channels, threads still to list.
        let added: Vec<(Option<String>, i64, i64)> = conn
            .prepare("SELECT parent_id, kind, threads_done FROM import_cursors ORDER BY channel_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(added, vec![(None, 0, 0), (None, 0, 0)]);
        let shrunk: i64 = conn.query_row("SELECT SUM(shrunk) FROM discord_refs", [], |r| r.get(0)).unwrap();
        assert_eq!(shrunk, 0, "copies made before are the full files");

        // A thread row under a channel works.
        conn.execute("INSERT INTO import_cursors(channel_id, guild_id, name, parent_id, kind) VALUES ('t1', 'g', 'a thread', 'c1', 11)", []).unwrap();
        let under: i64 = conn.query_row("SELECT COUNT(*) FROM import_cursors WHERE parent_id = 'c1'", [], |r| r.get(0)).unwrap();
        assert_eq!(under, 1);
    }

    /// A library at schema 7 (a file on disk, as the real one is) with memes, tags, folders,
    /// picture text and Discord links, migrated to the latest: nothing is lost, memes can be
    /// pinned, and 'audio' is a kind.
    #[test]
    fn migrates_v7_library_to_pins_and_sounds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let conn = Connection::open(&path).unwrap();
            configure(&conn).unwrap();
            for m in &MIGRATIONS[..7] {
                conn.execute_batch(m.sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 7).unwrap();
            conn.execute_batch(
                "INSERT INTO folders(id, parent_id, name, created_at) VALUES (1, NULL, 'reactions', 0), (2, 1, 'cats', 0);
                 INSERT INTO items(id, kind, hash, ext, size, width, height, duration_ms, title, note, text_body, source_name, phash, favorite, has_thumb, created_at, added_at, last_used_at, deleted_at, use_count) VALUES
                   (1, 'image', 'h1', 'png', 10, 640, 480, NULL, 'compiles', 'from x', '', 'a.png', 77, 1, 1, 0, 5, 1000, NULL, 4),
                   (2, 'gif', 'h2', 'gif', 20, 320, 240, NULL, '', '', '', 'b.gif', 78, 0, 1, 0, 6, NULL, NULL, 0),
                   (3, 'video', 'h3', 'mp4', 30, 1280, 720, 9000, 'clip', '', '', 'c.mp4', 79, 0, 1, 0, 7, 2000, 3000, 1),
                   (4, 'text', NULL, '', 0, NULL, NULL, NULL, 'pasta', '', 'navy seal', '', NULL, 0, 0, 0, 8, NULL, NULL, 0);
                 INSERT INTO item_folders(item_id, folder_id, added_at) VALUES (1, 1, 0), (1, 2, 0), (2, 2, 0);
                 INSERT INTO tags(id, name) VALUES (1, 'cat'), (2, 'code');
                 INSERT INTO item_tags(item_id, tag_id, source) VALUES (1, 2, 'manual'), (2, 1, 'manual');
                 INSERT INTO ocr(item_id, text, engine, done_at) VALUES (1, 'WHEN THE CODE COMPILES', 'x', 0);
                 INSERT INTO discord_refs(id, item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, origin, posted_at, shrunk) VALUES
                   (1, 1, 'g', 'c', 'm1', 'a1', 'a.png', 10, 'https://cdn/a1', 'imported', 7, 0),
                   (2, 3, 'g', 'v', 'm2', 'a2', 'c.mp4', 9, 'https://cdn/a2', 'uploaded', 8, 1);
                 INSERT INTO not_duplicates(a, b) VALUES (1, 2);
                 INSERT INTO settings(key, value) VALUES ('picker_hotkey', 'Ctrl+Alt+M');",
            )
            .unwrap();
            for id in 1..=4 {
                crate::fts::reindex_item(&conn, id).unwrap();
            }
        }
        // Every row of every table, as text (items by its old columns: it gains one).
        let everything = |conn: &Connection| -> Vec<String> {
            let mut out = Vec::new();
            let items = "SELECT id, kind, hash, ext, size, width, height, duration_ms, title, note, text_body, source_name, folder_id, phash, favorite, has_thumb, created_at, added_at, last_used_at, deleted_at, use_count FROM items ORDER BY id";
            let tables = ["folders", "item_folders", "tags", "item_tags", "ocr", "discord_refs", "not_duplicates", "settings", "jobs", "import_cursors", "gifs"];
            for sql in std::iter::once(items.to_string()).chain(tables.iter().map(|t| format!("SELECT * FROM {t}"))) {
                let mut st = conn.prepare(&sql).unwrap();
                let n = st.column_count();
                let rows = st
                    .query_map([], |r| (0..n).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect::<Result<Vec<_>, _>>())
                    .unwrap()
                    .map(|r| format!("{sql}: {:?}", r.unwrap()));
                out.extend(rows);
            }
            out
        };
        let before = everything(&Connection::open(&path).unwrap());
        assert!(before.len() > 15);

        // The way the app opens it: a copy is saved first, then it is upgraded.
        let conn = open(&path).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);
        assert_eq!(std::fs::read_dir(dir.path().join("backups")).unwrap().count(), 1, "a copy from before the upgrade");
        assert_eq!(everything(&conn), before, "memes, folders, tags, picture text and Discord links untouched");
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(check, "ok");
        let broken: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(broken, 0);
        let pinned: i64 = conn.query_row("SELECT COUNT(*) FROM items WHERE pinned_at IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(pinned, 0, "nothing is pinned to begin with");

        // On the connection that did the upgrade: a sound can be added, nonsense still can't.
        let add = |conn: &Connection, id: i64, kind: &str| {
            conn.execute("INSERT INTO items(id, kind, hash, ext, size, created_at, added_at) VALUES (?1, ?2, ?3, 'mp3', 5, 0, 9)", rusqlite::params![id, kind, format!("s{id}")])
        };
        add(&conn, 10, "audio").unwrap();
        assert!(add(&conn, 11, "hologram").is_err(), "the kinds are still checked");
        conn.execute("UPDATE items SET pinned_at = 123 WHERE id = 1", []).unwrap();

        // Search, the change counter and deleting with its cascade still work on the table.
        crate::fts::reindex_item(&conn, 10).unwrap();
        let hits: i64 = conn.query_row("SELECT COUNT(*) FROM items_fts WHERE items_fts MATCH 'compiles'", [], |r| r.get(0)).unwrap();
        assert_eq!(hits, 1);
        let n0: i64 = conn.query_row("SELECT n FROM change_counter", [], |r| r.get(0)).unwrap();
        conn.execute("UPDATE items SET title = 'vine boom' WHERE id = 10", []).unwrap();
        let n1: i64 = conn.query_row("SELECT n FROM change_counter", [], |r| r.get(0)).unwrap();
        assert!(n1 > n0);
        conn.execute("DELETE FROM items WHERE id = 2", []).unwrap();
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM item_tags WHERE item_id = 2", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        drop(conn);

        // A fresh connection (and a reader, as the UI uses) sees the same, and opening again
        // changes nothing.
        let again = open(&path).unwrap();
        add(&again, 12, "audio").unwrap();
        assert!(add(&again, 13, "hologram").is_err());
        let sql: String = again.query_row("SELECT sql FROM sqlite_master WHERE name = 'items'", [], |r| r.get(0)).unwrap();
        assert_eq!(sql.matches("'audio'").count(), 1);
        let reader = open_reader(&path).unwrap();
        let kinds: String = reader.query_row("SELECT group_concat(kind, ',') FROM (SELECT kind FROM items ORDER BY id)", [], |r| r.get(0)).unwrap();
        assert_eq!(kinds, "image,video,text,audio,audio");
        assert_eq!(std::fs::read_dir(dir.path().join("backups")).unwrap().count(), 1, "no second upgrade");
    }

    /// A library at schema 8 with memes, a pin, a sound, tags, folders and Discord links,
    /// migrated to the latest: nothing is lost and memes can be made templates.
    #[test]
    fn migrates_v8_library_to_templates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let conn = Connection::open(&path).unwrap();
            configure(&conn).unwrap();
            for m in &MIGRATIONS[..8] {
                conn.execute_batch(m.sql).unwrap();
            }
            allow_audio(&conn).unwrap();
            conn.pragma_update(None, "user_version", 8).unwrap();
            conn.execute_batch(
                "INSERT INTO folders(id, parent_id, name, created_at) VALUES (1, NULL, 'reactions', 0);
                 INSERT INTO items(id, kind, hash, ext, size, width, height, duration_ms, title, note, text_body, source_name, phash, favorite, has_thumb, created_at, added_at, last_used_at, deleted_at, use_count, pinned_at) VALUES
                   (1, 'image', 'h1', 'png', 10, 640, 480, NULL, 'drake', 'blank', '', 'drake.png', 77, 1, 1, 0, 5, 1000, NULL, 4, 99),
                   (2, 'video', 'h2', 'mp4', 30, 1280, 720, 9000, 'clip', '', '', 'c.mp4', 79, 0, 1, 0, 7, 2000, 3000, 1, NULL),
                   (3, 'audio', 'h3', 'mp3', 5, NULL, NULL, 1600, 'boom', '', '', 'boom.mp3', NULL, 0, 1, 0, 8, NULL, NULL, 0, NULL),
                   (4, 'text', NULL, '', 0, NULL, NULL, NULL, 'pasta', '', 'navy seal', '', NULL, 0, 0, 0, 9, NULL, NULL, 0, NULL);
                 INSERT INTO item_folders(item_id, folder_id, added_at) VALUES (1, 1, 0), (3, 1, 0);
                 INSERT INTO tags(id, name) VALUES (1, 'format');
                 INSERT INTO item_tags(item_id, tag_id, source) VALUES (1, 1, 'manual');
                 INSERT INTO ocr(item_id, text, engine, done_at) VALUES (1, 'NO YES', 'x', 0);
                 INSERT INTO discord_refs(id, item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, origin, posted_at, shrunk) VALUES
                   (1, 1, 'g', 'c', 'm1', 'a1', 'drake.png', 10, 'https://cdn/a1', 'imported', 7, 0);
                 INSERT INTO settings(key, value) VALUES ('picker_hotkey', 'Ctrl+Alt+M');",
            )
            .unwrap();
            for id in 1..=4 {
                crate::fts::reindex_item(&conn, id).unwrap();
            }
        }
        let everything = |conn: &Connection| -> Vec<String> {
            let mut out = Vec::new();
            let items = "SELECT id, kind, hash, ext, size, width, height, duration_ms, title, note, text_body, source_name, folder_id, phash, favorite, has_thumb, created_at, added_at, last_used_at, deleted_at, use_count, pinned_at FROM items ORDER BY id";
            let tables = ["folders", "item_folders", "tags", "item_tags", "ocr", "discord_refs", "not_duplicates", "settings", "jobs", "import_cursors", "gifs"];
            for sql in std::iter::once(items.to_string()).chain(tables.iter().map(|t| format!("SELECT * FROM {t}"))) {
                let mut st = conn.prepare(&sql).unwrap();
                let n = st.column_count();
                let rows = st
                    .query_map([], |r| (0..n).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect::<Result<Vec<_>, _>>())
                    .unwrap()
                    .map(|r| format!("{sql}: {:?}", r.unwrap()));
                out.extend(rows);
            }
            out
        };
        let before = everything(&Connection::open(&path).unwrap());
        assert!(before.len() > 10);

        let conn = open(&path).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, SCHEMA_VERSION);
        assert_eq!(std::fs::read_dir(dir.path().join("backups")).unwrap().count(), 1, "a copy from before the upgrade");
        assert_eq!(everything(&conn), before, "memes, pins, folders, tags, picture text and Discord links untouched");
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(check, "ok");
        let broken: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(broken, 0);
        let templates: i64 = conn.query_row("SELECT COUNT(*) FROM items WHERE template_at IS NOT NULL OR template_layout IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(templates, 0, "nothing is a template to begin with");
        conn.execute("UPDATE items SET template_at = 5, template_layout = '{}' WHERE id = 1", []).unwrap();
        // Sounds are still a kind, and nonsense still is not.
        conn.execute("INSERT INTO items(id, kind, hash, ext, size, created_at, added_at) VALUES (10, 'audio', 's10', 'mp3', 5, 0, 9)", []).unwrap();
        assert!(conn.execute("INSERT INTO items(id, kind, hash, ext, size, created_at, added_at) VALUES (11, 'hologram', 's11', 'x', 5, 0, 9)", []).is_err());
        drop(conn);
        let again = open(&path).unwrap();
        let t: i64 = again.query_row("SELECT template_at FROM items WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(t, 5);
        assert_eq!(std::fs::read_dir(dir.path().join("backups")).unwrap().count(), 1, "no second upgrade");
    }

    /// Upgrade a copy of a real library (never the real one) and check nothing was lost:
    /// `MEME_STORE_DB_COPY=<copy of library.db> cargo test -p meme-core real_library -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn upgrades_a_copy_of_a_real_library() {
        let Ok(path) = std::env::var("MEME_STORE_DB_COPY") else { return eprintln!("MEME_STORE_DB_COPY is not set: skipped") };
        let path = std::path::PathBuf::from(path);
        let tables = ["items", "item_folders", "folders", "item_tags", "tags", "ocr", "discord_refs", "import_cursors", "settings", "gifs", "not_duplicates"];
        let counts = |conn: &Connection| -> Vec<(String, i64)> {
            let mut out: Vec<(String, i64)> = tables.iter().map(|t| (t.to_string(), conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap())).collect();
            // Every meme's own columns, as one number per column.
            for col in ["length(kind)", "length(hash)", "size", "added_at", "created_at", "favorite", "use_count", "COALESCE(last_used_at, 0)", "COALESCE(deleted_at, 0)", "COALESCE(phash, 0) % 1000"] {
                out.push((col.to_string(), conn.query_row(&format!("SELECT COALESCE(SUM({col}), 0) FROM items"), [], |r| r.get(0)).unwrap()));
            }
            out
        };
        let (before, from) = {
            let conn = Connection::open(&path).unwrap();
            (counts(&conn), conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap())
        };
        let conn = open(&path).unwrap();
        let to: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        eprintln!("schema {from} -> {to}");
        for (name, n) in &before {
            eprintln!("  {name}: {n}");
        }
        assert_eq!(to as usize, SCHEMA_VERSION);
        assert_eq!(counts(&conn), before);
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(check, "ok");
        let broken: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(broken, 0);
        conn.execute("INSERT INTO items(kind, hash, ext, created_at, added_at) VALUES ('audio', 'test-sound', 'mp3', 0, 0)", []).unwrap();
        assert!(conn.execute("INSERT INTO items(kind, hash, ext, created_at, added_at) VALUES ('hologram', 'test-x', 'x', 0, 0)", []).is_err());
        let kinds: String = conn.query_row("SELECT group_concat(kind || '=' || n, ', ') FROM (SELECT kind, COUNT(*) n FROM items GROUP BY kind)", [], |r| r.get(0)).unwrap();
        eprintln!("  kinds after: {kinds}");
        let hits: i64 = conn.query_row("SELECT COUNT(*) FROM items_fts", [], |r| r.get(0)).unwrap();
        eprintln!("  search index rows: {hits}");
    }

    /// A brand-new library takes sounds too.
    #[test]
    fn new_library_allows_audio() {
        let conn = open_in_memory().unwrap();
        conn.execute("INSERT INTO items(kind, hash, ext, created_at, added_at) VALUES ('audio', 'h', 'mp3', 0, 0)", []).unwrap();
        assert!(conn.execute("INSERT INTO items(kind, hash, ext, created_at, added_at) VALUES ('hologram', 'i', 'x', 0, 0)", []).is_err());
    }
}
