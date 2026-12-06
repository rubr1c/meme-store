//! Bulk import of files/folders from disk. Folder structure is mirrored as library folders.

use crate::state::{AppState, ImportProgress};
use meme_core::library::AddOptions;
use meme_core::Library;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

const MAX_TEXT_FILE: u64 = 64 * 1024;

struct Entry {
    path: PathBuf,
    /// Folder names to create below the target folder.
    folders: Vec<String>,
}

pub fn spawn(app: AppHandle, state: &AppState, paths: Vec<String>, folder_id: Option<i64>, tags: Vec<String>) {
    let lib = state.lib.clone();
    let progress = state.import.clone();
    let notify = state.jobs_notify.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run(&app, &lib, &progress, &notify, paths, folder_id, tags);
        let final_state = {
            let mut p = progress.lock().unwrap();
            p.running = false;
            p.current.clear();
            p.clone()
        };
        let _ = app.emit("import-progress", final_state);
        let _ = app.emit("library-changed", ());
        notify.notify_waiters();
    });
}

fn collect(paths: &[String]) -> Vec<Entry> {
    let mut out = Vec::new();
    for p in paths {
        let root = PathBuf::from(p);
        if root.is_dir() {
            let base = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            for e in walkdir::WalkDir::new(&root).follow_links(false).sort_by_file_name().into_iter().flatten() {
                if !e.file_type().is_file() {
                    continue;
                }
                let rel_dirs: Vec<String> = e
                    .path()
                    .parent()
                    .and_then(|par| par.strip_prefix(&root).ok())
                    .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
                    .unwrap_or_default();
                let mut folders = vec![base.clone()];
                folders.extend(rel_dirs);
                out.push(Entry { path: e.into_path(), folders });
            }
        } else if root.is_file() {
            out.push(Entry { path: root, folders: vec![] });
        }
    }
    out
}

fn run(
    app: &AppHandle,
    lib: &Arc<Library>,
    progress: &Arc<Mutex<ImportProgress>>,
    notify: &Arc<Notify>,
    paths: Vec<String>,
    folder_id: Option<i64>,
    tags: Vec<String>,
) {
    let entries = collect(&paths);
    progress.lock().unwrap().total = entries.len();
    let _ = app.emit("import-progress", progress.lock().unwrap().clone());

    let mut folder_cache: HashMap<Vec<String>, Option<i64>> = HashMap::new();
    let mut last_emit = Instant::now();

    for (i, entry) in entries.iter().enumerate() {
        let target = resolve_folder(lib, &mut folder_cache, folder_id, &entry.folders);
        let result = import_one(lib, &entry.path, target, &tags);
        {
            let mut p = progress.lock().unwrap();
            p.done = i + 1;
            p.current = entry.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match result {
                Ok(Some(true)) => p.added += 1,
                Ok(Some(false)) => p.duplicates += 1,
                Ok(None) => p.skipped += 1,
                Err(e) => {
                    p.skipped += 1;
                    if p.errors.len() < 50 {
                        p.errors.push(format!("{}: {e:#}", entry.path.display()));
                    }
                }
            }
        }
        if last_emit.elapsed() > Duration::from_millis(150) {
            last_emit = Instant::now();
            let _ = app.emit("import-progress", progress.lock().unwrap().clone());
            let _ = app.emit("library-changed", ());
            notify.notify_waiters();
        }
    }
}

fn resolve_folder(
    lib: &Library,
    cache: &mut HashMap<Vec<String>, Option<i64>>,
    base: Option<i64>,
    names: &[String],
) -> Option<i64> {
    if names.is_empty() {
        return base;
    }
    if let Some(id) = cache.get(names) {
        return *id;
    }
    let mut parent = base;
    for n in names {
        parent = lib.create_folder(n, parent).ok().or(parent);
    }
    cache.insert(names.to_vec(), parent);
    parent
}

/// Ok(Some(true)) = added, Ok(Some(false)) = already in library, Ok(None) = not a meme file.
fn import_one(lib: &Library, path: &Path, folder_id: Option<i64>, tags: &[String]) -> anyhow::Result<Option<bool>> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "txt" || ext == "md" {
        if std::fs::metadata(path)?.len() > MAX_TEXT_FILE {
            return Ok(None);
        }
        let body = std::fs::read_to_string(path)?;
        if body.trim().is_empty() {
            return Ok(None);
        }
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        lib.add_text(&title, &body, folder_id, tags)?;
        return Ok(Some(true));
    }
    if meme_core::storage::detect_path(path).is_none() {
        return Ok(None);
    }
    let out = lib.add_file(path, &AddOptions { folder_id, tags: tags.to_vec(), ..Default::default() })?;
    Ok(Some(out.created))
}
