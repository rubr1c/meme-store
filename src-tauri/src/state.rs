use meme_core::Library;
use meme_media::Ffmpeg;
use meme_ocr::OcrEngine;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub struct AppState {
    pub lib: Arc<Library>,
    pub ffmpeg: Option<Ffmpeg>,
    pub ocr: Option<Arc<dyn OcrEngine>>,
    /// Wakes background workers when new jobs are queued.
    pub jobs_notify: Arc<Notify>,
    pub import: Arc<Mutex<ImportProgress>>,
    pub discord: Arc<crate::discord::DiscordState>,
    pub fetcher: Arc<meme_fetch::Fetcher>,
    pub gifs: Arc<crate::gifs::GifState>,
    pub vision: Arc<crate::vision::Vision>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportProgress {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub added: usize,
    pub duplicates: usize,
    pub skipped: usize,
    pub current: String,
    pub errors: Vec<String>,
}

/// Error type returned to the frontend as a plain message.
#[derive(Debug)]
pub struct CmdError(pub String);

impl<E: Into<anyhow::Error>> From<E> for CmdError {
    fn from(e: E) -> Self {
        CmdError(format!("{:#}", e.into()))
    }
}

impl Serialize for CmdError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

pub type CmdResult<T> = Result<T, CmdError>;
