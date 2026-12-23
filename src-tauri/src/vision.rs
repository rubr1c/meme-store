//! Picture search: find memes by what they show ("cat on a skateboard"), and memes that look
//! like another one. `meme_vision` does the looking; this file is the app around it: the
//! one-time download of the model (154 MB), the background learner that looks at every
//! thumbnail once, and the searches.
//!
//! Memory: nothing is loaded until it is used. The picture model (about 150 MB while loaded)
//! is only there while new memes are being learned; the word model (about 100 MB) and the
//! vectors are let go 90 seconds after the last search.

use crate::state::{AppState, CmdResult};
use meme_core::Library;
use meme_vision::{Clip, Vectors, FILES};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;

/// "1" once the user has switched picture search on.
const KEY_ON: &str = "picture_search";
/// The word model and the vectors are let go this long after the last search.
const REST_AFTER: Duration = Duration::from_secs(90);
/// New memes are looked for this often.
const LOOK_EVERY: Duration = Duration::from_secs(45);
/// At most this many memes come back from one picture search.
const MOST: usize = 120;

pub struct Vision {
    dir: PathBuf,
    clip: Clip,
    /// Opened when first needed (`library/vectors.db`).
    vectors: Mutex<Option<Arc<Vectors>>>,
    vectors_path: PathBuf,
    status: Mutex<Status>,
    wake: Notify,
    downloading: AtomicBool,
    last_search: Mutex<Option<Instant>>,
}

/// What Settings shows.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    /// This build can do it at all (the runtime file is there).
    pub available: bool,
    /// The model files are on disk.
    pub installed: bool,
    /// Switched on by the user.
    pub on: bool,
    /// 0 to 1 while the model is being downloaded.
    pub downloading: Option<f64>,
    pub error: Option<String>,
    /// Memes whose pictures are known / that have a picture.
    pub known: usize,
    pub total: usize,
    /// How big the download is, in MB.
    pub size_mb: u64,
}

