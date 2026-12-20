//! Background workers that drain the persistent job queue.

use crate::state::AppState;
use meme_core::jobs::{self, Failure, Job};
use meme_core::library::AddOptions;
use meme_core::{ItemPatch, Kind, Library};
use meme_fetch::FetchError;
use meme_media::{Ffmpeg, MediaKind};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

/// With nothing queued, workers still look every this often (in case a wake-up was missed).
const IDLE_CHECK_MS: i64 = 30_000;

/// A meme changed in the background (new thumbnail, text read, now on Discord): the grid
/// updates that one tile instead of reloading.
#[derive(Clone, Serialize)]
pub struct ItemUpdated {
    pub id: i64,
    pub summary: Option<meme_core::ItemSummary>,
}

pub fn emit_item_updated(app: &AppHandle, lib: &Library, id: i64) {
    let summary = lib.summaries(&[id]).ok().and_then(|mut v| v.pop());
    let _ = app.emit("item-updated", ItemUpdated { id, summary });
}

pub fn spawn_all(app: AppHandle, state: &AppState) {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let thumb_workers = (cpus / 2).clamp(1, 6);
    let ctx = Ctx {
        app,
        lib: state.lib.clone(),
        ffmpeg: state.ffmpeg.clone(),
        notify: state.jobs_notify.clone(),
        ocr: state.ocr.clone(),
        discord: state.discord.clone(),
        fetcher: state.fetcher.clone(),
    };
    // OCR is CPU-heavy and the thumbnails matter more for browsing, so OCR gets two lanes.
    // Discord downloads run in parallel; uploads one at a time to spare a slow connection.
    // Links: two at a time.
    let lanes = [
        (jobs::THUMB, thumb_workers),
        (jobs::OCR, 2),
        (jobs::DOWNLOAD, 4),
        (jobs::DOWNLOAD_BIG, 1),
        (jobs::REFETCH, 3),
        (jobs::UPLOAD, 1),
        (jobs::FETCH, 2),
    ];
    for (kind, n) in lanes {
        for _ in 0..n {
            let ctx = ctx.clone();
            tauri::async_runtime::spawn(async move { ctx.run_loop(kind).await });
        }
    }
}

#[derive(Clone)]
struct Ctx {
    app: AppHandle,
    lib: Arc<Library>,
    ffmpeg: Option<Ffmpeg>,
    notify: Arc<Notify>,
    ocr: Option<Arc<dyn meme_ocr::OcrEngine>>,
    discord: Arc<crate::discord::DiscordState>,
    fetcher: Arc<meme_fetch::Fetcher>,
}

