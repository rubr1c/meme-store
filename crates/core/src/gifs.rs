//! GIFs from the picker's GIF search: favorites and the ones used lately. They are kept apart
//! from the memes (own table, own files in `library/gifs/`) and are never uploaded.

use crate::{now_ms, Library};
use anyhow::Result;
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use std::path::PathBuf;

/// How many used GIFs are remembered (favorites are kept apart from this).
pub const RECENT_KEPT: i64 = 40;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Gif {
    pub id: String,
    pub title: String,
    /// Its web page: pasted in Discord this shows the GIF.
    pub url: String,
    pub mp4: String,
    /// Empty when only the other formats are known.
    pub gif: String,
    pub webp: String,
    pub width: i64,
    pub height: i64,
    pub favorite: bool,
    /// The app's own copies (favorites only, once downloaded).
    pub mp4_path: Option<String>,
    pub webp_path: Option<String>,
}

const COLS: &str = "id, title, url, mp4, gif, webp, width, height, favorited_at IS NOT NULL";
/// The files kept for a favorite: the one to paste and the one for its tile.
const KEPT: [&str; 2] = ["mp4", "webp"];

impl Library {
    /// Where a favorite's own copy lives (it may not be downloaded yet).
    pub fn gif_file(&self, id: &str, ext: &str) -> PathBuf {
        self.root().join("gifs").join(format!("{}.{ext}", &blake3::hash(id.as_bytes()).to_hex()[..24]))
    }

    fn gif_row(&self, r: &Row) -> rusqlite::Result<Gif> {
        let id: String = r.get(0)?;
        let favorite: bool = r.get(8)?;
        let own = |ext: &str| Some(self.gif_file(&id, ext)).filter(|p| favorite && p.is_file()).map(|p| p.to_string_lossy().into_owned());
        Ok(Gif {
            mp4_path: own("mp4"),
            webp_path: own("webp"),
            title: r.get(1)?,
            url: r.get(2)?,
            mp4: r.get(3)?,
            gif: r.get(4)?,
            webp: r.get(5)?,
            width: r.get(6)?,
            height: r.get(7)?,
            favorite,
            id,
        })
    }

    pub fn get_gif(&self, id: &str) -> Result<Option<Gif>> {
        Ok(self.read().query_row(&format!("SELECT {COLS} FROM gifs WHERE id = ?1"), [id], |r| self.gif_row(r)).optional()?)
    }