impl Vision {
    pub fn new(models: PathBuf, dll: PathBuf, library_root: &std::path::Path, lib: &Library) -> Self {
        let threads = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(2).clamp(1, 4);
        let status = Status {
            available: dll.is_file(),
            installed: meme_vision::installed(&models),
            on: lib.get_setting(KEY_ON).ok().flatten().as_deref() == Some("1"),
            size_mb: FILES.iter().map(|f| f.2).sum::<u64>() / 1_000_000,
            ..Default::default()
        };
        Self {
            clip: Clip::new(&models, &dll, threads),
            dir: models,
            vectors: Mutex::new(None),
            vectors_path: library_root.join("vectors.db"),
            status: Mutex::new(status),
            wake: Notify::new(),
            downloading: AtomicBool::new(false),
            last_search: Mutex::new(None),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Picture search can be used right now.
    pub fn ready(&self) -> bool {
        let s = self.status.lock().unwrap();
        s.available && s.installed && s.on
    }

    fn vectors(&self) -> anyhow::Result<Arc<Vectors>> {
        let mut slot = self.vectors.lock().unwrap();
        if slot.is_none() {
            *slot = Some(Arc::new(Vectors::open(&self.vectors_path)?));
        }
        Ok(slot.clone().unwrap())
    }

    fn change(&self, app: &AppHandle, f: impl FnOnce(&mut Status)) {
        let now = {
            let mut s = self.status.lock().unwrap();
            f(&mut s);
            s.clone()
        };
        let _ = app.emit("vision-changed", now);
    }

    fn searched(&self) {
        *self.last_search.lock().unwrap() = Some(Instant::now());
    }

    /// The memes that show what the words say: content hashes, best first. `sure`: only the
    /// ones that clearly do (for when nobody asked for a picture search: the fallback after
    /// words found nothing, the picker, the bot), so a typo doesn't bring up unrelated memes.
    pub fn by_words(&self, words: &str, sure: bool) -> anyhow::Result<Vec<String>> {
        anyhow::ensure!(self.ready(), "picture search is off");
        self.searched();
        let q = self.clip.words(words)?;
        // Measured on the user's memes: real matches are 2.5 or more spreads above the average
        // ("a cat": the first 24 were all cats, the 24th at 3.4), drifting off below about 2.
        let (z, floor) = if sure { (2.7, 0.26) } else { (2.2, 0.245) };
        Ok(self.vectors()?.standouts(&q, MOST, z, floor)?.into_iter().map(|h| h.0).collect())
    }

    /// The memes that look like this one (itself left out), best first.
    pub fn like(&self, hash: &str) -> anyhow::Result<Vec<String>> {
        anyhow::ensure!(self.ready(), "picture search is off");
        self.searched();
        let vectors = self.vectors()?;
        let Some(q) = vectors.get(hash)? else { anyhow::bail!("this meme hasn't been looked at yet: try again in a moment") };
        Ok(vectors.standouts(&q, 61, 2.0, 0.6)?.into_iter().map(|h| h.0).filter(|h| h != hash).collect())
    }
}

/// Start the learner and the idle timer.
pub fn start(app: AppHandle, vision: Arc<Vision>, lib: Arc<Library>) {
    // The bot's `/meme` also finds memes by what they show.
    let v = vision.clone();
    meme_discord::bot::set_picture_search(Box::new(move |words| if v.ready() { v.by_words(words, true).unwrap_or_default() } else { Vec::new() }));

    let (v, a) = (vision.clone(), app.clone());
    std::thread::Builder::new()
        .name("picture-search".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("runtime");
            rt.block_on(async move {
                tokio::time::sleep(Duration::from_secs(8)).await;
                loop {
                    if v.ready() {
                        if let Err(e) = learn(&a, &v, &lib) {
                            tracing::warn!("picture search: {e:#}");
                            v.change(&a, |s| s.error = Some(format!("{e:#}")));
                        }
                    }
                    let _ = tokio::time::timeout(LOOK_EVERY, v.wake.notified()).await;
                }
            });
        })
        .expect("picture search thread");

    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let idle = vision.last_search.lock().unwrap().is_some_and(|t| t.elapsed() > REST_AFTER);
            if idle {
                *vision.last_search.lock().unwrap() = None;
                vision.clip.rest_text();
                if let Some(v) = vision.vectors.lock().unwrap().as_ref() {
                    v.rest();
                }
                tracing::debug!("picture search: resting");
            }
        }
    });
}

/// Look at every meme that hasn't been looked at yet (its thumbnail), newest first.
fn learn(app: &AppHandle, vision: &Vision, lib: &Library) -> anyhow::Result<()> {
    let pictures = lib.pictures()?;
    let vectors = vision.vectors()?;
    let known = vectors.known()?;
    let alive: std::collections::HashSet<String> = pictures.iter().map(|p| p.0.clone()).collect();
    let total = pictures.iter().filter(|p| !p.2).count();
    let todo: Vec<_> = pictures.iter().filter(|p| !known.contains(&p.0)).collect();
    let mut done = alive.iter().filter(|h| known.contains(*h)).count();
    let trashed = pictures.iter().filter(|p| p.2).count();
    let shown = |done: usize| done.saturating_sub(trashed).min(total);
    if vision.status().known != shown(done) || vision.status().total != total {
        vision.change(app, |s| (s.known, s.total, s.error) = (shown(done), total, None));
    }
    if todo.is_empty() {
        // Memes that were deleted for good.
        if known.len() > alive.len() {
            vectors.keep_only(&alive)?;
        }
        return Ok(());
    }
    tracing::info!("picture search: looking at {} memes", todo.len());
    let mut told = Instant::now();
    let mut failed = 0;
    for (hash, thumb, _) in todo {
        if !vision.ready() {
            break;
        }
        match vision.clip.picture(thumb) {
            Ok(v) => {
                vectors.put(hash, &v)?;
                done += 1;
            }
            Err(e) => {
                failed += 1;
                tracing::debug!("picture search: {hash}: {e:#}");
                // The model itself can't be loaded: stop, don't fail once per meme.
                if failed > 20 && done == 0 {
                    vision.clip.rest_vision();
                    return Err(e);
                }
            }
        }
        if told.elapsed() > Duration::from_millis(700) {
            told = Instant::now();
            vision.change(app, |s| (s.known, s.total) = (shown(done), total));
        }
        // Leave the processor to whatever the user is doing.
        std::thread::sleep(Duration::from_millis(15));
    }
    vision.clip.rest_vision();
    vision.change(app, |s| (s.known, s.total) = (shown(done), total));
    Ok(())
}

