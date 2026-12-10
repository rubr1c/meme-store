//! Quick-picker: a small always-on-top window opened by a global hotkey from any app. Type,
//! pick a meme, and it is copied (and pasted into the app you were in, if wanted).

use crate::state::{AppState, CmdError, CmdResult};
use meme_core::models::Kind;
use meme_discord::sync::{self, LinkResult};
use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub const LABEL: &str = "picker";
pub const DEFAULT_HOTKEY: &str = "Ctrl+Shift+Space";
const KEY_HOTKEY: &str = "picker_hotkey";
const KEY_AUTOPASTE: &str = "picker_autopaste";
const RECENT_MAX: i64 = 40;
/// How long a pick waits for a Discord link before copying the file instead.
const LINK_WAIT: Duration = Duration::from_secs(3);

/// The window that was in front before the picker opened (a Windows HWND), to paste into.
#[cfg(windows)]
static PREVIOUS: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[derive(Serialize)]
pub struct PickerSettings {
    hotkey: String,
    autopaste: bool,
}

/// Create the (hidden) picker window and register the hotkey. Called once at startup.
pub fn setup(app: &AppHandle, lib: &meme_core::Library) {
    if let Err(e) = create_window(app) {
        tracing::error!("creating the picker window: {e:#}");
        return;
    }
    let hotkey = lib.get_setting(KEY_HOTKEY).ok().flatten().unwrap_or_else(|| DEFAULT_HOTKEY.to_string());
    if let Err(e) = register(app, &hotkey) {
        tracing::warn!("picker hotkey {hotkey}: {e}");
    }
}

fn create_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let win = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Meme picker")
        .inner_size(940.0, 540.0)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .center()
        .build()?;
    // Clicking anywhere else closes it, like a menu.
    let w = win.clone();
    win.on_window_event(move |e| {
        if let WindowEvent::Focused(false) = e {
            let _ = w.hide();
        }
    });
    Ok(win)
}

fn register(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    app.global_shortcut()
        .on_shortcut(hotkey, |app, _, ev| {
            if ev.state == ShortcutState::Pressed {
                toggle(app);
            }
        })
        .map_err(|e| e.to_string())
}

/// Open the picker on the screen the mouse is on, or close it if it is already in front.
pub fn toggle(app: &AppHandle) {
    let Some(win) = app.get_webview_window(LABEL) else { return };
    if win.is_visible().unwrap_or(false) && win.is_focused().unwrap_or(false) {
        let _ = win.hide();
        return;
    }
    #[cfg(windows)]
    {
        let fg = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        PREVIOUS.store(fg as isize, std::sync::atomic::Ordering::Relaxed);
    }
    if let (Ok(cursor), Ok(size)) = (app.cursor_position(), win.outer_size()) {
        if let Ok(Some(m)) = app.monitor_from_point(cursor.x, cursor.y) {
            let (mp, ms) = (m.position(), m.size());
            let x = mp.x + (ms.width as i32 - size.width as i32) / 2;
            let y = mp.y + (ms.height as i32 - size.height as i32) / 3;
            let _ = win.set_position(tauri::PhysicalPosition::new(x, y));
        }
    }
    let _ = win.show();
    let _ = win.unminimize();
    let _ = win.set_focus();
    let _ = app.emit_to(LABEL, "picker-open", ());
}

#[tauri::command]
pub fn picker_show(app: AppHandle) {
    toggle(&app);
}

#[tauri::command]
pub fn picker_hide(app: AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.hide();
    }
}

#[tauri::command]
pub fn picker_settings(state: State<'_, AppState>) -> CmdResult<PickerSettings> {
    Ok(PickerSettings {
        hotkey: state.lib.get_setting(KEY_HOTKEY)?.unwrap_or_else(|| DEFAULT_HOTKEY.to_string()),
        autopaste: state.lib.get_setting(KEY_AUTOPASTE)?.as_deref() != Some("0"),
    })
}

