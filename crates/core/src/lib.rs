//! Core of Meme Store: the SQLite library, content-addressed file storage,
//! search, and the persistent job queue that drives every background task.

pub mod db;
pub mod duplicates;
pub mod fts;
pub mod gifs;
pub mod jobs;
pub mod library;
pub mod models;
pub mod search;
pub mod storage;
pub mod tags;

pub use library::Library;
pub use models::*;

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
