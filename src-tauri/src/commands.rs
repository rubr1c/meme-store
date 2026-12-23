use crate::state::{AppState, CmdError, CmdResult, ImportProgress};
use crate::{clipboard, import};
use meme_core::jobs::{self, FailedJob, KindStats};
use meme_core::library::SearchResult;
use meme_core::search::SearchRequest;
use meme_core::*;
use serde::Serialize;
use tauri::{AppHandle, State};

#[derive(Serialize)]
pub struct LibraryInfo {
    root: String,
    stats: LibraryStats,
    ffmpeg: bool,
    ocr: Option<String>,
}

#[tauri::command]
pub async fn library_info(state: State<'_, AppState>) -> CmdResult<LibraryInfo> {
    Ok(LibraryInfo {
        root: state.lib.root().to_string_lossy().into_owned(),
        stats: state.lib.stats()?,
        ffmpeg: state.ffmpeg.is_some(),
        ocr: state.ocr.as_ref().map(|e| e.name().to_string()),
    })
}

/// The memes that show what the words say and pass the request's filters (picture search).
async fn by_look(state: &AppState, req: &SearchRequest, words: String, sure: bool) -> CmdResult<SearchResult> {
    let v = state.vision.clone();
    let ranked = tokio::task::spawn_blocking(move || v.by_words(&words, sure)).await.map_err(|e| CmdError(e.to_string()))??;
    Ok(state.lib.search_ranked(req, &ranked)?)
}

#[tauri::command]
pub async fn search(state: State<'_, AppState>, req: SearchRequest) -> CmdResult<SearchResult> {
    let vision = state.vision.clone();
    // "More like this": the memes that look like one meme.
    if let Some(id) = req.like {
        let hash = state.lib.hash_of(id)?.ok_or_else(|| anyhow::anyhow!("this meme has no picture"))?;
        let ranked = tokio::task::spawn_blocking(move || vision.like(&hash)).await.map_err(|e| CmdError(e.to_string()))??;
        return Ok(state.lib.search_ranked(&req, &ranked)?);
    }
    let words = meme_core::search::plain_words(&req.query);
    if req.look && !words.is_empty() && vision.ready() {
        return by_look(&state, &req, words, false).await;
    }
    let mut found = state.lib.search(&req)?;
    // The quick picker: after the memes with those words, the ones that show them.
    let wanted = req.limit.unwrap_or(200).max(1) as usize;
    if req.fill && found.total > 0 && found.items.len() < wanted && req.offset == 0 && !words.is_empty() && vision.ready() {
        if let Ok(more) = by_look(&state, &req, words, true).await {
            for i in more.items {
                if found.items.len() >= wanted {
                    break;
                }
                if !found.items.iter().any(|f| f.id == i.id) {
                    found.items.push(i);
                    found.total += 1;
                }
            }
        }
        return Ok(found);
    }
    // No meme has those words on it: show the ones that look like it instead.
    if found.total == 0 && req.offset == 0 && !words.is_empty() && vision.ready() {
        match by_look(&state, &req, words, true).await {
            Ok(r) if r.total > 0 => return Ok(r),
            Ok(_) => {}
            Err(e) => tracing::warn!("picture search: {}", e.0),
        }
    }
    Ok(found)
}

#[tauri::command]
pub async fn get_item(state: State<'_, AppState>, id: i64) -> CmdResult<ItemDetail> {
    Ok(state.lib.get_item(id)?)
}

#[tauri::command]
pub async fn update_item(state: State<'_, AppState>, id: i64, patch: ItemPatch) -> CmdResult<()> {
    Ok(state.lib.update_item(id, &patch)?)
}

#[tauri::command]
pub async fn set_favorite(state: State<'_, AppState>, ids: Vec<i64>, favorite: bool) -> CmdResult<()> {
    Ok(state.lib.set_favorite(&ids, favorite)?)
}

/// Pin memes to the top of the quick picker, or take them off it.
#[tauri::command]
pub async fn set_pinned(state: State<'_, AppState>, ids: Vec<i64>, pinned: bool) -> CmdResult<()> {
    Ok(state.lib.set_pinned(&ids, pinned)?)
}

#[tauri::command]
pub async fn add_tags(state: State<'_, AppState>, ids: Vec<i64>, tags: Vec<String>) -> CmdResult<()> {
    Ok(state.lib.add_tags(&ids, &tags, "manual")?)
}

#[tauri::command]
pub async fn remove_tags(state: State<'_, AppState>, ids: Vec<i64>, tags: Vec<String>) -> CmdResult<()> {
    Ok(state.lib.remove_tags(&ids, &tags)?)
}

/// Move memes out of `from_folder_id` (every folder when None) into `folder_id` (None = out).
#[tauri::command]
pub async fn move_items(state: State<'_, AppState>, ids: Vec<i64>, from_folder_id: Option<i64>, folder_id: Option<i64>) -> CmdResult<()> {
    Ok(state.lib.move_items(&ids, from_folder_id, folder_id)?)
}

#[tauri::command]
pub async fn add_to_folders(state: State<'_, AppState>, ids: Vec<i64>, folder_ids: Vec<i64>) -> CmdResult<()> {
    Ok(state.lib.add_to_folders(&ids, &folder_ids)?)
}

#[tauri::command]
pub async fn remove_from_folders(state: State<'_, AppState>, ids: Vec<i64>, folder_ids: Vec<i64>) -> CmdResult<()> {
    Ok(state.lib.remove_from_folders(&ids, &folder_ids)?)
}

