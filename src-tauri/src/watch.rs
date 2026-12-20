//! Watch folders: memes saved into a chosen folder on disk (Downloads, a screenshot folder…)
//! are imported by themselves. Only files that appear after the folder was added are taken,
//! and the originals are left where they are.

use crate::state::{AppState, CmdError, CmdResult};
use meme_core::library::AddOptions;
use meme_core::{now_ms, Library};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Notify;

const KEY: &str = "watch_folders";
/// How often the folders are looked at.
const EVERY: Duration = Duration::from_secs(8);
/// A file must sit unchanged this long before it's taken (so half-written files are skipped).
const SETTLE_MS: i64 = 3_000;
/// Browsers and download tools write to these first and rename when done.
const PARTIAL: &[&str] = &["crdownload", "part", "partial", "tmp", "download", "opdownload", "!ut"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchFolder {
    pub path: String,
    /// Library folder the memes go into (None = no folder).
    pub folder_id: Option<i64>,
    /// Files that showed up after this time (ms) are imported.
    pub since: i64,
}

pub fn load(lib: &Library) -> Vec<WatchFolder> {
    lib.get_setting(KEY).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(lib: &Library, list: &[WatchFolder]) -> anyhow::Result<()> {
    lib.set_setting(KEY, &serde_json::to_string(list)?)
}

#[derive(Clone, Serialize)]
struct WatchImported {
    added: usize,
    folder: String,
}

pub fn start(app: AppHandle, state: &AppState) {
    let lib = state.lib.clone();
    let notify = state.jobs_notify.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(EVERY).await;
            let list = load(&lib);
            if list.is_empty() {
                continue;
            }
            let (lib2, notify2, app2) = (lib.clone(), notify.clone(), app.clone());
            let _ = tokio::task::spawn_blocking(move || scan_all(&app2, &lib2, &notify2)).await;
        }
    });
}

fn scan_all(app: &AppHandle, lib: &Arc<Library>, notify: &Arc<Notify>) {
    let mut list = load(lib);
    let mut changed = false;
    let mut added_any = false;
    for w in list.iter_mut() {
        let (added, since) = scan(lib, w);
        if since != w.since {
            w.since = since;
            changed = true;
        }
        if added > 0 {
            added_any = true;
            let folder = Path::new(&w.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = app.emit("watch-imported", WatchImported { added, folder });
        }
    }
    // Save only the times, keeping folders added or removed while this scan ran.
    if changed {
        let mut now = load(lib);
        for w in now.iter_mut() {
            if let Some(done) = list.iter().find(|d| d.path == w.path) {
                w.since = w.since.max(done.since);
            }
        }
        let _ = save(lib, &now);
    }
    if added_any {
        crate::discord::queue_uploads_if_on(lib);
        notify.notify_waiters();
        let _ = app.emit("library-changed", ());
    }
}

/// When a file showed up in the folder: the later of created and modified (a copied file
/// keeps its old modified time but gets a new created time).
fn appeared_at(meta: &std::fs::Metadata) -> Option<i64> {
    let ms = |t: std::io::Result<std::time::SystemTime>| t.ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_millis() as i64);
    match (ms(meta.created()), ms(meta.modified())) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Import new files of one folder. Returns how many were added and the new `since`.
pub fn scan(lib: &Library, w: &WatchFolder) -> (usize, i64) {
    let cutoff = now_ms() - SETTLE_MS;
    let Ok(entries) = std::fs::read_dir(&w.path) else { return (0, w.since) };
    let mut new_since = cutoff.max(w.since);
    let mut added = 0;
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let path: PathBuf = e.path();
        let ext = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        if PARTIAL.contains(&ext.as_str()) {
            continue;
        }
        let Some(at) = appeared_at(&meta) else { continue };
        if at <= w.since || at > cutoff {
            continue;
        }
        // Pictures, GIFs and videos. Not sounds: a watched folder such as Downloads also gets
        // music, which is not a meme. Sounds are added by hand, by link or from Discord.
        if matches!(meme_core::storage::detect_path(&path), None | Some((meme_core::Kind::Audio, _))) {
            continue;
        }
        match lib.add_file(&path, &AddOptions { folder_id: w.folder_id, ..Default::default() }) {
            Ok(out) => {
                if out.created {
                    added += 1;
                }
            }
            Err(err) => {
                // Probably still being written or locked: look at it again next time.
                tracing::warn!("watch folder: {}: {err:#}", path.display());
                new_since = new_since.min(at - 1);
            }
        }
    }
    (added, new_since)
}

#[tauri::command]
pub async fn watch_list(state: State<'_, AppState>) -> CmdResult<Vec<WatchFolder>> {
    Ok(load(&state.lib))
}

/// Watch a folder from now on (files already in it are left alone).
#[tauri::command]
pub async fn watch_add(state: State<'_, AppState>, path: String, folder_id: Option<i64>) -> CmdResult<Vec<WatchFolder>> {
    if !Path::new(&path).is_dir() {
        return Err(CmdError("that folder doesn't exist".into()));
    }
    let mut list = load(&state.lib);
    list.retain(|w| !w.path.eq_ignore_ascii_case(&path));
    list.push(WatchFolder { path, folder_id, since: now_ms() });
    save(&state.lib, &list)?;
    Ok(list)
}

#[tauri::command]
pub async fn watch_remove(state: State<'_, AppState>, path: String) -> CmdResult<Vec<WatchFolder>> {
    let mut list = load(&state.lib);
    list.retain(|w| w.path != path);
    save(&state.lib, &list)?;
    Ok(list)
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
    fn imports_only_new_settled_meme_files() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path().join("lib")).unwrap();
        let watched = dir.path().join("Downloads");
        std::fs::create_dir_all(&watched).unwrap();
        std::fs::write(watched.join("old.png"), PNG_1X1).unwrap();
        let folder = lib.create_folder("Inbox", None).unwrap();

        // Watching starts now: old.png was already there and is left alone.
        std::thread::sleep(Duration::from_millis(30));
        let mut w = WatchFolder { path: watched.to_string_lossy().into_owned(), folder_id: Some(folder), since: now_ms() };
        std::thread::sleep(Duration::from_millis(30));

        // A new meme, a download still in progress and a text file appear.
        let mut png = PNG_1X1.to_vec();
        png.extend_from_slice(b"different bytes");
        std::fs::write(watched.join("new.png"), &png).unwrap();
        std::fs::write(watched.join("video.mp4.crdownload"), b"xx").unwrap();
        std::fs::write(watched.join("notes.txt"), b"hello").unwrap();
        assert_eq!(scan(&lib, &w).0, 0, "too fresh: waits until the file has settled");

        std::thread::sleep(Duration::from_millis(SETTLE_MS as u64 + 100));
        let (added, since) = scan(&lib, &w);
        assert_eq!(added, 1);
        w.since = since;
        assert_eq!(scan(&lib, &w).0, 0, "taken once");

        let r = lib.search(&Default::default()).unwrap();
        assert_eq!(r.items.iter().map(|i| i.source_name.as_str()).collect::<Vec<_>>(), vec!["new.png"]);
        assert_eq!(lib.get_item(r.items[0].id).unwrap().folders[0].id, folder);
        assert!(watched.join("new.png").exists(), "the original stays");
    }
}
