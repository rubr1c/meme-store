//! Save hand-checked "text in the image" for many memes at once.
//! `cargo run -p meme-core --example set_ocr -- <library.db> <file.json>...`
//! Each JSON file maps item id (as a string) to the text. Rewrites the search index too.

use rusqlite::{params, Connection};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let db = args.next().expect("library.db path");
    let mut conn = Connection::open(db)?;
    conn.busy_timeout(std::time::Duration::from_secs(20))?;
    let tx = conn.transaction()?;
    let mut n = 0;
    for file in args {
        let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        for (id, text) in map {
            let id: i64 = id.parse()?;
            tx.execute(
                "INSERT INTO ocr(item_id, text, engine, confidence, done_at) VALUES (?1, ?2, 'manual', NULL, ?3)
                 ON CONFLICT(item_id) DO UPDATE SET text = excluded.text, engine = 'manual', confidence = NULL, done_at = excluded.done_at",
                params![id, text.trim(), meme_core::now_ms()],
            )?;
            meme_core::fts::reindex_item(&tx, id)?;
            n += 1;
        }
    }
    tx.commit()?;
    println!("updated {n}");
    Ok(())
}
