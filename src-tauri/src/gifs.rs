//! The picker's "Find GIFs" tab: search, favorites and pasting a GIF the way the app you came
//! from likes it. These GIFs are not memes: they stay out of the library and are never uploaded.

use crate::clipboard;
use crate::picker::{finish_pick, paste_target, Target};
use crate::state::{AppState, CmdError, CmdResult};
use meme_core::gifs::Gif;
use meme_core::models::Kind;
use meme_core::Library;
use meme_fetch::gifs::FoundGif;
use meme_fetch::Fetcher;
use meme_media::{Ffmpeg, MediaKind};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, State};

/// One row of tiles.
const RECENT_SHOWN: i64 = 5;
const TRENDING_FRESH: Duration = Duration::from_secs(10 * 60);
/// Downloads of GIFs that aren't favorites are kept this long.
const CACHE_DAYS: u64 = 7;
/// No limit, really: only there because the shrinker wants one.
const ANY_SIZE: u64 = 200 * 1024 * 1024;
/// How big a GIF made from a video may get, outside Discord.
const OTHER_APPS_MB: u64 = 20;

/// What the last searches found, so the UI only ever names a GIF by its id.
#[derive(Default)]
pub struct GifState {
    seen: Mutex<HashMap<String, Gif>>,
    trending: Mutex<Option<(Instant, Vec<Gif>)>>,
    filling: AtomicBool,
}

#[derive(Serialize)]
pub struct GifHome {
    recent: Vec<Gif>,
    favorites: Vec<Gif>,
}

/// Everything needed to get a GIF's files (cheap to clone into a background task).
#[derive(Clone)]
struct Files {
    lib: Arc<Library>,
    fetcher: Arc<Fetcher>,
    ffmpeg: Option<Ffmpeg>,
}

fn join_error(e: tokio::task::JoinError) -> CmdError {
    CmdError(e.to_string())
}

impl Files {
    fn of(state: &AppState) -> Self {
        Files { lib: state.lib.clone(), fetcher: state.fetcher.clone(), ffmpeg: state.ffmpeg.clone() }
    }

    fn cached(&self, id: &str, ext: &str) -> PathBuf {
        let own = self.lib.gif_file(id, ext);
        self.lib.root().join("cache").join("gifs").join(own.file_name().unwrap_or_default())
    }

    /// Download to a temp file, hand it to `keep`, and clean up.
    async fn download(&self, url: &str, keep: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static) -> CmdResult<()> {
        static N: AtomicU32 = AtomicU32::new(0);
        let tmp = self.lib.storage.tmp_path(&format!("gif-{}", N.fetch_add(1, Ordering::Relaxed)));
        let got = self.fetcher.gif_download(url, &tmp).await;
        let t = tmp.clone();
        let kept = match got {
            Ok(()) => tokio::task::spawn_blocking(move || keep(&t)).await.map_err(join_error)?.map_err(CmdError::from),
            Err(e) => Err(CmdError(format!("couldn't get that GIF: {e}"))),
        };
        let _ = std::fs::remove_file(&tmp);
        kept
    }

    /// The GIF as a silent MP4 that WhatsApp takes as a GIF. Favorites have their own copy.
    async fn mp4(&self, g: &Gif, favorite: bool) -> CmdResult<PathBuf> {
        let (own, cached) = (self.lib.gif_file(&g.id, "mp4"), self.cached(&g.id, "mp4"));
        if own.is_file() {
            return Ok(own);
        }
        if cached.is_file() {
            if !favorite {
                return Ok(cached);
            }
            std::fs::create_dir_all(own.parent().unwrap_or(Path::new(".")))?;
            if std::fs::rename(&cached, &own).is_ok() {
                return Ok(own);
            }
        }
        let dst = if favorite { own } else { cached };
        let (to, ff) = (dst.clone(), self.ffmpeg.clone());
        self.download(&g.mp4, move |tmp| meme_media::gifmp4::mp4_as_gif(ff.as_ref(), tmp, &to)).await?;
        Ok(dst)
    }

