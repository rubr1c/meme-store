//! Background workers that drain the persistent job queue.

use crate::state::AppState;
use meme_core::jobs::{self, Failure, Job};
use meme_core::{Kind, Library};
use meme_media::{Ffmpeg, MediaKind};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

#[derive(Clone, Serialize)]
struct ItemUpdated {
    id: i64,
    thumb_path: Option<String>,
}

pub fn spawn_all(app: AppHandle, state: &AppState) {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let thumb_workers = (cpus / 2).clamp(1, 6);
    for _ in 0..thumb_workers {
        let ctx = Ctx { app: app.clone(), lib: state.lib.clone(), ffmpeg: state.ffmpeg.clone(), notify: state.jobs_notify.clone(), ocr: state.ocr.clone(), discord: state.discord.clone() };
        tauri::async_runtime::spawn(async move { ctx.run_loop(jobs::THUMB).await });
    }
    // OCR is CPU-heavy and the thumbnails matter more for browsing, so keep it to two lanes.
    for _ in 0..2 {
        let ctx = Ctx { app: app.clone(), lib: state.lib.clone(), ffmpeg: state.ffmpeg.clone(), notify: state.jobs_notify.clone(), ocr: state.ocr.clone(), discord: state.discord.clone() };
        tauri::async_runtime::spawn(async move { ctx.run_loop(jobs::OCR).await });
    }
    // Discord downloads in parallel; uploads one at a time to spare a slow connection.
    for (kind, lanes) in [(jobs::DOWNLOAD, 4), (jobs::DOWNLOAD_BIG, 1), (jobs::REFETCH, 3), (jobs::UPLOAD, 1)] {
        for _ in 0..lanes {
            let ctx = Ctx {
                app: app.clone(),
                lib: state.lib.clone(),
                ffmpeg: state.ffmpeg.clone(),
                notify: state.jobs_notify.clone(),
                ocr: state.ocr.clone(),
                discord: state.discord.clone(),
            };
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
}

impl Ctx {
    async fn run_loop(self, kind: &'static str) {
        loop {
            let claimed = jobs::claim(&self.lib.conn(), kind);
            match claimed {
                Ok(Some(job)) => self.handle(job).await,
                Ok(None) => self.wait_for_work(kind).await,
                Err(e) => {
                    tracing::error!("claiming {kind} job: {e:#}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    }

    async fn wait_for_work(&self, kind: &str) {
        let due = jobs::next_due_in(&self.lib.conn(), kind).ok().flatten().unwrap_or(2_000).clamp(50, 2_000);
        tokio::select! {
            _ = self.notify.notified() => {}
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
        let item = match self.lib.get_item(id) {
            Ok(i) => i,
            Err(_) => return Ok(()), // item was deleted
        };
        let (Some(hash), Some(media)) = (item.hash.clone(), item.summary.media_path.clone()) else { return Ok(()) };
        let kind = match item.summary.kind {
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
        let db = || -> anyhow::Result<()> {
            self.lib.mark_thumb(id, true)?;
            self.lib.set_media_info(id, dims(w), dims(h), duration)?;
            self.lib.set_phash(id, phash)?;
            Ok(())
        };
        db().map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        let _ = self.app.emit(
            "item-updated",
            ItemUpdated { id, thumb_path: Some(thumb.to_string_lossy().into_owned()) },
        );
        Ok(())
    }
}

impl Ctx {
    async fn ocr(&self, job: &Job) -> Result<(), Failure> {
        let Some(id) = job.item_id else { return Ok(()) };
        let Some(engine) = self.ocr.clone() else {
            return Err(Failure::Permanent { error: "no OCR engine available (add English in Windows language settings)".into() });
        };
        let item = match self.lib.get_item(id) {
            Ok(i) => i,
            Err(_) => return Ok(()),
        };
        let Some(media) = item.summary.media_path.clone() else { return Ok(()) };
        let kind = item.summary.kind;
        let ff = self.ffmpeg.clone();
        let tmp_dir = self.lib.storage.tmp_path("");
        let duration = item.summary.duration_ms;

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
        let _ = self.app.emit("item-updated", ItemUpdated { id, thumb_path: item.summary.thumb_path });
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
        if meme_discord::sync::download_ref(&self.lib, client.as_ref(), ref_id, force).await? == meme_discord::sync::Downloaded::Skipped {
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
            return Err(Failure::Retry { error: "Discord bot not connected".into(), after_ms: Some(5 * 60 * 1000) });
        };
        meme_discord::backup::refetch_item(&self.lib, &client, id).await?;
        self.notify.notify_waiters();
        Ok(())
    }

    async fn upload(&self, job: &Job) -> Result<(), Failure> {
        let Some(id) = job.item_id else { return Ok(()) };
        let Some(client) = self.discord.client() else {
            return Err(Failure::Retry { error: "Discord bot not connected".into(), after_ms: Some(5 * 60 * 1000) });
        };
        let limit = self.discord.upload_limit.load(std::sync::atomic::Ordering::Relaxed);
        let limit = if limit > 0 { limit } else { meme_discord::client::upload_limit(None) };
        meme_discord::sync::upload_item(&self.lib, &client, id, limit).await?;
        let _ = self.app.emit("library-changed", ());
        Ok(())
    }
}

fn max_attempts(kind: &str) -> i64 {
    match kind {
        jobs::THUMB | jobs::OCR => 3,
        _ => jobs::DEFAULT_MAX_ATTEMPTS,
    }
}
