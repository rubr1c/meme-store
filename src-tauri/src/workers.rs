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
            Kind::Audio => MediaKind::Audio,
            Kind::Text => return Ok(()),
        };
        if matches!(kind, MediaKind::Video | MediaKind::Audio) && self.ffmpeg.is_none() {
            return Err(Failure::Permanent { error: "ffmpeg not found; install it to get video thumbnails and to show sounds".into() });
        }
        let thumb = self.lib.storage.thumb_path(&hash);
        let ff = self.ffmpeg.clone();
        let thumb2 = thumb.clone();
        let res = tokio::task::spawn_blocking(move || -> anyhow::Result<(MediaKind, u32, u32, Option<i64>, Option<i64>)> {
            let media = std::path::PathBuf::from(media);
            let kind = match (kind, ff.as_ref()) {
                (MediaKind::Video, Some(ff)) if only_sound(ff, &media) => MediaKind::Audio,
                _ => kind,
            };
            let (w, h) = meme_media::make_thumbnail(ff.as_ref(), &media, kind, &thumb2)?;
            let duration = match (kind, ff.as_ref()) {
                (MediaKind::Video, Some(ff)) => meme_media::probe_video(ff, &media).ok().and_then(|i| i.duration_ms),
                (MediaKind::Audio, Some(ff)) => meme_media::sound::duration_ms(ff, &media),
                _ => None,
            };
            // A sound's thumbnail is a drawing of it, not a picture to find duplicates by.
            let phash = match kind {
                MediaKind::Audio => None,
                _ => Some(meme_media::perceptual_hash(&meme_media::open_image(&thumb2)?)),
            };
            Ok((kind, w, h, duration, phash))
        })
        .await
        .map_err(|e| Failure::Retry { error: e.to_string(), after_ms: None })?;

        let (found, w, h, duration, phash) = res.map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        if found == MediaKind::Audio && item.kind != Kind::Audio {
            self.lib.set_kind(id, Kind::Audio).map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        }
        let dims = |v: u32| if v > 0 { Some(v as i64) } else { None };
        let _ = thumb;
        self.lib
            .set_thumb_info(id, dims(w), dims(h), duration, phash)
            .map_err(|e| Failure::Retry { error: format!("{e:#}"), after_ms: None })?;
        emit_item_updated(&self.app, &self.lib, id);
        Ok(())
    }
}

/// An MP4 or WebM with no picture in it, only sound (a song page, a recording): a sound.
fn only_sound(ff: &Ffmpeg, media: &std::path::Path) -> bool {
    meme_media::probe_video(ff, media).is_ok_and(|i| i.width.is_none()) && meme_media::edit::has_audio(ff, media).unwrap_or(false)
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
        if kind == Kind::Audio {
            return Ok(()); // nothing to read on a sound
        }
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
                    let shown = UploadShown { id, name: shown_name.clone(), sent: p.sent.load(Relaxed), total, active: true, shrinking: false };
                    let _ = app.emit("upload-progress", shown);
                }
            }
        });
        let result = match self.copy_that_fits(id, limit, &name).await {
            Ok(copy) => meme_discord::sync::upload_item_with(&self.lib, &client, id, limit, copy.as_deref()).await,
            Err(f) => Err(f),
        };
        // Wait until the ticker has really stopped, so no late "99%" lands after the "done".
        ticker.abort();
        let _ = ticker.await;
        let _ = self.app.emit("upload-progress", UploadShown { id, name, sent: 0, total: 0, active: false, shrinking: false });
        result?;
        // Only this meme changed (it now has a Discord copy): update its tile, no reload.
        emit_item_updated(&self.app, &self.lib, id);
        Ok(())
    }

    /// For a meme over the upload limit: a smaller copy to send in its place (None: the file
    /// fits as it is). The library keeps the full file.
    async fn copy_that_fits(&self, id: i64, limit: i64, name: &str) -> Result<Option<std::path::PathBuf>, Failure> {
        let Ok(Some((path, _))) = self.lib.media_path(id) else { return Ok(None) };
        let size = std::fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(0);
        // Fits, or already on Discord (the upload then has nothing to do).
        if size <= limit || self.lib.get_item(id).map(|i| !i.discord.is_empty()).unwrap_or(true) {
            return Ok(None);
        }
        let too_big = meme_discord::sync::too_big(size, limit);
        if !meme_discord::sync::load_settings(&self.lib).map(|s| s.shrink_big).unwrap_or(true) {
            return Err(Failure::Permanent { error: format!("{too_big}. Smaller copies are switched off in the Discord settings") });
        }
        let _ = self.app.emit("upload-progress", UploadShown { id, name: name.to_string(), sent: 0, total: 0, active: true, shrinking: true });
        match crate::commands::small_copy(&self.lib, self.ffmpeg.clone(), id, limit as u64).await {
            Ok(copy) => Ok(Some(copy)),
            Err(e) => Err(Failure::Permanent { error: format!("{too_big} and a smaller copy couldn't be made: {e:#}") }),
        }
    }
}

