//! The pictures' vectors, kept beside the library in their own small database
//! (`vectors.db`), by content hash. They are not in `library.db` because that is backed up to
//! Discord over a slow line, and vectors can always be worked out again from the thumbnails.
//! Each number is stored as one byte: a vector's direction is all that matters.

use crate::DIM;
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct Vectors {
    conn: Mutex<Connection>,
    /// Every vector, in memory while searches are going on (dropped again when idle).
    loaded: Mutex<Option<Arc<Loaded>>>,
}

struct Loaded {
    hashes: Vec<String>,
    /// `hashes.len()` rows of [`DIM`] bytes.
    rows: Vec<i8>,
    /// One over each row's length.
    scale: Vec<f32>,
}

impl Vectors {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS vec (hash TEXT PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;",
        )?;
        Ok(Self { conn: Mutex::new(conn), loaded: Mutex::new(None) })
    }

    pub fn count(&self) -> Result<usize> {
        Ok(self.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM vec", [], |r| r.get::<_, i64>(0))? as usize)
    }

    /// The hashes that have a vector.
    pub fn known(&self) -> Result<HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT hash FROM vec")?;
        let out = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(out)
    }

    pub fn put(&self, hash: &str, v: &[f32]) -> Result<()> {
        anyhow::ensure!(v.len() == DIM, "a vector has {} numbers, not {DIM}", v.len());
        let top = v.iter().fold(0f32, |m, x| m.max(x.abs()));
        anyhow::ensure!(top > 0.0 && top.is_finite(), "an empty vector");
        let bytes: Vec<u8> = v.iter().map(|x| (x / top * 127.0).round() as i8 as u8).collect();
        self.conn.lock().unwrap().execute("INSERT OR REPLACE INTO vec (hash, v) VALUES (?1, ?2)", params![hash, bytes])?;
        *self.loaded.lock().unwrap() = None;
        Ok(())
    }

    /// A picture's own vector (length 1), for "more like this".
    pub fn get(&self, hash: &str) -> Result<Option<Vec<f32>>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare_cached("SELECT v FROM vec WHERE hash = ?1")?;
        let mut rows = stmt.query([hash])?;
        let Some(row) = rows.next()? else { return Ok(None) };
        let bytes: Vec<u8> = row.get(0)?;
        if bytes.len() != DIM {
            return Ok(None);
        }
        let mut v: Vec<f32> = bytes.iter().map(|b| *b as i8 as f32).collect();
        unit(&mut v);
        Ok(Some(v))
    }

    /// Forget vectors of pictures that are gone. Returns how many were removed.
    pub fn keep_only(&self, alive: &HashSet<String>) -> Result<usize> {
        let gone: Vec<String> = self.known()?.into_iter().filter(|h| !alive.contains(h)).collect();
        if gone.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for h in &gone {
            tx.execute("DELETE FROM vec WHERE hash = ?1", [h])?;
        }
        tx.commit()?;
        *self.loaded.lock().unwrap() = None;
        Ok(gone.len())
    }

    fn loaded(&self) -> Result<Arc<Loaded>> {
        if let Some(l) = self.loaded.lock().unwrap().clone() {
            return Ok(l);
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT hash, v FROM vec")?;
        let mut l = Loaded { hashes: Vec::new(), rows: Vec::new(), scale: Vec::new() };
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let bytes: Vec<u8> = r.get(1)?;
            if bytes.len() != DIM {
                continue;
            }
            let len = bytes.iter().map(|b| (*b as i8 as f32).powi(2)).sum::<f32>().sqrt();
            if len == 0.0 {
                continue;
            }
            l.hashes.push(r.get(0)?);
            l.rows.extend(bytes.iter().map(|b| *b as i8));
            l.scale.push(1.0 / len);
        }
        let l = Arc::new(l);
        *self.loaded.lock().unwrap() = Some(l.clone());
        Ok(l)
    }

    /// The pictures that point most the way `q` (length 1) does: (hash, likeness from -1 to 1),
    /// best first, at most `limit`, none under `floor`.
    pub fn nearest(&self, q: &[f32], limit: usize, floor: f32) -> Result<Vec<(String, f32)>> {
        anyhow::ensure!(q.len() == DIM, "a vector has {} numbers, not {DIM}", q.len());
        let l = self.loaded()?;
        let mut hits: Vec<(usize, f32)> = l
            .rows
            .chunks_exact(DIM)
            .zip(&l.scale)
            .enumerate()
            .filter_map(|(i, (row, scale))| {
                let dot: f32 = row.iter().zip(q).map(|(a, b)| *a as f32 * b).sum();
                let s = dot * scale;
                (s >= floor).then_some((i, s))
            })
            .collect();
        hits.sort_by(|a, b| b.1.total_cmp(&a.1));
        hits.truncate(limit);
        Ok(hits.into_iter().map(|(i, s)| (l.hashes[i].clone(), s)).collect())
    }

    /// The pictures that stand out for `q`: the model's scores sit close together (words and
    /// their picture score about 0.27, words and any other picture about 0.21), so what counts
    /// is how far a picture is above the average of all of them: at least `z` times the usual
    /// spread. With too few pictures to say what is usual (under 40), `floor` decides alone.
    /// Best first, at most `limit`.
    pub fn standouts(&self, q: &[f32], limit: usize, z: f32, floor: f32) -> Result<Vec<(String, f32)>> {
        let all = self.nearest(q, usize::MAX, -1.0)?;
        if all.len() < 40 {
            return Ok(all.into_iter().take_while(|h| h.1 >= floor).take(limit).collect());
        }
        let n = all.len() as f32;
        let mean = all.iter().map(|h| h.1).sum::<f32>() / n;
        let spread = (all.iter().map(|h| (h.1 - mean).powi(2)).sum::<f32>() / n).sqrt();
        let least = mean + z * spread;
        Ok(all.into_iter().take_while(|h| h.1 >= least).take(limit).collect())
    }

    /// Let go of the vectors held in memory (they are read again when needed).
    pub fn rest(&self) {
        *self.loaded.lock().unwrap() = None;
    }
}