    /// The real .gif: downloaded, or made from the MP4 when it can't be.
    async fn gif(&self, g: &Gif, favorite: bool) -> CmdResult<PathBuf> {
        let dst = self.cached(&g.id, "gif");
        if dst.is_file() {
            return Ok(dst);
        }
        if !g.gif.is_empty() {
            let to = dst.clone();
            let got = self
                .download(&g.gif, move |tmp| {
                    std::fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))?;
                    Ok(std::fs::rename(tmp, &to)?)
                })
                .await;
            match got {
                Ok(()) => return Ok(dst),
                Err(e) => tracing::warn!("{}: making it from the MP4", e.0),
            }
        }
        let mp4 = self.mp4(g, favorite).await?;
        let (ff, dir) = (self.ffmpeg.clone(), self.lib.storage.tmp_path("gif-made"));
        let stem = dst.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let to = dst.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let made = meme_media::shrink::shrink_to_fit(ff.as_ref(), &mp4, MediaKind::Gif, ANY_SIZE, &dir, &stem)?;
            std::fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))?;
            Ok(std::fs::rename(made, &to)?)
        })
        .await
        .map_err(join_error)??;
        Ok(dst)
    }

    /// The app's own copies of a favorite: the MP4 to paste and the picture for its tile.
    async fn keep_copies(&self, g: &Gif) -> CmdResult<()> {
        self.mp4(g, true).await?;
        let webp = self.lib.gif_file(&g.id, "webp");
        if !webp.is_file() && !g.webp.is_empty() {
            let to = webp.clone();
            self.download(&g.webp, move |tmp| Ok(std::fs::rename(tmp, &to)?)).await?;
        }
        // Unstarred while this was downloading.
        if !self.lib.get_gif(&g.id)?.is_some_and(|g| g.favorite) {
            for ext in ["mp4", "webp"] {
                let _ = std::fs::remove_file(self.lib.gif_file(&g.id, ext));
            }
        }
        Ok(())
    }
}

impl GifState {
    fn remember(&self, gifs: &[Gif]) {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() > 2000 {
            seen.clear();
        }
        seen.extend(gifs.iter().map(|g| (g.id.clone(), g.clone())));
    }

    /// A GIF by id: as last found, with what the favorites know about it.
    fn find(&self, lib: &Library, id: &str) -> CmdResult<Gif> {
        let known = lib.get_gif(id)?;
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        match (seen, known) {
            (Some(s), Some(k)) => Ok(Gif {
                favorite: k.favorite,
                gif: if s.gif.is_empty() { k.gif } else { s.gif.clone() },
                ..s
            }),
            (Some(g), None) | (None, Some(g)) => Ok(g),
            (None, None) => Err(CmdError("that GIF is gone: search again".into())),
        }
    }
}

fn from_found(f: FoundGif) -> Gif {
    Gif { id: f.id, title: f.title, url: f.url, mp4: f.mp4, gif: f.gif, webp: f.webp, width: f.width, height: f.height, ..Default::default() }
}

fn with_stars(lib: &Library, mut gifs: Vec<Gif>) -> CmdResult<Vec<Gif>> {
    let starred: HashSet<String> = lib.favorite_gifs()?.into_iter().map(|g| g.id).collect();
    for g in &mut gifs {
        g.favorite = starred.contains(&g.id);
    }
    Ok(gifs)
}

/// The GIFs used lately and the favorites. From the app's own data: no network needed.
#[tauri::command]
pub async fn gif_home(state: State<'_, AppState>) -> CmdResult<GifHome> {
    let home = GifHome { recent: state.lib.recent_gifs(RECENT_SHOWN)?, favorites: state.lib.favorite_gifs()? };
    // Favorites without their files (starred offline, or the library was restored): get them.
    let missing: Vec<Gif> = home.favorites.iter().filter(|g| g.mp4_path.is_none() || (g.webp_path.is_none() && !g.webp.is_empty())).cloned().collect();
    if !missing.is_empty() && !state.gifs.filling.swap(true, Ordering::AcqRel) {
        let (files, gifs) = (Files::of(&state), state.gifs.clone());
        tauri::async_runtime::spawn(async move {
            for g in missing {
                if let Err(e) = files.keep_copies(&g).await {
                    tracing::warn!("favorite GIF {}: {}", g.id, e.0);
                }
            }
            gifs.filling.store(false, Ordering::Release);
        });
    }
    Ok(home)
}