    /// Every favorite, newest star first.
    pub fn favorite_gifs(&self) -> Result<Vec<Gif>> {
        let conn = self.read();
        let mut st = conn.prepare_cached(&format!("SELECT {COLS} FROM gifs WHERE favorited_at IS NOT NULL ORDER BY favorited_at DESC, rowid DESC"))?;
        let rows = st.query_map([], |r| self.gif_row(r))?.collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The GIFs used lately, newest first.
    pub fn recent_gifs(&self, limit: i64) -> Result<Vec<Gif>> {
        let conn = self.read();
        let mut st =
            conn.prepare_cached(&format!("SELECT {COLS} FROM gifs WHERE last_used_at IS NOT NULL ORDER BY last_used_at DESC, rowid DESC LIMIT ?1"))?;
        let rows = st.query_map([limit], |r| self.gif_row(r))?.collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Star or unstar a GIF. Unstarring removes the app's own copies of it.
    pub fn set_gif_favorite(&self, gif: &Gif, on: bool) -> Result<()> {
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            if on {
                upsert(&tx, gif)?;
                tx.execute("UPDATE gifs SET favorited_at = COALESCE(favorited_at, ?2) WHERE id = ?1", params![gif.id, now_ms()])?;
            } else {
                tx.execute("UPDATE gifs SET favorited_at = NULL WHERE id = ?1", [&gif.id])?;
                prune(&tx)?;
            }
            tx.commit()?;
        }
        if !on {
            for ext in KEPT {
                let _ = std::fs::remove_file(self.gif_file(&gif.id, ext));
            }
        }
        Ok(())
    }

    pub fn mark_gif_used(&self, gif: &Gif) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        upsert(&tx, gif)?;
        tx.execute("UPDATE gifs SET last_used_at = ?2 WHERE id = ?1", params![gif.id, now_ms()])?;
        prune(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

/// Add it, or bring its addresses up to date (never forgetting a known .gif address).
fn upsert(conn: &rusqlite::Connection, g: &Gif) -> Result<()> {
    conn.execute(
        "INSERT INTO gifs(id, title, url, mp4, gif, webp, width, height) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, url = excluded.url, mp4 = excluded.mp4,
           gif = CASE WHEN excluded.gif = '' THEN gif ELSE excluded.gif END, webp = excluded.webp,
           width = excluded.width, height = excluded.height",
        params![g.id, g.title, g.url, g.mp4, g.gif, g.webp, g.width, g.height],
    )?;
    Ok(())
}

/// Forget GIFs that are neither starred nor among the last ones used.
fn prune(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute(
        "UPDATE gifs SET last_used_at = NULL WHERE last_used_at IS NOT NULL AND id NOT IN
           (SELECT id FROM gifs WHERE last_used_at IS NOT NULL ORDER BY last_used_at DESC, rowid DESC LIMIT ?1)",
        [RECENT_KEPT],
    )?;
    conn.execute("DELETE FROM gifs WHERE favorited_at IS NULL AND last_used_at IS NULL", [])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(id: &str) -> Gif {
        Gif {
            id: id.into(),
            title: format!("{id} title"),
            url: format!("https://klipy.com/gifs/{id}"),
            mp4: format!("https://static.klipy.com/{id}.mp4"),
            gif: format!("https://static.klipy.com/{id}.gif"),
            ..Default::default()
        }
    }
    fn ids(v: Vec<Gif>) -> Vec<String> {
        v.into_iter().map(|g| g.id).collect()
    }

    #[test]
    fn favorites_stay_apart_from_the_memes() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let before = lib.change_counter().unwrap();
        lib.set_gif_favorite(&gif("cat"), true).unwrap();
        lib.set_gif_favorite(&gif("dog"), true).unwrap();
        lib.set_gif_favorite(&gif("cat"), true).unwrap();
        assert!(lib.change_counter().unwrap() > before, "worth a backup");
        assert_eq!(lib.favorite_gifs().unwrap().len(), 2);

        let (items, jobs): (i64, i64) =
            lib.read().query_row("SELECT (SELECT COUNT(*) FROM items), (SELECT COUNT(*) FROM jobs)", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((items, jobs), (0, 0), "no meme, no upload");

        // Its own copy shows up once it is there, and goes when it is unstarred.
        let file = lib.gif_file("cat", "mp4");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(lib.get_gif("cat").unwrap().unwrap().mp4_path, Some(file.to_string_lossy().into_owned()));
        lib.set_gif_favorite(&gif("cat"), false).unwrap();
        assert!(!file.exists());
        assert!(lib.get_gif("cat").unwrap().is_none());
        assert_eq!(ids(lib.favorite_gifs().unwrap()), ["dog"]);
    }

    #[test]
    fn remembers_the_last_used_and_never_drops_favorites() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        lib.set_gif_favorite(&gif("star"), true).unwrap();
        lib.mark_gif_used(&gif("star")).unwrap();
        let before = lib.change_counter().unwrap();
        for i in 0..RECENT_KEPT + 5 {
            lib.mark_gif_used(&gif(&format!("g{i}"))).unwrap();
        }
        assert_eq!(lib.change_counter().unwrap(), before, "using one is no reason for a backup");
        assert_eq!(lib.recent_gifs(1000).unwrap().len() as i64, RECENT_KEPT);
        assert_eq!(ids(lib.favorite_gifs().unwrap()), ["star"]);
        assert!(lib.get_gif("g0").unwrap().is_none(), "old ones are forgotten");

        // A search that didn't know the .gif address doesn't lose the one already known.
        lib.mark_gif_used(&Gif { gif: String::new(), ..gif("star") }).unwrap();
        assert_eq!(lib.get_gif("star").unwrap().unwrap().gif, gif("star").gif);
        // Unstarred but just used: still among the recent ones.
        lib.set_gif_favorite(&gif("star"), false).unwrap();
        let star = lib.get_gif("star").unwrap().unwrap();
        assert!(!star.favorite);
    }
}
