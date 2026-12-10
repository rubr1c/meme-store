use crate::models::Kind;
use anyhow::{bail, Context, Result};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

/// Content-addressed media store: `media/ab/cd/<blake3>.<ext>`, thumbnails in `thumbs/ab/<blake3>.jpg`.
#[derive(Debug, Clone)]
pub struct Storage {
    root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Stored {
    pub hash: String,
    pub ext: String,
    pub size: i64,
    pub kind: Kind,
    pub path: PathBuf,
}

impl Storage {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        for dir in ["media", "thumbs", "tmp"] {
            fs::create_dir_all(root.join(dir))?;
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn media_path(&self, hash: &str, ext: &str) -> PathBuf {
        self.root
            .join("media")
            .join(&hash[0..2])
            .join(&hash[2..4])
            .join(format!("{hash}.{ext}"))
    }

    pub fn thumb_path(&self, hash: &str) -> PathBuf {
        self.root.join("thumbs").join(&hash[0..2]).join(format!("{hash}.jpg"))
    }

    pub fn tmp_path(&self, name: &str) -> PathBuf {
        self.root.join("tmp").join(name)
    }

    /// Copy `src` into the store (hashing while copying). The source file is left untouched.
    pub fn ingest_copy(&self, src: &Path) -> Result<Stored> {
        let file = File::open(src).with_context(|| format!("opening {}", src.display()))?;
        let tmp = self.tmp_path(&format!("in-{}-{}", std::process::id(), unique()));
        let result = self.copy_hashed(BufReader::with_capacity(256 * 1024, file), &tmp);
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Move an already-downloaded temp file into the store. The file is only read once (to hash
    /// it) and then renamed into place, never written a second time.
    pub fn ingest_tmp(&self, tmp_file: &Path) -> Result<Stored> {
        let result = self.move_hashed(tmp_file);
        let _ = fs::remove_file(tmp_file);
        result
    }

    fn move_hashed(&self, src: &Path) -> Result<Stored> {
        let mut reader = BufReader::with_capacity(256 * 1024, File::open(src)?);
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut head: Vec<u8> = Vec::with_capacity(8192);
        let mut size: u64 = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if head.len() < 8192 {
                let take = (8192 - head.len()).min(n);
                head.extend_from_slice(&buf[..take]);
            }
            hasher.update(&buf[..n]);
            size += n as u64;
        }
        drop(reader);
        let Some((kind, ext)) = detect(&head) else {
            bail!("unsupported file type");
        };
        let hash = hasher.finalize().to_hex().to_string();
        let path = self.media_path(&hash, ext);
        if !path.exists() {
            fs::create_dir_all(path.parent().unwrap())?;
            if fs::rename(src, &path).is_err() && !path.exists() {
                // Another drive (rename can't cross volumes): copy through a temp file instead.
                let tmp = self.tmp_path(&format!("mv-{}-{}", std::process::id(), unique()));
                let copied = fs::copy(src, &tmp).and_then(|_| fs::rename(&tmp, &path));
                if let Err(e) = copied {
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
            }
        }
        Ok(Stored { hash, ext: ext.to_string(), size: size as i64, kind, path })
    }

    fn copy_hashed(&self, mut reader: impl Read, tmp: &Path) -> Result<Stored> {
        let mut out = File::create(tmp)?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut head: Vec<u8> = Vec::with_capacity(8192);
        let mut size: u64 = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if head.len() < 8192 {
                let take = (8192 - head.len()).min(n);
                head.extend_from_slice(&buf[..take]);
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            size += n as u64;
        }
        out.flush()?;
        drop(out);

        let Some((kind, ext)) = detect(&head) else {
            fs::remove_file(tmp)?;
            bail!("unsupported file type");
        };
        let hash = hasher.finalize().to_hex().to_string();
        let path = self.media_path(&hash, ext);
        if path.exists() {
            fs::remove_file(tmp)?;
        } else {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::rename(tmp, &path)?;
        }
        Ok(Stored { hash, ext: ext.to_string(), size: size as i64, kind, path })
    }

    /// Remove a stored file and its thumbnail (ignores missing files).
    pub fn remove(&self, hash: &str, ext: &str) {
        let _ = fs::remove_file(self.media_path(hash, ext));
        let _ = fs::remove_file(self.thumb_path(hash));
    }

    /// Clear leftovers from interrupted copies/downloads.
    pub fn clean_tmp(&self) {
        if let Ok(entries) = fs::read_dir(self.root.join("tmp")) {
            for e in entries.flatten() {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Detect a supported media type from magic bytes.
pub fn detect(head: &[u8]) -> Option<(Kind, &'static str)> {
    let t = infer::get(head)?;
    let kind = match t.mime_type() {
        "image/png" | "image/jpeg" | "image/webp" | "image/bmp" | "image/avif" => Kind::Image,
        "image/gif" => Kind::Gif,
        "video/mp4" | "video/webm" | "video/quicktime" | "video/x-matroska" | "video/x-m4v" => Kind::Video,
        _ => return None,
    };
    Some((kind, t.extension()))
}

pub fn detect_path(path: &Path) -> Option<(Kind, &'static str)> {
    let mut f = File::open(path).ok()?;
    let mut head = vec![0u8; 8192];
    let n = f.read(&mut head).ok()?;
    detect(&head[..n])
}

fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed) ^ (crate::now_ms() as u64).rotate_left(20)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0,
        1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0, 1, 0,
        0, 5, 0, 1, 0x0D, 0x0A, 0x2D, 0xB4, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn same_content_is_stored_once() {
        let dir = tempfile::tempdir().unwrap();
        let st = Storage::new(dir.path().join("lib")).unwrap();
        let a = dir.path().join("a.png");
        let b = dir.path().join("b.png");
        fs::write(&a, PNG_1X1).unwrap();
        fs::write(&b, PNG_1X1).unwrap();
        let s1 = st.ingest_copy(&a).unwrap();
        let s2 = st.ingest_copy(&b).unwrap();
        assert_eq!(s1.hash, s2.hash);
        assert_eq!(s1.kind, Kind::Image);
        assert_eq!(s1.ext, "png");
        assert!(s1.path.exists());
        assert!(a.exists(), "source must be untouched");
    }

    #[test]
    fn downloads_move_into_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let st = Storage::new(dir.path().join("lib")).unwrap();
        let tmp = st.tmp_path("dl-1");
        fs::write(&tmp, PNG_1X1).unwrap();
        let s = st.ingest_tmp(&tmp).unwrap();
        assert!(!tmp.exists(), "the download is moved, not copied");
        assert_eq!(fs::read(&s.path).unwrap(), PNG_1X1);
        // The same file again: the stored copy stays, the new download goes.
        fs::write(&tmp, PNG_1X1).unwrap();
        let again = st.ingest_tmp(&tmp).unwrap();
        assert_eq!(again.hash, s.hash);
        assert!(!tmp.exists());
        // Not a meme file: refused and cleaned up.
        fs::write(&tmp, b"hello").unwrap();
        assert!(st.ingest_tmp(&tmp).is_err());
        assert!(!tmp.exists());
    }

    #[test]
    fn rejects_unknown_files() {
        let dir = tempfile::tempdir().unwrap();
        let st = Storage::new(dir.path().join("lib")).unwrap();
        let f = dir.path().join("x.txt");
        fs::write(&f, b"hello").unwrap();
        assert!(st.ingest_copy(&f).is_err());
        assert_eq!(fs::read_dir(dir.path().join("lib/tmp")).unwrap().count(), 0);
    }
}