#[tauri::command]
pub async fn gif_trending(state: State<'_, AppState>) -> CmdResult<Vec<Gif>> {
    let fresh = state.gifs.trending.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(at, _)| at.elapsed() < TRENDING_FRESH).map(|(_, g)| g.clone());
    let gifs = match fresh {
        Some(g) => g,
        None => {
            let g: Vec<Gif> = state.fetcher.gif_trending().await?.into_iter().map(from_found).collect();
            *state.gifs.trending.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), g.clone()));
            g
        }
    };
    state.gifs.remember(&gifs);
    with_stars(&state.lib, gifs)
}

#[tauri::command]
pub async fn gif_search(state: State<'_, AppState>, query: String) -> CmdResult<Vec<Gif>> {
    let query: String = query.trim().chars().take(100).collect();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let gifs: Vec<Gif> = state.fetcher.gif_search(&query).await?.into_iter().map(from_found).collect();
    state.gifs.remember(&gifs);
    with_stars(&state.lib, gifs)
}

/// Star or unstar a GIF. Its files are downloaded in the background.
#[tauri::command]
pub async fn gif_favorite(state: State<'_, AppState>, id: String, on: bool) -> CmdResult<()> {
    let g = state.gifs.find(&state.lib, &id)?;
    state.gifs.remember(std::slice::from_ref(&g)); // so it can be starred again
    state.lib.set_gif_favorite(&g, on)?;
    if on {
        let files = Files::of(&state);
        tauri::async_runtime::spawn(async move {
            if let Err(e) = files.keep_copies(&g).await {
                tracing::warn!("favorite GIF {}: {}", g.id, e.0);
            }
        });
    }
    Ok(())
}

/// Copy a GIF and paste it into the app you came from. `mode`: "link" is what suits that app,
/// "file" a file it can play, "picture" a still. Returns what was copied.
#[tauri::command]
pub async fn gif_pick(app: AppHandle, state: State<'_, AppState>, id: String, mode: String) -> CmdResult<&'static str> {
    let g = state.gifs.find(&state.lib, &id)?;
    let files = Files::of(&state);
    let copied = match gif_format(paste_target(), &mode) {
        GifFormat::Mp4 => {
            clipboard::set_files(&[files.mp4(&g, g.favorite).await?])?;
            "mp4"
        }
        GifFormat::WhatsApp => {
            clipboard::set_files(&[for_whatsapp(&state.lib, &files.mp4(&g, g.favorite).await?)?])?;
            "mp4"
        }
        GifFormat::Link | GifFormat::Unknown if !g.url.is_empty() => {
            clipboard::set_text(&g.url)?;
            "link"
        }
        GifFormat::Picture => {
            let mp4 = files.mp4(&g, g.favorite).await?;
            let ff = state.ffmpeg.clone().ok_or_else(|| CmdError("ffmpeg is needed to copy a GIF as a picture".into()))?;
            let png = state.lib.storage.tmp_path("gif-still.png");
            tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                meme_media::video_frame(&ff, &mp4, 0, &png, None)?;
                let copied = clipboard::set_image(&png);
                let _ = std::fs::remove_file(&png);
                copied
            })
            .await
            .map_err(join_error)??;
            "picture"
        }
        _ => {
            clipboard::set_files(&[files.gif(&g, g.favorite).await?])?;
            "file"
        }
    };
    state.lib.mark_gif_used(&g)?;
    finish_pick(app, &state).await?;
    Ok(copied)
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum GifFormat {
    Mp4,
    /// The same MP4 under a name that WhatsApp takes as a GIF (see `for_whatsapp`).
    WhatsApp,
    Link,
    Gif,
    Picture,
    /// Nothing is known about where it will be pasted.
    Unknown,
}