#[tauri::command]
pub fn vision_status(state: State<'_, AppState>) -> Status {
    state.vision.status()
}

/// Switch picture search on: download the model if it isn't there, then learn the memes.
#[tauri::command]
pub async fn vision_enable(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Status> {
    let vision = state.vision.clone();
    if !vision.status().available {
        return Err(anyhow::anyhow!("this build has no picture search (onnxruntime.dll is missing beside the app)").into());
    }
    state.lib.set_setting(KEY_ON, "1")?;
    vision.change(&app, |s| (s.on, s.error) = (true, None));
    if vision.status().installed {
        vision.wake.notify_one();
        return Ok(vision.status());
    }
    if vision.downloading.swap(true, SeqCst) {
        return Ok(vision.status());
    }
    vision.change(&app, |s| s.downloading = Some(0.0));
    tauri::async_runtime::spawn(async move {
        let result = download(&app, &vision).await;
        vision.downloading.store(false, SeqCst);
        let installed = meme_vision::installed(&vision.dir);
        vision.change(&app, |s| {
            s.downloading = None;
            s.installed = installed;
            s.error = result.err().map(|e| format!("The download didn't finish ({e}). Switch it on again to go on where it stopped."));
        });
        vision.wake.notify_one();
    });
    Ok(state.vision.status())
}

async fn download(app: &AppHandle, vision: &Arc<Vision>) -> Result<(), String> {
    tokio::fs::create_dir_all(&vision.dir).await.map_err(|e| e.to_string())?;
    let all: u64 = FILES.iter().map(|f| f.2).sum();
    let mut before = 0u64;
    for (name, url, size) in FILES {
        let mut told = Instant::now();
        meme_fetch::download_file(url, &vision.dir.join(name), *size, |have| {
            if told.elapsed() > Duration::from_millis(400) || have == *size {
                told = Instant::now();
                vision.change(app, |s| s.downloading = Some((before + have) as f64 / all as f64));
            }
        })
        .await?;
        before += size;
    }
    Ok(())
}

/// Switch picture search off and delete the model (the 154 MB). What was learned is kept, so
/// switching it on again only needs the download.
#[tauri::command]
pub async fn vision_disable(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Status> {
    let vision = state.vision.clone();
    state.lib.set_setting(KEY_ON, "0")?;
    vision.change(&app, |s| (s.on, s.error) = (false, None));
    vision.clip.rest_text();
    vision.clip.rest_vision();
    if !vision.downloading.load(SeqCst) {
        for (name, ..) in FILES {
            let _ = tokio::fs::remove_file(vision.dir.join(name)).await;
        }
        vision.change(&app, |s| s.installed = false);
    }
    Ok(vision.status())
}

/// Where `onnxruntime.dll` is: beside the exe (installed), or in the repository (dev builds).
pub fn runtime_file(app: &AppHandle) -> PathBuf {
    if let Some(p) = std::env::var_os("MEME_STORE_ORT") {
        return PathBuf::from(p);
    }
    let mut places = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        places.push(dir.join("onnxruntime.dll"));
        places.push(dir.join("resources").join("onnxruntime.dll"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            places.push(dir.join("onnxruntime.dll"));
        }
    }
    places.push(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("onnxruntime.dll"));
    places.iter().find(|p| p.is_file()).cloned().unwrap_or_else(|| places[0].clone())
}