/// Scale to length 1.
pub fn unit(v: &mut [f32]) {
    let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if len > 0.0 {
        v.iter_mut().for_each(|x| *x /= len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn towards(i: usize, also: usize) -> Vec<f32> {
        let mut v = vec![0.01f32; DIM];
        v[i] = 1.0;
        v[also] = 0.4;
        unit(&mut v);
        v
    }

    #[test]
    fn finds_the_nearest_and_forgets_the_gone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Vectors::open(&dir.path().join("vectors.db")).unwrap();
        store.put("cat", &towards(3, 9)).unwrap();
        store.put("dog", &towards(9, 3)).unwrap();
        store.put("car", &towards(200, 201)).unwrap();
        assert_eq!(store.count().unwrap(), 3);

        let hits = store.nearest(&towards(3, 9), 10, 0.3).unwrap();
        assert_eq!(hits.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), ["cat", "dog"]);
        assert!(hits[0].1 > 0.99, "a picture is most like itself: {}", hits[0].1);
        assert!(hits[1].1 < 0.9);

        // What comes back from disk points the same way as what went in.
        let back = store.get("cat").unwrap().unwrap();
        let same: f32 = back.iter().zip(towards(3, 9)).map(|(a, b)| a * b).sum();
        assert!(same > 0.999, "{same}");
        assert!(store.get("nope").unwrap().is_none());

        let alive: HashSet<String> = ["cat".to_string(), "car".to_string()].into();
        assert_eq!(store.keep_only(&alive).unwrap(), 1);
        assert!(store.nearest(&towards(9, 3), 10, 0.0).unwrap().iter().all(|h| h.0 != "dog"));
        // It is all still there after closing.
        drop(store);
        let store = Vectors::open(&dir.path().join("vectors.db")).unwrap();
        assert_eq!(store.count().unwrap(), 2);
    }
}

#[cfg(test)]
mod standout_tests {
    use super::*;

    /// 200 pictures pointing all over the place, three of them the way the question does.
    #[test]
    fn only_what_stands_out_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Vectors::open(&dir.path().join("v.db")).unwrap();
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let mut q = vec![0.0f32; DIM];
        q[5] = 1.0;
        for i in 0..200 {
            let mut v: Vec<f32> = (0..DIM).map(|_| noise()).collect();
            if i < 3 {
                v[5] += 8.0 - i as f32;
            }
            unit(&mut v);
            store.put(&format!("p{i}"), &v).unwrap();
        }
        let found = store.standouts(&q, 50, 2.5, 0.9).unwrap();
        assert_eq!(found.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), ["p0", "p1", "p2"]);
        // A question nothing answers finds nothing (or next to nothing), not the best of a bad lot.
        let mut other = vec![0.0f32; DIM];
        other[400] = 1.0;
        assert!(store.standouts(&other, 50, 3.5, 0.9).unwrap().len() <= 1);
        // With only a few pictures the fixed floor decides.
        let few = Vectors::open(&dir.path().join("few.db")).unwrap();
        few.put("a", &q).unwrap();
        let mut off = q.clone();
        off[6] = 2.0;
        unit(&mut off);
        few.put("b", &off).unwrap();
        assert_eq!(few.standouts(&q, 50, 2.5, 0.9).unwrap().len(), 1);
        assert_eq!(few.standouts(&q, 50, 2.5, 0.3).unwrap().len(), 2);
    }
}