impl Ctx {
    async fn run_loop(self, kind: &'static str) {
        loop {
            // Listen before looking, so a job queued between the look and the wait still wakes us.
            let woken = self.notify.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            let claimed = jobs::claim(&self.lib.conn(), kind);
            match claimed {
                Ok(Some(job)) => self.handle(job).await,
                Ok(None) => self.wait_for_work(kind, woken).await,
                Err(e) => {
                    tracing::error!("claiming {kind} job: {e:#}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    /// Sleep until the next job of this kind is due, or until new work is queued. With
    /// nothing queued it only wakes now and then as a safety net (no busy polling).
    async fn wait_for_work(&self, kind: &str, woken: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>) {
        let due = jobs::next_due_in(&self.lib.read(), kind).ok().flatten().unwrap_or(IDLE_CHECK_MS).clamp(50, IDLE_CHECK_MS);
        tokio::select! {
            _ = woken => {}
            _ = tokio::time::sleep(Duration::from_millis(due as u64)) => {}
        }
    }

    async fn handle(&self, job: Job) {
        let result = match job.kind.as_str() {
            jobs::THUMB => self.thumb(&job).await,
            jobs::OCR => self.ocr(&job).await,
            jobs::DOWNLOAD | jobs::DOWNLOAD_BIG => self.download(&job).await,
            jobs::REFETCH => self.refetch(&job).await,
            jobs::UPLOAD => self.upload(&job).await,
            jobs::FETCH => self.fetch(&job).await,
            other => Err(Failure::Permanent { error: format!("unknown job kind {other}") }),
        };
        let conn = self.lib.conn();
        let r = match result {
            Ok(()) => jobs::complete(&conn, job.id),
            Err(f) => {
                tracing::warn!(job = job.id, kind = %job.kind, "job failed: {f:?}");
                jobs::fail(&conn, &job, f, max_attempts(&job.kind))
            }
        };
        if let Err(e) = r {
            tracing::error!("updating job {}: {e:#}", job.id);
        }
    }

    async fn thumb(&self, job: &Job) -> Result<(), Failure> {
        let Some(id) = job.item_id else { return Ok(()) };
        let item = match self.lib.media_info(id) {
            Ok(Some(i)) => i,
            _ => return Ok(()), // item was deleted
        };
        let (Some(hash), Some(media)) = (item.hash.clone(), item.media_path.clone()) else { return Ok(()) };
        let kind = match item.kind {
            Kind::Image => MediaKind::Image,
            Kind::Gif => MediaKind::Gif,
            Kind::Video => MediaKind::Video,
            Kind::Text => return Ok(()),
        };
        if kind == MediaKind::Video && self.ffmpeg.is_none() {
            return Err(Failure::Permanent { error: "ffmpeg not found; install it to get video thumbnails".into() });
        }
        let thumb = self.lib.storage.thumb_path(&hash);
        let ff = self.ffmpeg.clone();
        let thumb2 = thumb.clone();
        let res = tokio::task::spawn_blocking(move || -> anyhow::Result<(u32, u32, Option<i64>, i64)> {
            let media = std::path::PathBuf::from(media);
            let (w, h) = meme_media::make_thumbnail(ff.as_ref(), &media, kind, &thumb2)?;
            let duration = match (kind, ff.as_ref()) {
                (MediaKind::Video, Some(ff)) => meme_media::probe_video(ff, &media).ok().and_then(|i| i.duration_ms),
                _ => None,
            };
            let phash = meme_media::perceptual_hash(&meme_media::open_image(&thumb2)?);
            Ok((w, h, duration, phash))
        })
        .await
        .map_err(|e| Failure::Retry { error: e.to_string(), after_ms: None })?;

        let (w, h, duration, phash) = res.map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        let dims = |v: u32| if v > 0 { Some(v as i64) } else { None };
        let _ = thumb;
        self.lib
            .set_thumb_info(id, dims(w), dims(h), duration, phash)
            .map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        emit_item_updated(&self.app, &self.lib, id);
        Ok(())
    }
}

impl Ctx {
    async fn ocr(&self, job: &Job) -> Result<(), Failure> {
        let Some(id) = job.item_id else { return Ok(()) };
        let Some(engine) = self.ocr.clone() else {
            return Err(Failure::Permanent { error: "no OCR engine available (add English in Windows language settings)".into() });
        };
        let item = match self.lib.media_info(id) {
            Ok(Some(i)) => i,
            _ => return Ok(()),
        };
        let Some(media) = item.media_path.clone() else { return Ok(()) };
        let kind = item.kind;
        let ff = self.ffmpeg.clone();
        let tmp_dir = self.lib.storage.tmp_path("");
        let duration = item.duration_ms;

        let text = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
            let media = std::path::PathBuf::from(media);
            match kind {
                Kind::Video => {
                    let ff = ff.ok_or_else(|| anyhow::anyhow!("ffmpeg not found (needed to read text in videos)"))?;
                    let duration = duration.or_else(|| meme_media::probe_video(&ff, &media).ok().and_then(|i| i.duration_ms));
                    let frames = meme_media::video_frames(&ff, &media, duration, &tmp_dir, &format!("ocr-{id}"))?;
                    let mut parts = Vec::new();
                    for f in &frames {
                        let res = meme_media::open_image(f).and_then(|img| engine.recognize(&img).map(|o| o.text));
                        let _ = std::fs::remove_file(f);
                        parts.push(res?);
                    }
                    Ok(meme_ocr::merge_texts(&parts))
                }
                _ => Ok(engine.recognize(&meme_media::open_image(&media)?)?.text),
            }
        })
        .await
        .map_err(|e| Failure::Retry { error: e.to_string(), after_ms: None })?
        .map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;

        let engine_name = self.ocr.as_ref().map(|e| e.name()).unwrap_or("none");
        self.lib
            .set_ocr(id, &text, engine_name, None)
            .map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        emit_item_updated(&self.app, &self.lib, id);
        Ok(())
    }
}

impl Ctx {
    async fn download(&self, job: &Job) -> Result<(), Failure> {
        let Some(ref_id) = job.payload.get("ref_id").and_then(|v| v.as_i64()) else {
            return Err(Failure::Permanent { error: "bad download job".into() });
        };
        let client = self.discord.client();
        let force = job.payload.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
        // Memes handed to the bot (inbox channel, "Save to Meme Store") go into no folder.
        let unfiled = job.payload.get("unfiled").and_then(|v| v.as_bool()).unwrap_or(false);
        if meme_discord::sync::download_ref_to(&self.lib, client.as_ref(), ref_id, force, unfiled).await? == meme_discord::sync::Downloaded::Skipped {
            let _ = self.app.emit("discord-skipped", ());
            return Ok(());
        }
        // New files get thumbnail + OCR jobs; wake those workers.
        self.notify.notify_waiters();
        let _ = self.app.emit("library-changed", ());
        Ok(())
    }

    async fn refetch(&self, job: &Job) -> Result<(), Failure> {
        let Some(id) = job.item_id else { return Ok(()) };
        let Some(client) = self.discord.client() else {
            return Err(Failure::Wait { error: "Discord bot not connected".into(), after_ms: 60 * 1000 });
        };
        meme_discord::backup::refetch_item(&self.lib, &client, id).await?;
        self.notify.notify_waiters();
        Ok(())
    }

    async fn upload(&self, job: &Job) -> Result<(), Failure> {
        let Some(id) = job.item_id else { return Ok(()) };
        // Trashed while waiting: skip it (restoring queues it again).
        if self.lib.is_trashed(id).unwrap_or(false) {
            return Ok(());
        }
        let Some(client) = self.discord.client() else {
            return Err(Failure::Wait { error: "Discord bot not connected".into(), after_ms: 60 * 1000 });
        };
        let limit = self.discord.upload_limit.load(std::sync::atomic::Ordering::Relaxed);
        let limit = if limit > 0 { limit } else { meme_discord::client::upload_limit(None) };

        // Report how far the upload is, for the progress bar in the status bar.
        let progress = Arc::new(meme_discord::client::UploadProgress::default());
        let client = client.with_upload_progress(progress.clone());
        let name = self
            .lib
            .summaries(&[id])
            .ok()
            .and_then(|mut v| v.pop())
            .map(|i| if i.title.trim().is_empty() { i.source_name } else { i.title })
            .unwrap_or_default();
        let (app, p, shown_name) = (self.app.clone(), progress.clone(), name.clone());
        let ticker = tauri::async_runtime::spawn(async move {
            use std::sync::atomic::Ordering::Relaxed;
            loop {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let total = p.total.load(Relaxed);
                if total > 0 {
                    let shown = UploadShown { id, name: shown_name.clone(), sent: p.sent.load(Relaxed), total, active: true };
                    let _ = app.emit("upload-progress", shown);
                }
            }
        });
        let result = meme_discord::sync::upload_item(&self.lib, &client, id, limit).await;
        // Wait until the ticker has really stopped, so no late "99%" lands after the "done".
        ticker.abort();
        let _ = ticker.await;
        let _ = self.app.emit("upload-progress", UploadShown { id, name, sent: 0, total: 0, active: false });
        result?;
        // Only this meme changed (it now has a Discord copy): update its tile, no reload.
        emit_item_updated(&self.app, &self.lib, id);
        Ok(())
    }
}

#[derive(Clone, Serialize)]
struct UploadShown {
    id: i64,
    name: String,
    sent: u64,
    total: u64,
    active: bool,
}

#[derive(Clone, Serialize)]
struct LinkDone {
    url: String,
    ids: Vec<i64>,
    added: usize,
}

#[derive(Clone, Serialize)]
struct LinkFailed {
    url: String,
    error: String,
}

impl Ctx {
    /// Download a meme from a link, add it to the library and queue its upload to the vault.
    async fn fetch(&self, job: &Job) -> Result<(), Failure> {
        let url = job.payload.get("url").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        if url.is_empty() {
            return Err(Failure::Permanent { error: "bad link job".into() });
        }
        let folder_id = job.payload.get("folder_id").and_then(|v| v.as_i64());
        let tags: Vec<String> = job.payload.get("tags").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        // A note to use instead of the link (a meme saved from a Discord message elsewhere:
        // its signed file link means nothing, the message's own link does).
        let given_note = job.payload.get("note").and_then(|v| v.as_str()).map(str::to_string);
        let failed = |error: &str| {
            let _ = self.app.emit("link-failed", LinkFailed { url: url.clone(), error: error.to_string() });
        };

        let dir = self.lib.storage.tmp_path("");
        let fetched = match self.fetcher.fetch(&url, &dir, &format!("link{}", job.id)).await {
            Ok(f) => f,
            Err(FetchError::Retry(error)) => {
                if job.attempts >= max_attempts(jobs::FETCH) {
                    failed(&error);
                }
                return Err(Failure::Retry { error, after_ms: None });
            }
            Err(FetchError::Failed(error)) => {
                failed(&error);
                return Err(Failure::Permanent { error });
            }
        };

        let lib = self.lib.clone();
        let source = url.clone();
        let stored = tokio::task::spawn_blocking(move || -> anyhow::Result<(Vec<i64>, usize)> {
            let mut ids = Vec::new();
            let mut added = 0;
            let mut first_error = None;
            for file in &fetched.files {
                let stored = match lib.storage.ingest_tmp(&file.path) {
                    Ok(s) => s,
                    Err(e) => {
                        first_error.get_or_insert(e);
                        continue;
                    }
                };
                let opts = AddOptions {
                    folder_id,
                    tags: tags.clone(),
                    source_name: Some(file.name.clone()),
                    created_at: fetched.posted_at,
                    ..Default::default()
                };
                let out = lib.register_stored(&stored, &opts)?;
                if out.created {
                    added += 1;
                    // The post text and the link are searchable and shown in the inspector.
                    let note = match (&given_note, &fetched.text) {
                        (Some(n), _) => n.clone(),
                        (None, Some(t)) => format!("{t}\n\n{source}"),
                        (None, None) => source.clone(),
                    };
                    lib.update_item(out.item_id, &ItemPatch { note: Some(note), ..Default::default() })?;
                }
                ids.push(out.item_id);
            }
            match first_error {
                Some(e) if ids.is_empty() => Err(e),
                _ => Ok((ids, added)),
            }
        })
        .await
        .map_err(|e| Failure::Retry { error: e.to_string(), after_ms: None })?;

        let (ids, added) = match stored {
            Ok(r) => r,
            Err(e) => {
                let error = if format!("{e:#}").contains("unsupported file type") {
                    "that link isn't a picture or video".to_string()
                } else {
                    format!("{e:#}")
                };
                failed(&error);
                return Err(Failure::Permanent { error });
            }
        };

        if added > 0 {
            crate::discord::queue_uploads_if_on(&self.lib);
        }
        self.notify.notify_waiters();
        let _ = self.app.emit("library-changed", ());
        let _ = self.app.emit("link-imported", LinkDone { url, ids, added });
        Ok(())
    }
}

fn max_attempts(kind: &str) -> i64 {
    match kind {
        jobs::THUMB | jobs::OCR => 3,
        jobs::FETCH => 6,
        _ => jobs::DEFAULT_MAX_ATTEMPTS,
    }
}