/// How to paste a GIF into that app.
pub fn gif_format(target: Target, mode: &str) -> GifFormat {
    match (mode, target) {
        ("picture", _) => GifFormat::Picture,
        // Shift+Enter: the plain MP4, which WhatsApp sends as a video.
        ("file", Target::WhatsApp) => GifFormat::Mp4,
        (_, Target::WhatsApp) => GifFormat::WhatsApp,
        (_, Target::Telegram) => GifFormat::Mp4,
        ("file" | "gif", _) => GifFormat::Gif,
        (_, Target::Discord) => GifFormat::Link,
        (_, Target::Other) => GifFormat::Gif,
        (_, Target::Unknown) => GifFormat::Unknown,
    }
}

/// The same MP4, named `.mp3`, which is how WhatsApp Web takes it as a GIF. It sends every file
/// with a `video/…` type through a converter that ignores the `loop` box and always says "not a
/// GIF". Files with an `audio/…` type go to its older checker, which looks inside, sees a video
/// with the `loop` box and calls it a GIF. The browser gets the type from the file's name (not
/// every one knows `.m4a`).
pub fn for_whatsapp(lib: &Library, mp4: &Path) -> CmdResult<PathBuf> {
    let name = Path::new(mp4.file_name().unwrap_or_default()).with_extension("mp3");
    let dst = lib.root().join("cache").join("gifs").join(name);
    if !dst.is_file() {
        std::fs::create_dir_all(dst.parent().unwrap_or(Path::new(".")))?;
        // A second name for the same file; a copy where the disk can't do that.
        if std::fs::hard_link(mp4, &dst).is_err() {
            std::fs::copy(mp4, &dst)?;
        }
    }
    Ok(dst)
}

/// A GIF or video meme as a silent MP4, for chat apps that show those as GIFs. Made once, then
/// kept in `cache/mp4` for a while.
pub async fn meme_as_mp4(state: &AppState, id: i64) -> CmdResult<PathBuf> {
    let item = state.lib.get_item(id)?;
    let (src, kind) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    let make = match kind {
        Kind::Gif => meme_media::gifmp4::gif_to_mp4,
        Kind::Video => meme_media::gifmp4::video_to_gif_mp4,
        _ => return Err(CmdError("only GIFs and videos can be sent as a GIF".into())),
    };
    let hash = item.hash.unwrap_or_default();
    // "-2": GIFs made before 0.1.22 had wrong times.
    let mark = if kind == Kind::Gif { "-2" } else { "" };
    let dst = state.lib.root().join("cache").join("mp4").join(format!("{}{mark}.mp4", &hash[..hash.len().min(16)]));
    if dst.is_file() {
        return Ok(dst);
    }
    let ff = state.ffmpeg.clone().ok_or_else(|| CmdError("ffmpeg is needed to make a GIF".into()))?;
    if kind == Kind::Video {
        short_enough(item.summary.duration_ms)?;
    }
    let to = dst.clone();
    tokio::task::spawn_blocking(move || make(&ff, &src, &to)).await.map_err(join_error)??;
    Ok(dst)
}

/// A video meme as a real `.gif`, for apps that know those. It fits Discord's limit when it goes
/// there. Kept like the MP4s.
pub async fn video_as_gif(state: &AppState, id: i64, target: Target) -> CmdResult<PathBuf> {
    let item = state.lib.get_item(id)?;
    let (src, _) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
    let mb = if target == Target::Discord { crate::commands::discord_copy_mb(&state.lib) } else { OTHER_APPS_MB };
    let hash = item.hash.unwrap_or_default();
    let stem = format!("{}-{mb}mb", &hash[..hash.len().min(16)]);
    let dir = state.lib.root().join("cache").join("mp4");
    let dst = dir.join(format!("{stem}.gif"));
    if dst.is_file() {
        return Ok(dst);
    }
    short_enough(item.summary.duration_ms)?;
    let (ff, to) = (state.ffmpeg.clone(), dst.clone());
    let tmp = state.lib.storage.tmp_path("video-gif");
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let made = meme_media::shrink::shrink_to_fit(ff.as_ref(), &src, MediaKind::Gif, mb * 1_048_576, &tmp, &stem)?;
        std::fs::create_dir_all(&dir)?;
        Ok(std::fs::rename(made, &to)?)
    })
    .await
    .map_err(join_error)??;
    Ok(dst)
}