#[tauri::command]
pub async fn item_memberships(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<Vec<(i64, i64)>> {
    Ok(state.lib.memberships(&ids)?)
}

#[tauri::command]
pub async fn set_memberships(state: State<'_, AppState>, ids: Vec<i64>, pairs: Vec<(i64, i64)>) -> CmdResult<()> {
    Ok(state.lib.set_memberships(&ids, &pairs)?)
}

#[tauri::command]
pub async fn folder_counts_for(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<Vec<(i64, i64)>> {
    Ok(state.lib.folder_counts_for(&ids)?)
}

/// Delete for good (from the trash).
#[tauri::command]
pub async fn delete_items(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<usize> {
    Ok(state.lib.delete_items(&ids)?)
}

/// Move to the trash (restorable for 30 days).
#[tauri::command]
pub async fn trash_items(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<usize> {
    Ok(state.lib.trash_items(&ids)?)
}

#[tauri::command]
pub async fn restore_items(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<usize> {
    let n = state.lib.restore_items(&ids)?;
    // A meme trashed before it reached the vault still needs uploading.
    crate::discord::queue_uploads_if_on(&state.lib);
    state.jobs_notify.notify_waiters();
    Ok(n)
}

/// Delete everything in the trash for good; returns how many.
#[tauri::command]
pub async fn empty_trash(state: State<'_, AppState>) -> CmdResult<usize> {
    let ids = state.lib.trashed_ids(None)?;
    Ok(state.lib.delete_items(&ids)?)
}

#[tauri::command]
pub async fn create_text_item(
    state: State<'_, AppState>,
    title: String,
    body: String,
    folder_id: Option<i64>,
    tags: Vec<String>,
) -> CmdResult<i64> {
    Ok(state.lib.add_text(&title, &body, folder_id, &tags)?)
}

// ------------------------------------------------------------------ folders

#[tauri::command]
pub async fn list_folders(state: State<'_, AppState>) -> CmdResult<Vec<Folder>> {
    Ok(state.lib.list_folders()?)
}

#[tauri::command]
pub async fn create_folder(state: State<'_, AppState>, name: String, parent_id: Option<i64>) -> CmdResult<i64> {
    Ok(state.lib.create_folder(&name, parent_id)?)
}

#[tauri::command]
pub async fn rename_folder(state: State<'_, AppState>, id: i64, name: String) -> CmdResult<()> {
    Ok(state.lib.rename_folder(id, &name)?)
}

#[tauri::command]
pub async fn move_folder(state: State<'_, AppState>, id: i64, parent_id: Option<i64>) -> CmdResult<()> {
    Ok(state.lib.move_folder(id, parent_id)?)
}

#[tauri::command]
pub async fn delete_folder(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    Ok(state.lib.delete_folder(id)?)
}

// ------------------------------------------------------------------ tags & saved searches

#[tauri::command]
pub async fn list_tags(state: State<'_, AppState>) -> CmdResult<Vec<TagCount>> {
    Ok(state.lib.list_tags()?)
}

#[tauri::command]
pub async fn rename_tag(state: State<'_, AppState>, id: i64, name: String) -> CmdResult<()> {
    Ok(state.lib.rename_tag(id, &name)?)
}

#[tauri::command]
pub async fn delete_tag(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    Ok(state.lib.delete_tag(id)?)
}

#[tauri::command]
pub async fn list_saved_searches(state: State<'_, AppState>) -> CmdResult<Vec<SavedSearch>> {
    Ok(state.lib.list_saved_searches()?)
}

#[tauri::command]
pub async fn save_search(state: State<'_, AppState>, name: String, query: String) -> CmdResult<i64> {
    Ok(state.lib.save_search(&name, &query)?)
}

#[tauri::command]
pub async fn delete_saved_search(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    Ok(state.lib.delete_saved_search(id)?)
}

/// Queue text recognition again (e.g. after editing, or for items scanned by an older engine).
#[tauri::command]
pub async fn rescan_text(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<usize> {
    {
        let conn = state.lib.conn();
        for id in &ids {
            jobs::enqueue(&conn, jobs::OCR, Some(*id), serde_json::Value::Null)?;
        }
    }
    state.jobs_notify.notify_waiters();
    Ok(ids.len())
}

/// Save hand-corrected text-in-image.
#[tauri::command]
pub async fn set_ocr_text(state: State<'_, AppState>, id: i64, text: String) -> CmdResult<()> {
    Ok(state.lib.set_ocr(id, &text, "manual", None)?)
}

// ------------------------------------------------------------------ jobs

#[tauri::command]
pub async fn job_stats(state: State<'_, AppState>) -> CmdResult<Vec<KindStats>> {
    Ok(jobs::stats(&state.lib.read())?)
}

#[tauri::command]
pub async fn failed_jobs(state: State<'_, AppState>) -> CmdResult<Vec<FailedJob>> {
    Ok(jobs::failed(&state.lib.read(), 500)?)
}

#[tauri::command]
pub async fn retry_failed_jobs(state: State<'_, AppState>, kind: Option<String>) -> CmdResult<usize> {
    let n = jobs::retry_failed(&state.lib.conn(), kind.as_deref())?;
    state.jobs_notify.notify_waiters();
    Ok(n)
}

#[tauri::command]
pub async fn clear_failed_jobs(state: State<'_, AppState>, kind: Option<String>) -> CmdResult<usize> {
    Ok(jobs::clear_failed(&state.lib.conn(), kind.as_deref())?)
}

// ------------------------------------------------------------------ import

#[tauri::command]
pub async fn import_paths(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
    folder_id: Option<i64>,
    tags: Vec<String>,
) -> CmdResult<()> {
    start_import(app, &state, paths, folder_id, tags)
}

fn start_import(app: AppHandle, state: &AppState, paths: Vec<String>, folder_id: Option<i64>, tags: Vec<String>) -> CmdResult<()> {
    {
        let mut p = state.import.lock().unwrap();
        if p.running {
            return Err(CmdError("an import is already running".into()));
        }
        *p = ImportProgress { running: true, ..Default::default() };
    }
    import::spawn(app, state, paths, folder_id, tags);
    Ok(())
}

// ------------------------------------------------------------------ links & paste

/// Queue a download for every link in `text` (X posts, picture/video links, video sites).
/// Returns how many were queued; links already downloading are skipped.
#[tauri::command]
pub async fn import_links(
    state: State<'_, AppState>,
    text: String,
    folder_id: Option<i64>,
    tags: Vec<String>,
    clip: Option<LinkClip>,
) -> CmdResult<usize> {
    let links = meme_fetch::find_links(&text);
    if links.is_empty() {
        return Err(CmdError("no link found: paste a link like https://x.com/someone/status/123".into()));
    }
    let part = match clip {
        Some(c) => {
            if c.end_ms.is_some_and(|e| e <= c.start_ms.unwrap_or(0)) {
                return Err(CmdError("the end has to be after the start".into()));
            }
            meme_fetch::Part::new(c.start_ms, c.end_ms)
        }
        None => None,
    };
    if part.is_some() && state.ffmpeg.is_none() {
        return Err(CmdError("ffmpeg is needed to download only a part of a video".into()));
    }
    queue_links_part(&state, &links, folder_id, &tags, part)
}

/// The part of the video to keep, from "From a link…" (either end may be left open).
#[derive(serde::Deserialize)]
pub struct LinkClip {
    start_ms: Option<i64>,
    end_ms: Option<i64>,
}

fn queue_links(state: &AppState, links: &[String], folder_id: Option<i64>, tags: &[String]) -> CmdResult<usize> {
    queue_links_part(state, links, folder_id, tags, None)
}

fn queue_links_part(state: &AppState, links: &[String], folder_id: Option<i64>, tags: &[String], part: Option<meme_fetch::Part>) -> CmdResult<usize> {
    let mut n = 0;
    {
        let conn = state.lib.conn();
        for url in links {
            if jobs::has_pending_url(&conn, jobs::FETCH, url)? {
                continue;
            }
            let mut payload = serde_json::json!({ "url": url, "folder_id": folder_id, "tags": tags });
            if let Some(p) = part {
                payload["clip"] = serde_json::json!({ "start_ms": p.start_ms, "end_ms": p.end_ms });
            }
            jobs::enqueue(&conn, jobs::FETCH, None, payload)?;
            n += 1;
        }
    }
    state.jobs_notify.notify_waiters();
    Ok(n)
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PasteResult {
    /// Copied files are being imported (progress comes as import-progress events).
    Files { count: usize },
    /// Links queued for download (0 when they were already downloading).
    Links { count: usize },
    Image { id: i64, added: bool },
    /// Plain text: the UI offers to save it as a text meme.
    Text { text: String },
    Nothing,
}

/// Ctrl+V in the app: import whatever is on the clipboard into the folder being viewed.
#[tauri::command]
pub async fn paste_import(app: AppHandle, state: State<'_, AppState>, folder_id: Option<i64>) -> CmdResult<PasteResult> {
    let clip = tokio::task::spawn_blocking(clipboard::read).await.map_err(|e| CmdError(e.to_string()))??;
    match clip {
        clipboard::Clip::Files(paths) => {
            let count = paths.len();
            start_import(app, &state, paths, folder_id, vec![])?;
            Ok(PasteResult::Files { count })
        }
        clipboard::Clip::Links(text) => {
            let count = queue_links(&state, &meme_fetch::find_links(&text), folder_id, &[])?;
            Ok(PasteResult::Links { count })
        }
        clipboard::Clip::Image { width, height, mut rgba } => {
            let lib = state.lib.clone();
            let out = tokio::task::spawn_blocking(move || -> anyhow::Result<library::AddOutcome> {
                // Some apps put pictures on the clipboard with every pixel's alpha at 0.
                if rgba.chunks_exact(4).all(|p| p[3] == 0) {
                    rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
                }
                let img = image::RgbaImage::from_raw(width, height, rgba).ok_or_else(|| anyhow::anyhow!("the copied picture is damaged"))?;
                let stamp = now_ms();
                let tmp = lib.storage.tmp_path(&format!("paste-{stamp}.png"));
                if let Some(dir) = tmp.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                img.save_with_format(&tmp, image::ImageFormat::Png)?;
                let stored = lib.storage.ingest_tmp(&tmp)?;
                lib.register_stored(
                    &stored,
                    &library::AddOptions { folder_id, source_name: Some(format!("pasted_{stamp}.png")), ..Default::default() },
                )
            })
            .await
            .map_err(|e| CmdError(e.to_string()))??;
            if out.created {
                crate::discord::queue_uploads_if_on(&state.lib);
            }
            state.jobs_notify.notify_waiters();
            Ok(PasteResult::Image { id: out.item_id, added: out.created })
        }
        clipboard::Clip::Text(text) => Ok(PasteResult::Text { text }),
        clipboard::Clip::Empty => Ok(PasteResult::Nothing),
    }
}

#[tauri::command]
pub async fn import_status(state: State<'_, AppState>) -> CmdResult<ImportProgress> {
    Ok(state.import.lock().unwrap().clone())
}

// ------------------------------------------------------------------ clipboard & shell

/// A sound under its own name (`vine boom.mp3`), for pasting: chat apps show a sound by its
/// file name, and the library's own files are named by their hash. Linked (or copied, sounds
/// are small) into `cache/sounds`, which is cleaned like the other caches.
pub fn named_sound(lib: &meme_core::Library, id: i64) -> CmdResult<std::path::PathBuf> {
    let item = lib.get_item(id)?;
    let (path, _) = lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    let name = if item.summary.title.trim().is_empty() { item.summary.source_name.clone() } else { item.summary.title.clone() };
    let stem: String = std::path::Path::new(&name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .take(80)
        .collect();
    let stem = stem.trim().trim_end_matches('.');
    let hash = item.hash.clone().unwrap_or_default();
    let dir = lib.storage.root().join("cache").join("sounds").join(&hash[..hash.len().min(16)]);
    let dst = dir.join(format!("{}.{}", if stem.is_empty() { "sound" } else { stem }, item.summary.ext));
    if !dst.is_file() {
        // An older copy under another name (the title changed) goes.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        if std::fs::hard_link(&path, &dst).is_err() {
            std::fs::copy(&path, &dst)?;
        }
    }
    Ok(dst)
}

fn file_paths(state: &AppState, ids: &[i64]) -> CmdResult<Vec<std::path::PathBuf>> {
    let mut out = Vec::new();
    for id in ids {
        match state.lib.media_path(*id)? {
            Some((_, Kind::Audio)) => out.push(named_sound(&state.lib, *id)?),
            Some((p, _)) => out.push(p),
            None => {}
        }
    }
    if out.is_empty() {
        return Err(CmdError("nothing to copy (text memes have no file)".into()));
    }
    Ok(out)
}

/// Put the files on the clipboard; Ctrl+V in Discord/Explorer attaches the real files.
#[tauri::command]
pub async fn copy_files(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<usize> {
    let paths = file_paths(&state, &ids)?;
    clipboard::set_files(&paths)?;
    let _ = state.lib.mark_used(&ids);
    Ok(paths.len())
}

/// Put the picture itself on the clipboard (first frame for GIFs, thumbnail frame for videos).
#[tauri::command]
pub async fn copy_image(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let item = state.lib.get_item(id)?;
    let path = match item.summary.kind {
        Kind::Video => item.summary.thumb_path.clone(),
        Kind::Text | Kind::Audio => None,
        _ => item.summary.media_path.clone(),
    }
    .ok_or_else(|| CmdError(if item.summary.kind == Kind::Audio { "a sound has no picture to copy" } else { "no image to copy" }.into()))?;
    tokio::task::spawn_blocking(move || clipboard::set_image(std::path::Path::new(&path)))
        .await
        .map_err(|e| CmdError(e.to_string()))??;
    let _ = state.lib.mark_used(&[id]);
    Ok(())
}

/// Note memes as used (e.g. a text meme copied from the app), for "Recent".
#[tauri::command]
pub async fn mark_used(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<()> {
    state.lib.mark_used(&ids)?;
    Ok(())
}

/// Groups of memes that look like the same meme, newest first.
#[tauri::command]
pub async fn duplicate_groups(state: State<'_, AppState>) -> CmdResult<Vec<Vec<i64>>> {
    let lib = state.lib.clone();
    Ok(tokio::task::spawn_blocking(move || lib.duplicate_groups()).await.map_err(|e| CmdError(e.to_string()))??)
}

#[tauri::command]
pub async fn mark_not_duplicates(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<()> {
    state.lib.mark_not_duplicates(&ids)?;
    Ok(())
}

/// Keep one meme of a duplicate group; the others hand over their folders, tags and Discord
/// copies, then are deleted.
#[tauri::command]
pub async fn merge_duplicates(state: State<'_, AppState>, keep: i64, others: Vec<i64>) -> CmdResult<()> {
    state.lib.merge_duplicates(keep, &others)?;
    Ok(())
}

/// Tags on any of these memes, with how many of them have each (for the tag editor).
#[tauri::command]
pub async fn tags_for(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<Vec<(String, i64)>> {
    Ok(state.lib.tags_for(&ids)?)
}

/// Copy one frame of a video (where it is paused in the viewer) as a picture.
#[tauri::command]
pub async fn copy_video_frame(state: State<'_, AppState>, id: i64, at_ms: i64) -> CmdResult<()> {
    let ff = state.ffmpeg.clone().ok_or_else(|| CmdError("ffmpeg isn't installed, so frames can't be copied".into()))?;
    let (src, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme has no file".into()))?;
    if kind != Kind::Video {
        return Err(CmdError("not a video".into()));
    }
    let tmp = state.lib.storage.tmp_path(&format!("frame-{id}-{}.png", now_ms()));
    let tmp2 = tmp.clone();
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        meme_media::video_frame(&ff, &src, at_ms.max(0), &tmp2, None)?;
        clipboard::set_image(&tmp2)
    })
    .await
    .map_err(|e| CmdError(e.to_string()))?;
    let _ = std::fs::remove_file(&tmp);
    res?;
    let _ = state.lib.mark_used(&[id]);
    Ok(())
}

#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub async fn open_library_folder(state: State<'_, AppState>) -> CmdResult<()> {
    #[cfg(windows)]
    std::process::Command::new("explorer").arg(state.lib.root()).spawn()?;
    #[cfg(not(windows))]
    let _ = state;
    Ok(())
}

#[tauri::command]
pub async fn copy_text(text: String) -> CmdResult<()> {
    clipboard::set_text(&text)?;
    Ok(())
}

#[tauri::command]
pub async fn reveal_item(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let paths = file_paths(&state, &[id])?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", paths[0].display()))
            .spawn()?;
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
    }
    Ok(())
}

#[tauri::command]
pub async fn open_item(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let paths = file_paths(&state, &[id])?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .raw_arg(format!("/C start \"\" \"{}\"", paths[0].display()))
            .creation_flags(0x0800_0000)
            .spawn()?;
    }
    #[cfg(not(windows))]
    {
        let _ = paths;
    }
    Ok(())
}

/// Open an https link (e.g. the bot invite page) in the default browser.
#[tauri::command]
pub async fn open_url(url: String) -> CmdResult<()> {
    if !url.starts_with("https://") || url.contains('"') {
        return Err(CmdError("only https links can be opened".into()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .creation_flags(0x0800_0000)
            .spawn()?;
    }
    Ok(())
}

// ------------------------------------------------------------------ copy for Discord

const KEY_DISCORD_COPY_MB: &str = "discord_copy_mb";
const DEFAULT_DISCORD_COPY_MB: u64 = 10;

pub(crate) fn discord_copy_mb(lib: &Library) -> u64 {
    lib.get_setting(KEY_DISCORD_COPY_MB)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|m| (1..=500).contains(m))
        .unwrap_or(DEFAULT_DISCORD_COPY_MB)
}

#[derive(Serialize)]
pub struct DiscordCopy {
    /// A smaller copy was made (the original was over the limit).
    pub shrunk: bool,
    pub size: u64,
    pub original: u64,
    pub limit_mb: u64,
}

/// A copy of a meme's file that is at most `limit` bytes (see `meme_media::shrink`), made once
/// and kept in `cache/discord`. Used by "Copy for Discord" and by vault uploads of memes over
/// the upload limit.
pub async fn small_copy(lib: &meme_core::Library, ffmpeg: Option<meme_media::Ffmpeg>, id: i64, limit: u64) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context;
    let item = lib.get_item(id)?;
    let (path, kind) = lib.media_path(id)?.context("this meme's file is missing")?;
    let media_kind = match kind {
        Kind::Video => meme_media::MediaKind::Video,
        Kind::Gif => meme_media::MediaKind::Gif,
        Kind::Image => meme_media::MediaKind::Image,
        Kind::Audio => meme_media::MediaKind::Audio,
        Kind::Text => anyhow::bail!("text memes have no file"),
    };
    let limit_mb = limit / 1_048_576;
    let hash = item.hash.clone().unwrap_or_default();
    let dir = lib.storage.root().join("cache").join("discord").join(format!("{}-{limit_mb}mb", &hash[..hash.len().min(16)]));
    // A copy made before is reused.
    let cached = std::fs::read_dir(&dir).ok().and_then(|rd| {
        rd.flatten().map(|e| e.path()).find(|p| p.is_file() && std::fs::metadata(p).map(|m| m.len() > 0 && m.len() <= limit).unwrap_or(false))
    });
    if let Some(p) = cached {
        return Ok(p);
    }
    let name = if item.summary.title.trim().is_empty() { item.summary.source_name.clone() } else { item.summary.title.clone() };
    let stem: String = std::path::Path::new(&name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' })
        .take(60)
        .collect();
    let stem = if stem.trim().is_empty() { "meme".to_string() } else { stem.trim().to_string() };
    tokio::task::spawn_blocking(move || {
        // Made in a folder of its own and moved in when finished, so a copy cut short (the
        // app closed mid-way) is never taken for a finished one.
        let work = dir.join("work");
        let _ = std::fs::remove_dir_all(&work);
        let made = meme_media::shrink::shrink_to_fit(ffmpeg.as_ref(), &path, media_kind, limit, &work, &stem);
        let out = made.and_then(|made| {
            let dst = dir.join(made.file_name().context("no file name")?);
            std::fs::rename(&made, &dst)?;
            Ok(dst)
        });
        let _ = std::fs::remove_dir_all(&work);
        out
    })
    .await?
}

/// Copy a meme so it fits Discord's upload limit (10 MB without Nitro, changeable): the file
/// itself when it fits, else a shrunk copy (made once, then kept in `cache/discord`).
#[tauri::command]
pub async fn copy_for_discord(state: State<'_, AppState>, id: i64) -> CmdResult<DiscordCopy> {
    let limit_mb = discord_copy_mb(&state.lib);
    let limit = limit_mb * 1_048_576;
    let (path, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    let original = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if original <= limit {
        clipboard::set_files(&[path])?;
        state.lib.mark_used(&[id])?;
        return Ok(DiscordCopy { shrunk: false, size: original, original, limit_mb });
    }
    if kind == Kind::Text {
        return Err(CmdError("text memes have no file".into()));
    }
    let out = small_copy(&state.lib, state.ffmpeg.clone(), id, limit).await.map_err(|e| CmdError(format!("{e:#}")))?;
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    clipboard::set_files(&[out])?;
    state.lib.mark_used(&[id])?;
    Ok(DiscordCopy { shrunk: true, size, original, limit_mb })
}

#[tauri::command]
pub async fn discord_copy_limit(state: State<'_, AppState>) -> CmdResult<u64> {
    Ok(discord_copy_mb(&state.lib))
}

#[tauri::command]
pub async fn set_discord_copy_limit(state: State<'_, AppState>, mb: u64) -> CmdResult<u64> {
    let mb = mb.clamp(1, 500);
    state.lib.set_setting(KEY_DISCORD_COPY_MB, &mb.to_string())?;
    Ok(mb)
}

// ------------------------------------------------------------------ video editing

#[derive(Serialize)]
pub struct EditResult {
    /// The edited meme.
    pub id: i64,
    /// The original went to the trash (restore it to undo).
    pub replaced: bool,
}

/// What the editor plays for a GIF: the same thing as an MP4, so it can be paused and searched.
#[tauri::command]
pub async fn edit_source(state: State<'_, AppState>, id: i64) -> CmdResult<String> {
    Ok(crate::gifs::meme_as_mp4(&state, id).await?.to_string_lossy().into_owned())
}

/// The editor's effects, on top of the cuts.
#[derive(Debug, Default, serde::Deserialize)]
pub struct Fx {
    /// Freeze frames: `holds[i]` > 0 makes clip `i` the picture at its start, held that many ms.
    #[serde(default)]
    holds: Vec<i64>,
    /// 0 = as it plays, 1 = backwards, 2 = there and back.
    #[serde(default)]
    reverse: u8,
    /// Deep-fry and bass boost, 0..=1.
    #[serde(default)]
    fry: f64,
    #[serde(default)]
    bass: f64,
    zoom: Option<ZoomIn>,
    music: Option<MusicIn>,
    /// Save a video as a GIF.
    #[serde(default)]
    as_gif: bool,
}

#[derive(Debug, serde::Deserialize)]
struct ZoomIn {
    x: f64,
    y: f64,
    scale: f64,
    from_ms: i64,
    to_ms: i64,
}

/// A sound from the library (or a video, for its sound) laid over the edit.
#[derive(Debug, serde::Deserialize)]
struct MusicIn {
    id: i64,
    volume: f64,
    at_ms: i64,
}

/// A GIF made from a video in the editor: this wide at most, this many pictures a second.
const EDIT_GIF: (u32, u32) = (480, 20);

/// Cut a video or GIF meme down to the `keep` parts (ms), at one `speed` or along a `curve` of
/// (ms in the original, speed) points, with the effects in `fx`, and save it as a new meme with
/// the original's folders and tags. With `replace` the original goes to the trash. The new file
/// uploads to the vault like any new meme. A video can be saved as a GIF (`fx.as_gif`); a GIF
/// that gets a sound becomes a video. Emits `edit-progress` {id, progress} while it works.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn edit_video(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    keep: Vec<(i64, i64)>,
    mute: bool,
    crop: Option<[u32; 4]>,
    speed: Option<f64>,
    curve: Option<Vec<(i64, f64)>>,
    fx: Option<Fx>,
    replace: bool,
) -> CmdResult<EditResult> {
    use meme_media::edit::{Crop, Edit, Music, Reverse, Zoom};
    use tauri::Emitter;
    let fx = fx.unwrap_or_default();
    let (path, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    if !matches!(kind, Kind::Video | Kind::Gif) {
        return Err(CmdError("only videos and GIFs can be edited".into()));
    }
    let gif = kind == Kind::Gif;
    let to_gif = gif || fx.as_gif;
    // A GIF has no sound, so nothing is laid over one that stays a GIF... unless it is a GIF
    // that gets a sound: that one becomes a video.
    let music = match fx.music {
        Some(m) if !fx.as_gif => {
            let (path, kind) = state.lib.media_path(m.id)?.ok_or_else(|| CmdError("that sound's file is missing".into()))?;
            if !matches!(kind, Kind::Audio | Kind::Video) {
                return Err(CmdError("only a sound or a video's sound can be added".into()));
            }
            Some(Music { path, volume: m.volume, at_ms: m.at_ms })
        }
        _ => None,
    };
    let ext = if to_gif && music.is_none() { "gif" } else { "mp4" };
    let edit = Edit {
        keep,
        holds: fx.holds,
        mute: mute || ext == "gif",
        crop: crop.map(|[x, y, w, h]| Crop { x, y, w, h }),
        speed: speed.unwrap_or(1.0),
        curve: curve.unwrap_or_default(),
        reverse: match fx.reverse {
            1 => Reverse::Back,
            2 => Reverse::ThereAndBack,
            _ => Reverse::No,
        },
        fry: fx.fry,
        bass: if ext == "gif" { 0.0 } else { fx.bass },
        zoom: fx.zoom.map(|z| Zoom { x: z.x, y: z.y, scale: z.scale, from_ms: z.from_ms, to_ms: z.to_ms }),
        music,
    };
    // A GIF is cut from its own pictures, which keeps its colours exact. Zoom, deep-fry and a
    // sound need ffmpeg: those work on the GIF as a video.
    let own_frames = gif && edit.fry <= 0.001 && edit.zoom.is_none_or(|z| z.scale <= 1.001) && edit.music.is_none();
    let src = if gif && !own_frames { crate::gifs::meme_as_mp4(&state, id).await? } else { path };
    let ff = state.ffmpeg.clone();
    let item = state.lib.get_item(id)?;
    let tmp = state.lib.storage.tmp_path(&format!("edit-{id}-{}.{ext}", now_ms()));
    let emit = app.clone();
    let out = tmp.clone();
    let rendered = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let mut last = -1.0f32;
        let mut tell = |p: f32| {
            if p - last >= 0.02 || p >= 1.0 {
                last = p;
                let _ = emit.emit("edit-progress", serde_json::json!({ "id": id, "progress": p }));
            }
        };
        if own_frames {
            return meme_media::gifedit::cut_gif(&src, &edit, &out, tell);
        }
        let ff = ff.ok_or_else(|| anyhow::anyhow!("ffmpeg is needed to edit videos"))?;
        if ext == "mp4" {
            return meme_media::edit::cut_video(&ff, &src, &edit, &out, tell);
        }
        // The edit as a video first, then that as a GIF.
        let video = out.with_extension("video.mp4");
        let made = (|| {
            meme_media::edit::cut_video(&ff, &src, &edit, &video, |p| tell(p * 0.7))?;
            let ms = meme_media::probe_video(&ff, &video)?.duration_ms.unwrap_or(0);
            if ms > meme_media::gifmp4::GIF_MAX_MS {
                anyhow::bail!("That would be a GIF of {}:{:02}, and a GIF can be 1 minute at most. Keep less of it.", ms / 60_000, ms / 1000 % 60);
            }
            // A GIF stays as big as it was; a video becomes a GIF of a size chats can take.
            let (width, fps) = if gif { (4096, 25) } else { EDIT_GIF };
            meme_media::gifmp4::video_to_gif(&ff, &video, &out, width, fps, || tell(0.85))?;
            tell(1.0);
            Ok(())
        })();
        let _ = std::fs::remove_file(&video);
        made
    })
    .await
    .map_err(|e| CmdError(e.to_string()))?;
    if let Err(e) = rendered {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let id = add_made(&state, &item, &tmp, "edited", ext, replace)?;
    Ok(EditResult { id, replaced: replace })
}

/// Add a file made from a meme as a new meme, with the original's folders, tags and so on.
/// `what` goes in its name: "cat (edited).mp4".
fn add_made(state: &AppState, item: &meme_core::models::ItemDetail, tmp: &std::path::Path, what: &str, ext: &str, replace: bool) -> CmdResult<i64> {
    let stored = state.lib.storage.ingest_tmp(tmp)?;
    let base = if item.summary.source_name.trim().is_empty() { item.summary.title.clone() } else { item.summary.source_name.clone() };
    let stem = std::path::Path::new(&base).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mark = format!(" ({what})");
    let stem = stem.trim_end_matches(mark.as_str()).trim();
    let name = format!("{}{mark}.{ext}", if stem.is_empty() { "meme" } else { stem });
    let added = state.lib.register_stored(&stored, &meme_core::library::AddOptions { source_name: Some(name), ..Default::default() })?;
    state.lib.adopt_details(item.summary.id, added.item_id, replace)?;
    crate::discord::queue_uploads_if_on(&state.lib);
    state.jobs_notify.notify_waiters();
    Ok(added.item_id)
}

/// Put text on a meme and save it as a new one. `overlay` is the text as the editor drew it: a
/// see-through PNG (base64) of `w` × `h + bar`, where `w` × `h` is the meme's size in the result
/// and `bar` the height of the caption bar above it. Emits `edit-progress` like `edit_video`.
#[tauri::command]
pub async fn add_text(app: AppHandle, state: State<'_, AppState>, id: i64, overlay: String, w: u32, h: u32, bar: u32) -> CmdResult<i64> {
    use base64::Engine;
    use tauri::Emitter;
    let item = state.lib.get_item(id)?;
    let (path, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    let kind = match kind {
        Kind::Image => meme_media::MediaKind::Image,
        Kind::Gif => meme_media::MediaKind::Gif,
        Kind::Video => meme_media::MediaKind::Video,
        Kind::Text => return Err(CmdError("text memes have no picture to write on".into())),
        Kind::Audio => return Err(CmdError("a sound has no picture to write on".into())),
    };
    let png = base64::engine::general_purpose::STANDARD.decode(overlay).map_err(|e| CmdError(format!("reading the text: {e}")))?;
    let stamp = now_ms();
    let text = state.lib.storage.tmp_path(&format!("text-{id}-{stamp}.png"));
    let tmp = state.lib.storage.tmp_path(&format!("meme-{id}-{stamp}"));
    let (ff, emit, words, out) = (state.ffmpeg.clone(), app.clone(), text.clone(), tmp.clone());
    let made = tokio::task::spawn_blocking(move || {
        std::fs::write(&words, png)?;
        let mut last = -1.0f32;
        meme_media::caption::add_text(ff.as_ref(), &path, kind, meme_media::caption::Layout { w, h, bar }, &words, &out, |p| {
            if p - last >= 0.02 || p >= 1.0 {
                last = p;
                let _ = emit.emit("edit-progress", serde_json::json!({ "id": id, "progress": p }));
            }
        })
    })
    .await
    .map_err(|e| CmdError(e.to_string()));
    let _ = std::fs::remove_file(&text);
    add_made(&state, &item, &tmp, "meme", made??, false)
}

/// Save a picture made in the picture editor (cropped, blurred, stitched) as a new meme with
/// the original's folders and tags. `data` is the finished file in base64, `ext` "png" or
/// "jpg". With `replace` the original goes to the trash.
#[tauri::command]
pub async fn add_picture(state: State<'_, AppState>, id: i64, data: String, ext: String, replace: bool) -> CmdResult<i64> {
    use base64::Engine;
    let ext = match ext.as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpg",
        _ => return Err(CmdError("pictures are saved as PNG or JPEG".into())),
    };
    let item = state.lib.get_item(id)?;
    if item.summary.kind != Kind::Image {
        return Err(CmdError("only pictures can be edited here".into()));
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| CmdError(format!("reading the picture: {e}")))?;
    // Only a real picture goes into the library.
    if image::guess_format(&bytes).is_err() {
        return Err(CmdError("that is not a picture".into()));
    }
    let tmp = state.lib.storage.tmp_path(&format!("picture-{id}-{}.{ext}", now_ms()));
    std::fs::write(&tmp, bytes).map_err(|e| CmdError(e.to_string()))?;
    add_made(&state, &item, &tmp, "edited", ext, replace)
}

/// A picture with a sound laid under it, saved as a new video meme ("cat (with sound).mp4") with
/// the picture's folders and tags. `data` is the picture as the editor made it (base64, PNG or
/// JPEG); without it the meme's own file is used. `sound` is a sound meme, or a video for its
/// sound. The video lasts as long as the sound.
#[tauri::command]
pub async fn picture_with_sound(state: State<'_, AppState>, id: i64, data: Option<String>, sound: i64) -> CmdResult<i64> {
    use base64::Engine;
    let ff = state.ffmpeg.clone().ok_or_else(|| CmdError("ffmpeg is needed to put a sound on a picture".into()))?;
    let item = state.lib.get_item(id)?;
    let (own, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    if kind != Kind::Image {
        return Err(CmdError("only a picture can get a sound here".into()));
    }
    let (tune, tune_kind) = state.lib.media_path(sound)?.ok_or_else(|| CmdError("that sound's file is missing".into()))?;
    if !matches!(tune_kind, Kind::Audio | Kind::Video) {
        return Err(CmdError("only a sound or a video's sound can be added".into()));
    }
    let stamp = now_ms();
    let made_picture = match data {
        Some(data) => {
            let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| CmdError(format!("reading the picture: {e}")))?;
            let format = image::guess_format(&bytes).map_err(|_| CmdError("that is not a picture".into()))?;
            let ext = if format == image::ImageFormat::Jpeg { "jpg" } else { "png" };
            let p = state.lib.storage.tmp_path(&format!("picture-{id}-{stamp}.{ext}"));
            std::fs::write(&p, bytes).map_err(|e| CmdError(e.to_string()))?;
            Some(p)
        }
        None => None,
    };
    let picture = made_picture.clone().unwrap_or(own);
    let tmp = state.lib.storage.tmp_path(&format!("sound-on-{id}-{stamp}.mp4"));
    let out = tmp.clone();
    let made = tokio::task::spawn_blocking(move || meme_media::sound::onto_picture(&ff, &picture, &tune, &out)).await.map_err(|e| CmdError(e.to_string()))?;
    if let Some(p) = made_picture {
        let _ = std::fs::remove_file(p);
    }
    if let Err(e) = made {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    add_made(&state, &item, &tmp, "with sound", "mp4", false)
}

/// Save a video's sound as a meme of its own (an MP3), with the video's folders, tags, title
/// and note. The video stays as it is. Returns the new meme's id.
#[tauri::command]
pub async fn save_sound(state: State<'_, AppState>, id: i64) -> CmdResult<i64> {
    let ff = state.ffmpeg.clone().ok_or_else(|| CmdError("ffmpeg is needed to save a video's sound".into()))?;
    let item = state.lib.get_item(id)?;
    let (path, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    if kind != Kind::Video {
        return Err(CmdError("only videos have a sound to save".into()));
    }
    let tmp = state.lib.storage.tmp_path(&format!("sound-{id}-{}.mp3", now_ms()));
    let out = tmp.clone();
    let made = tokio::task::spawn_blocking(move || meme_media::sound::from_video(&ff, &path, &out)).await.map_err(|e| CmdError(e.to_string()))?;
    if let Err(e) = made {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    add_made(&state, &item, &tmp, "sound", "mp3", false)
}

/// A strip of small frames across a video for the editor's timeline (made once, then cached).
#[tauri::command]
pub async fn video_strip(state: State<'_, AppState>, id: i64) -> CmdResult<Option<String>> {
    let Some(ff) = state.ffmpeg.clone() else { return Ok(None) };
    let Some(info) = state.lib.media_info(id)? else { return Ok(None) };
    let (Some(hash), Some((path, kind @ (Kind::Video | Kind::Gif)))) = (info.hash.clone(), state.lib.media_path(id)?) else { return Ok(None) };
    let gif = kind == Kind::Gif;
    let dst = state.lib.storage.root().join("cache").join("strips").join(format!("{}-24.jpg", &hash[..hash.len().min(16)]));
    if !dst.is_file() {
        let path = if gif { crate::gifs::meme_as_mp4(&state, id).await? } else { path };
        let out = dst.clone();
        let made = tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
            let known = info.duration_ms.filter(|d| *d > 0);
            let Some(duration) = known.or(meme_media::probe_video(&ff, &path)?.duration_ms) else { return Ok(false) };
            meme_media::edit::filmstrip(&ff, &path, duration, gif, 24, 96, 54, &out)?;
            Ok(true)
        })
        .await
        .map_err(|e| CmdError(e.to_string()))??;
        if !made {
            return Ok(None);
        }
    }
    Ok(Some(dst.to_string_lossy().into_owned()))
}