/// Switch to another hotkey. If it can't be used (taken by another app, or not a valid key),
/// the old one stays.
#[tauri::command]
pub fn picker_set_hotkey(app: AppHandle, state: State<'_, AppState>, hotkey: String) -> CmdResult<String> {
    let hotkey = hotkey.trim().to_string();
    let old = state.lib.get_setting(KEY_HOTKEY)?.unwrap_or_else(|| DEFAULT_HOTKEY.to_string());
    let _ = app.global_shortcut().unregister_all();
    if let Err(e) = register(&app, &hotkey) {
        let _ = register(&app, &old);
        return Err(CmdError(format!("can't use {hotkey}: another app may already use it ({e})")));
    }
    state.lib.set_setting(KEY_HOTKEY, &hotkey)?;
    Ok(hotkey)
}

#[tauri::command]
pub fn picker_set_autopaste(state: State<'_, AppState>, on: bool) -> CmdResult<()> {
    state.lib.set_setting(KEY_AUTOPASTE, if on { "1" } else { "0" })?;
    Ok(())
}

/// The memes used lately (picked here or copied in the app), newest first.
#[tauri::command]
pub fn picker_recent(state: State<'_, AppState>) -> CmdResult<Vec<meme_core::models::ItemSummary>> {
    Ok(state.lib.recently_used(RECENT_MAX)?)
}

/// Copy the meme: its Discord link (`mode` "link"; the file if there's no link yet), the file
/// itself ("file") or a picture of it ("picture": for apps that don't take files; a video's
/// thumbnail frame). Text memes copy their text. Then close the picker and, if enabled, paste
/// into the app that was in front. Returns what was copied: "link", "file" or "text".
#[tauri::command]
pub async fn picker_pick(app: AppHandle, state: State<'_, AppState>, id: i64, mode: String) -> CmdResult<String> {
    let item = state.lib.get_item(id)?;
    let copied = if item.summary.kind == Kind::Text {
        crate::clipboard::set_text(&item.text_body)?;
        "text"
    } else {
        let client = state.discord.client();
        let picture = if mode == "picture" {
            match item.summary.kind {
                Kind::Video => item.summary.thumb_path.clone(),
                _ => item.summary.media_path.clone(),
            }
        } else {
            None
        };
        let link = if mode == "link" {
            match tokio::time::timeout(LINK_WAIT, sync::fresh_link(&state.lib, client.as_ref(), id)).await {
                Ok(Ok(LinkResult::Ready { url })) => Some(url),
                Ok(Ok(LinkResult::Uploading)) => {
                    state.jobs_notify.notify_waiters();
                    None
                }
                _ => None,
            }
        } else {
            None
        };
        match (picture, link) {
            (Some(png), _) => {
                tokio::task::spawn_blocking(move || crate::clipboard::set_image(std::path::Path::new(&png)))
                    .await
                    .map_err(|e| CmdError(e.to_string()))??;
                "picture"
            }
            (None, Some(url)) => {
                crate::clipboard::set_text(&url)?;
                "link"
            }
            (None, None) => {
                let (path, _) = state.lib.media_path(id)?.ok_or_else(|| CmdError("this meme's file is missing".into()))?;
                crate::clipboard::set_files(&[path])?;
                "file"
            }
        }
    };

    state.lib.mark_used(&[id])?;

    picker_hide(app);
    if state.lib.get_setting(KEY_AUTOPASTE)?.as_deref() != Some("0") {
        let _ = tokio::task::spawn_blocking(paste_into_previous).await;
    }
    Ok(copied.to_string())
}

/// Bring back the window that was in front before the picker and press Ctrl+V in it. Skipped
/// when that was Meme Store itself (pasting there would import the meme again).
#[cfg(windows)]
fn paste_into_previous() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LSHIFT, VK_RSHIFT, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow, SetForegroundWindow};

    let hwnd = PREVIOUS.load(std::sync::atomic::Ordering::Relaxed) as windows_sys::Win32::Foundation::HWND;
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == std::process::id() {
        return;
    }
    unsafe { SetForegroundWindow(hwnd) };
    std::thread::sleep(Duration::from_millis(120));

    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 },
        },
    };
    // Let go of Shift first (Shift+Enter picks the file), or the app sees Ctrl+Shift+V.
    let inputs = [
        key(VK_SHIFT, true),
        key(VK_LSHIFT, true),
        key(VK_RSHIFT, true),
        key(VK_CONTROL, false),
        key(b'V' as u16, false),
        key(b'V' as u16, true),
        key(VK_CONTROL, true),
    ];
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
}

#[cfg(not(windows))]
fn paste_into_previous() {}