#[derive(Clone, Serialize)]
struct UploadShown {
    id: i64,
    name: String,
    sent: u64,
    total: u64,
    active: bool,
    /// A smaller copy is being made first (the file is over the upload limit).
    shrinking: bool,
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

        // Only a part of the video was asked for ("From a link…" with a start or an end).
        let part = job.payload.get("clip").and_then(|c| {
            meme_fetch::Part::new(c.get("start_ms").and_then(|v| v.as_i64()), c.get("end_ms").and_then(|v| v.as_i64()))
        });

        let dir = self.lib.storage.tmp_path("");
        let fetched = match self.fetcher.fetch_part(&url, &dir, &format!("link{}", job.id), part).await {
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

        // A file that arrived whole (an X video, a direct link) is cut here.
        let fetched = match part {
            Some(p) if !fetched.clipped => {
                let ff = self.ffmpeg.clone();
                match tokio::task::spawn_blocking(move || cut_part(ff.as_ref(), fetched, p)).await {
                    Ok(Ok(f)) => f,
                    Ok(Err(e)) => {
                        let error = format!("{e:#}");
                        failed(&error);
                        return Err(Failure::Permanent { error });
                    }
                    Err(e) => return Err(Failure::Retry { error: e.to_string(), after_ms: None }),
                }
            }
            _ => fetched,
        };

        let lib = self.lib.clone();
        // The note says which part it is.
        let source = match part {
            Some(p) => format!("{url} ({})", p.label()),
            None => url.clone(),
        };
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

/// Keep only `part` of every video in `fetched` (pictures and GIFs are left alone). The cut
/// files replace the downloaded ones.
fn cut_part(ff: Option<&Ffmpeg>, mut fetched: meme_fetch::Fetched, part: meme_fetch::Part) -> anyhow::Result<meme_fetch::Fetched> {
    use anyhow::Context;
    let remove_all = |files: &[meme_fetch::FetchedFile]| {
        for f in files {
            let _ = std::fs::remove_file(&f.path);
        }
    };
    let mut cut_any = false;
    for i in 0..fetched.files.len() {
        let src = fetched.files[i].path.clone();
        if !matches!(meme_core::storage::detect_path(&src), Some((Kind::Video, _))) {
            continue;
        }
        let Some(ff) = ff else {
            remove_all(&fetched.files);
            anyhow::bail!("ffmpeg is needed to keep only a part of a video");
        };
        let dst = src.with_extension("cut.mp4");
        let edit = meme_media::edit::Edit { keep: vec![(part.start_ms, part.end_ms.unwrap_or(i64::MAX))], mute: false, crop: None, speed: 1.0, curve: vec![] };
        if let Err(e) = meme_media::edit::cut_video(ff, &src, &edit, &dst, |_| {}).with_context(|| format!("cutting out {}", part.label())) {
            let _ = std::fs::remove_file(&dst);
            remove_all(&fetched.files);
            return Err(e);
        }
        let _ = std::fs::remove_file(&src);
        let file = &mut fetched.files[i];
        file.name = std::path::Path::new(&file.name).with_extension("mp4").to_string_lossy().into_owned();
        file.path = dst;
        cut_any = true;
    }
    fetched.clipped = cut_any;
    Ok(fetched)
}

fn max_attempts(kind: &str) -> i64 {
    match kind {
        jobs::THUMB | jobs::OCR => 3,
        jobs::FETCH => 6,
        _ => jobs::DEFAULT_MAX_ATTEMPTS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real sound files of every usual kind are taken as sounds (and a video stays a video);
    /// an MP4 with only sound in it is found out by the thumbnail job.
    #[test]
    fn sound_files_are_recognised() {
        let Some(ff) = Ffmpeg::locate(None) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, args: &[&str]| {
            let path = dir.path().join(name);
            let made = std::process::Command::new(&ff.ffmpeg)
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=330:duration=1"])
                .args(args)
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success(), "{name}");
            path
        };
        for (name, args, ext) in [
            ("a.mp3", &[][..], "mp3"),
            ("low.mp3", &["-ar", "22050", "-b:a", "32k", "-id3v2_version", "0", "-write_xing", "0"][..], "mp3"),
            ("a.ogg", &["-c:a", "libvorbis"][..], "ogg"),
            ("a.opus", &["-c:a", "libopus"][..], "opus"),
            ("voice.ogg", &["-c:a", "libopus"][..], "opus"),
            ("a.wav", &[][..], "wav"),
            ("a.flac", &[][..], "flac"),
            ("a.m4a", &[][..], "m4a"),
            ("a.aac", &[][..], "aac"),
        ] {
            let path = make(name, args);
            let found = meme_core::storage::detect_path(&path);
            assert_eq!(found.map(|f| f.0), Some(Kind::Audio), "{name}: {found:?}");
            assert_eq!(found.unwrap().1, ext, "{name}");
            assert!(!only_sound(&ff, &path) || found.unwrap().0 == Kind::Audio);
        }
        // Sound alone in an MP4 looks like a video by its first bytes.
        let bare = make("song.mp4", &["-c:a", "aac", "-f", "mp4"]);
        assert_eq!(meme_core::storage::detect_path(&bare).map(|f| f.0), Some(Kind::Video));
        assert!(only_sound(&ff, &bare));
        let video = make("clip.mp4", &["-f", "lavfi", "-i", "testsrc=duration=1:size=160x120:rate=10", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]);
        assert!(!only_sound(&ff, &video));
    }

    /// A video that arrived whole (an X post, a direct link) is cut to the asked part; a
    /// picture beside it is left alone.
    #[test]
    fn cuts_a_whole_download_to_the_part() {
        let Some(ff) = Ffmpeg::locate(None) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("link1-1.part");
        let made = std::process::Command::new(&ff.ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=duration=6:size=320x240:rate=25", "-f", "lavfi", "-i", "sine=duration=6"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-f", "mp4", "-y"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let picture = dir.path().join("link1-2.part");
        std::fs::write(&picture, b"\x89PNG\r\n\x1a\n not really a picture").unwrap();

        let fetched = meme_fetch::Fetched {
            files: vec![
                meme_fetch::FetchedFile { path: video.clone(), name: "x_someone_1.mov".into() },
                meme_fetch::FetchedFile { path: picture.clone(), name: "x_someone_2.png".into() },
            ],
            ..Default::default()
        };
        let part = meme_fetch::Part::new(Some(1500), Some(4000)).unwrap();
        let out = cut_part(Some(&ff), fetched, part).unwrap();
        assert!(out.clipped);
        assert_eq!(out.files[0].name, "x_someone_1.mp4");
        assert!(!video.exists(), "the whole download is gone");
        let ms = meme_media::probe_video(&ff, &out.files[0].path).unwrap().duration_ms.unwrap();
        assert!((2300..=2700).contains(&ms), "2.5 s asked, got {ms} ms");
        assert_eq!(out.files[1].path, picture, "pictures are not touched");

        // To the end.
        let whole = dir.path().join("link2-1.part");
        std::fs::copy(&out.files[0].path, &whole).unwrap();
        let fetched = meme_fetch::Fetched { files: vec![meme_fetch::FetchedFile { path: whole, name: "clip.mp4".into() }], ..Default::default() };
        let out = cut_part(Some(&ff), fetched, meme_fetch::Part::new(Some(1000), None).unwrap()).unwrap();
        let ms = meme_media::probe_video(&ff, &out.files[0].path).unwrap().duration_ms.unwrap();
        assert!((1300..=1700).contains(&ms), "1.5 s left, got {ms} ms");

        // Without ffmpeg nothing half-done is left behind.
        let lone = dir.path().join("link3-1.part");
        std::fs::copy(&out.files[0].path, &lone).unwrap();
        let fetched = meme_fetch::Fetched { files: vec![meme_fetch::FetchedFile { path: lone.clone(), name: "clip.mp4".into() }], ..Default::default() };
        assert!(cut_part(None, fetched, part).is_err());
        assert!(!lone.exists());
    }
}