/// Long videos make huge GIFs that nobody can stop or skip through.
fn short_enough(duration_ms: Option<i64>) -> CmdResult<()> {
    let ms = duration_ms.unwrap_or(0);
    if ms > meme_media::gifmp4::GIF_MAX_MS {
        let s = ms / 1000;
        return Err(CmdError(format!("This video is {}:{:02} long, and a GIF can be 1 minute at most. Trim it first (E).", s / 60, s % 60)));
    }
    Ok(())
}

/// Copy a GIF or video meme so that WhatsApp sends it as a GIF (a pasted .gif becomes a still
/// picture there).
#[tauri::command]
pub async fn copy_gif_mp4(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    clipboard::set_files(&[for_whatsapp(&state.lib, &meme_as_mp4(&state, id).await?)?])?;
    state.lib.mark_used(&[id])?;
    Ok(())
}

/// Remove old downloads of GIFs that aren't favorites, and old copies made for other apps.
pub fn clean_cache(root: &Path) {
    let old = Duration::from_secs(CACHE_DAYS * 24 * 60 * 60);
    for e in ["gifs", "mp4"].iter().filter_map(|d| std::fs::read_dir(root.join("cache").join(d)).ok()).flat_map(|rd| rd.flatten()) {
        let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > old) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    // Sounds copied under their own names for pasting: one folder each.
    for e in std::fs::read_dir(root.join("cache").join("sounds")).into_iter().flatten().flatten() {
        let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > old) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_app_gets_the_format_it_plays() {
        assert_eq!(gif_format(Target::WhatsApp, "link"), GifFormat::WhatsApp);
        assert_eq!(gif_format(Target::WhatsApp, "file"), GifFormat::Mp4);
        assert_eq!(gif_format(Target::Telegram, "link"), GifFormat::Mp4);
        assert_eq!(gif_format(Target::Telegram, "file"), GifFormat::Mp4);
        assert_eq!(gif_format(Target::Discord, "link"), GifFormat::Link);
        assert_eq!(gif_format(Target::Discord, "file"), GifFormat::Gif);
        assert_eq!(gif_format(Target::Other, "link"), GifFormat::Gif);
        assert_eq!(gif_format(Target::Unknown, "link"), GifFormat::Unknown);
        // Ctrl+Enter: a video as a GIF.
        assert_eq!(gif_format(Target::WhatsApp, "gif"), GifFormat::WhatsApp);
        assert_eq!(gif_format(Target::Telegram, "gif"), GifFormat::Mp4);
        for t in [Target::Discord, Target::Other, Target::Unknown] {
            assert_eq!(gif_format(t, "gif"), GifFormat::Gif);
        }
        assert!(short_enough(Some(60_000)).is_ok() && short_enough(None).is_ok());
        assert!(short_enough(Some(95_000)).unwrap_err().0.contains("1:35"));
        for t in [Target::WhatsApp, Target::Telegram, Target::Discord, Target::Other, Target::Unknown] {
            assert_eq!(gif_format(t, "picture"), GifFormat::Picture);
        }
    }

    #[test]
    fn whatsapp_gets_the_same_file_under_another_name() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path()).unwrap();
        let mp4 = dir.path().join("abc.mp4");
        std::fs::write(&mp4, b"frames").unwrap();
        for _ in 0..2 {
            let out = for_whatsapp(&lib, &mp4).unwrap_or_else(|e| panic!("{}", e.0));
            assert_eq!(out.file_name().unwrap(), "abc.mp3");
            assert_eq!(std::fs::read(&out).unwrap(), b"frames");
        }
        // Unstarring removes the .mp4; the copy on the clipboard still works.
        std::fs::remove_file(&mp4).unwrap();
        assert!(dir.path().join("cache/gifs/abc.mp3").is_file());
    }
}
