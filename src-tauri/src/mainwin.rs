//! The main window. It is made when it is first shown, and freed again once it has sat hidden
//! in the tray for a minute: a hidden window still holds its whole page (the grid, every
//! thumbnail on it) in memory, and in the tray only the picker, the bot and the workers are
//! needed. Opening it again makes a new one where the old one was, on the view it showed.

use crate::state::AppState;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::Duration;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "main";
/// Hidden this long, the window is freed.
const FREE_AFTER: Duration = Duration::from_secs(60);
const KEY_PLACE: &str = "main_window";

/// Bumped on every show and hide, so an old "free it later" knows it is out of date.
static TURN: AtomicU64 = AtomicU64::new(0);
/// An editor with unsaved work is open: never free the window then.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The window was freed in the tray: the next one opens on the view the old one showed.
static FREED: AtomicBool = AtomicBool::new(false);

/// Where the window was, in screen pixels (of the window when it is not maximised).
#[derive(Serialize, Deserialize, Clone, Copy)]
struct Place {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    max: bool,
}

/// Bring the main window up (from the tray, minimised or behind other windows).
pub fn show(app: &AppHandle) {
    TURN.fetch_add(1, SeqCst);
    let win = match app.get_webview_window(LABEL) {
        Some(w) => w,
        None => match create(app) {
            Ok(w) => w,
            Err(e) => return tracing::error!("opening the main window: {e:#}"),
        },
    };
    let _ = win.show();
    let _ = win.unminimize();
    let _ = win.set_focus();
}

fn create(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let mut b = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Meme Store")
        .inner_size(1440.0, 920.0)
        .min_inner_size(960.0, 600.0)
        .visible(false);
    if FREED.swap(false, SeqCst) {
        b = b.initialization_script("window.__MEME_RESUME__ = true;");
    }
    let win = b.build()?;
    if let Some(p) = saved_place(app) {
        // Only where a screen still is (a second monitor may be gone).
        let on_screen = win.available_monitors().unwrap_or_default().iter().any(|m| {
            let (mp, ms) = (m.position(), m.size());
            let (x, y) = (p.x + 60, p.y + 12);
            x >= mp.x && x < mp.x + ms.width as i32 && y >= mp.y && y < mp.y + ms.height as i32
        });
        if on_screen && p.w >= 400 && p.h >= 300 {
            let _ = win.set_size(PhysicalSize::new(p.w, p.h));
            let _ = win.set_position(PhysicalPosition::new(p.x, p.y));
        }
        if p.max {
            let _ = win.maximize();
        }
    }
    Ok(win)
}

fn saved_place(app: &AppHandle) -> Option<Place> {
    let state = app.try_state::<AppState>()?;
    serde_json::from_str(&state.lib.get_setting(KEY_PLACE).ok()??).ok()
}

/// Keep where the window is, for the next time it is made (also after a restart).
pub fn remember(app: &AppHandle) {
    let (Some(win), Some(state)) = (app.get_webview_window(LABEL), app.try_state::<AppState>()) else { return };
    if win.is_minimized().unwrap_or(true) || !win.is_visible().unwrap_or(false) {
        return;
    }
    let max = win.is_maximized().unwrap_or(false);
    let place = match (max, saved_place(app)) {
        // Maximised: keep the size it goes back to.
        (true, Some(old)) => Place { max, ..old },
        _ => match (win.outer_position(), win.inner_size()) {
            (Ok(p), Ok(s)) => Place { x: p.x, y: p.y, w: s.width, h: s.height, max },
            _ => return,
        },
    };
    if let Ok(json) = serde_json::to_string(&place) {
        let _ = state.lib.set_setting(KEY_PLACE, &json);
    }
}

/// The window was closed: hide it in the tray now, free it later if it stays there.
pub fn hide(app: &AppHandle) {
    remember(app);
    let Some(win) = app.get_webview_window(LABEL) else { return };
    let _ = win.hide();
    let turn = TURN.fetch_add(1, SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FREE_AFTER).await;
        if TURN.load(SeqCst) != turn || BUSY.load(SeqCst) {
            return;
        }
        if let Some(win) = app.get_webview_window(LABEL) {
            if !win.is_visible().unwrap_or(true) {
                FREED.store(true, SeqCst);
                if let Err(e) = win.destroy() {
                    tracing::warn!("freeing the hidden main window: {e}");
                }
            }
        }
    });
}

/// Open the main window (from the picker).
// (async: a window can't be made from a command that runs on the main thread.)
#[tauri::command]
pub async fn main_show(app: AppHandle) {
    show(&app);
}

/// The page says whether something unsaved is open (an editor): the window is then kept.
#[tauri::command]
pub fn main_busy(busy: bool) {
    BUSY.store(busy, SeqCst);
}
