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
];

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
    Ok(())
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
}
