use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

/// Rebuild the full-text row for one item from items, tags and OCR text.
pub fn reindex_item(conn: &Connection, item_id: i64) -> Result<()> {
    conn.execute("DELETE FROM items_fts WHERE rowid = ?1", [item_id])?;
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT title || ' ' || source_name, note, text_body FROM items WHERE id = ?1",
            [item_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((title, note, body)) = row else { return Ok(()) };
    let tags: String = conn.query_row(
        "SELECT COALESCE(group_concat(t.name, ' '), '') FROM item_tags it
         JOIN tags t ON t.id = it.tag_id WHERE it.item_id = ?1",
        [item_id],
        |r| r.get(0),
    )?;
    let ocr: String = conn
        .query_row("SELECT text FROM ocr WHERE item_id = ?1", [item_id], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    conn.execute(
        "INSERT INTO items_fts(rowid, title, note, body, tags, ocr) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![item_id, title, note, body, tags, ocr],
    )?;
    Ok(())
}
