//! Quick-picker: a small always-on-top window opened by a global hotkey from any app. Type,
//! pick a meme, and it is copied (and pasted into the app you were in, if wanted).

use crate::gifs::{gif_format, GifFormat};
use crate::state::{AppState, CmdError, CmdResult};
use meme_core::models::Kind;
use meme_discord::sync::{self, LinkResult};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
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

/// Unused this long, the hidden picker's window is freed. With the main window freed too
/// (see `mainwin`), nothing of the web engine is left running in the tray: that is most of the
/// app's memory. The next press of the shortcut makes a new window, which takes a moment longer
/// than showing a hidden one (0.4 s measured), so this only happens after five quiet minutes.
fn free_after() -> Duration {
    // (`MEME_STORE_PICKER_IDLE=<seconds>` for test runs.)
    let secs = std::env::var("MEME_STORE_PICKER_IDLE").ok().and_then(|s| s.parse().ok()).unwrap_or(5 * 60);
    Duration::from_secs(secs)
}

/// Bumped on every show and hide, so an old "free it later" knows it is out of date.
static TURN: AtomicU64 = AtomicU64::new(0);
/// A new window is loading its page: it is shown as soon as the page says it is ready.
static WAITING: AtomicBool = AtomicBool::new(false);

/// Register the hotkey and, unless the app starts hidden with Windows, make the (hidden)
/// picker window so that the first press shows it at once. Called once at startup.
pub fn setup(app: &AppHandle, lib: &meme_core::Library, ready_now: bool) {
    if ready_now {
        match create_window(app) {
            Ok(_) => rest_later(app),
            Err(e) => tracing::error!("creating the picker window: {e:#}"),
        }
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
            if w.is_visible().unwrap_or(false) {
                let _ = w.hide();
                let _ = w.emit_to(LABEL, "picker-closed", ());
                rest_later(w.app_handle());
            }
        }
    });
    Ok(win)
}

/// The picker was hidden: free its window if it is not used again for a long time.
fn rest_later(app: &AppHandle) {
    let turn = TURN.fetch_add(1, SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(free_after()).await;
        if TURN.load(SeqCst) != turn || WAITING.load(SeqCst) {
            return;
        }
        if let Some(win) = app.get_webview_window(LABEL) {
            if !win.is_visible().unwrap_or(true) {
                tracing::debug!("freeing the unused picker window");
                if let Err(e) = win.destroy() {
                    tracing::warn!("freeing the picker window: {e}");
                }
            }
        }
    });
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
    let existing = app.get_webview_window(LABEL);
    if let Some(win) = &existing {
        if win.is_visible().unwrap_or(false) && win.is_focused().unwrap_or(false) {
            let _ = win.hide();
            rest_later(app);
            return;
        }
    }
    // The window to paste into afterwards: the one in front now, before the picker is.
    #[cfg(windows)]
    {
        let fg = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        PREVIOUS.store(fg as isize, std::sync::atomic::Ordering::Relaxed);
    }
    TURN.fetch_add(1, SeqCst);
    match existing {
        Some(win) => present(app, &win, true),
        // Freed, or never made (started hidden): make it, and show it when its page is ready
        // (or after two seconds whatever happens, so the shortcut never does nothing).
        None => {
            if WAITING.swap(true, SeqCst) {
                return;
            }
            tracing::debug!("making the picker window");
            if let Err(e) = create_window(app) {
                WAITING.store(false, SeqCst);
                return tracing::error!("creating the picker window: {e:#}");
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                show_when_ready(&app);
            });
        }
    }
}

/// The new window's page is ready (or took too long): show it, once.
fn show_when_ready(app: &AppHandle) {
    if WAITING.swap(false, SeqCst) {
        tracing::debug!("the picker window is ready");
        if let Some(win) = app.get_webview_window(LABEL) {
            // Its page has only just loaded the memes: no need to tell it to again.
            present(app, &win, false);
        }
    }
}

/// The picker's page has loaded its memes.
#[tauri::command]
pub fn picker_ready(app: AppHandle) {
    show_when_ready(&app);
}

/// Put the picker on the screen the mouse is on, in front, with the keyboard.
fn present(app: &AppHandle, win: &WebviewWindow, announce: bool) {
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
    if announce {
        let _ = app.emit_to(LABEL, "picker-open", ());
    }
}

// (async: a window can't be made from a command that runs on the main thread, it never returns.)
#[tauri::command]
pub async fn picker_show(app: AppHandle) {
    toggle(&app);
}

#[tauri::command]
pub fn picker_hide(app: AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.hide();
        rest_later(&app);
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
/// thumbnail frame). "gif" sends a video as a GIF. GIFs go in the format the app you came from plays (see `gif_format`).
/// Text memes copy their text, sounds always go as the file. Then close the picker and, if enabled, paste into the app that
/// was in front. Returns what was copied: "link", "file", "mp4", "picture" or "text".
#[tauri::command]
pub async fn picker_pick(app: AppHandle, state: State<'_, AppState>, id: i64, mode: String) -> CmdResult<String> {
    let item = state.lib.get_item(id)?;
    let target = paste_target();
    let as_gif = item.summary.kind == Kind::Gif || (item.summary.kind == Kind::Video && mode == "gif");
    let copied = if item.summary.kind == Kind::Text {
        crate::clipboard::set_text(&item.text_body)?;
        "text"
    } else if item.summary.kind == Kind::Audio {
        // Always the file, under its own name: chat apps play a sound file, and show a link
        // to one as plain text.
        crate::clipboard::set_files(&[crate::commands::named_sound(&state.lib, id)?])?;
        "file"
    } else if let (true, format @ (GifFormat::Mp4 | GifFormat::WhatsApp)) = (as_gif, gif_format(target, &mode)) {
        let mp4 = crate::gifs::meme_as_mp4(&state, id).await?;
        let file = if format == GifFormat::WhatsApp { crate::gifs::for_whatsapp(&state.lib, &mp4)? } else { mp4 };
        crate::clipboard::set_files(&[file])?;
        "mp4"
    } else if as_gif && item.summary.kind == Kind::Video {
        crate::clipboard::set_files(&[crate::gifs::video_as_gif(&state, id, target).await?])?;
        "file"
    } else {
        // Apps other than Discord get the GIF itself: a link is only text there.
        let mode = match mode.as_str() {
            _ if as_gif && gif_format(target, &mode) == GifFormat::Gif => "file".to_string(),
            "gif" => "link".to_string(), // pictures stay pictures
            _ => mode,
        };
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
    finish_pick(app, &state).await?;
    Ok(copied.to_string())
}

/// After something was copied: close the picker and, if enabled, paste. If the picker was
/// closed in the meantime (Esc, or a click elsewhere), it stays a copy.
pub async fn finish_pick(app: AppHandle, state: &AppState) -> CmdResult<()> {
    let open = app.get_webview_window(LABEL).is_some_and(|w| w.is_visible().unwrap_or(false));
    picker_hide(app);
    if open && state.lib.get_setting(KEY_AUTOPASTE)?.as_deref() != Some("0") {
        let _ = tokio::task::spawn_blocking(paste_into_previous).await;
    }
    Ok(())
}

/// The kind of app a pick will be pasted into.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    // The picker's hints are the same for both.
    #[serde(rename = "chat")]
    WhatsApp,
    #[serde(rename = "chat")]
    Telegram,
    Discord,
    Other,
    /// No app, or Meme Store itself.
    Unknown,
}

/// For the picker's hints: what it was opened from.
#[tauri::command]
pub fn picker_target() -> Target {
    paste_target()
}

#[cfg(windows)]
pub fn paste_target() -> Target {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowTextW, GetWindowThreadProcessId, IsWindow};

    let hwnd = PREVIOUS.load(std::sync::atomic::Ordering::Relaxed) as windows_sys::Win32::Foundation::HWND;
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        return Target::Unknown;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == std::process::id() {
        return Target::Unknown;
    }
    let mut buf = [0u16; 1024];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    let mut exe = String::new();
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !process.is_null() {
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0 {
                exe = String::from_utf16_lossy(&buf[..len as usize]);
            }
            CloseHandle(process);
        }
    }
    target_of(&exe, &title)
}

#[cfg(not(windows))]
pub fn paste_target() -> Target {
    Target::Unknown
}

/// Which app a window is, from its program and (for sites in a browser) its title.
fn target_of(exe: &str, title: &str) -> Target {
    const BROWSERS: [&str; 14] = [
        "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "zen", "librewolf", "chromium", "waterfox", "thorium", "floorp",
        // Store apps share this one; their title is the app's name.
        "applicationframehost",
    ];
    let name = exe.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if name.starts_with("whatsapp") {
        return Target::WhatsApp;
    }
    if name.starts_with("telegram") || name == "ayugram" {
        return Target::Telegram;
    }
    if name.starts_with("discord") || name == "vesktop" {
        return Target::Discord;
    }
    if BROWSERS.contains(&name) {
        // Unread counts come first: "(3) WhatsApp", "• Discord | #memes".
        let title = title.trim_start_matches(|c: char| !c.is_alphabetic());
        if title.starts_with("WhatsApp") {
            return Target::WhatsApp;
        }
        if title.starts_with("Telegram") {
            return Target::Telegram;
        }
        if title.starts_with("Discord") {
            return Target::Discord;
        }
    }
    Target::Other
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_app_it_was_opened_from() {
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        for (exe, title, expected) in [
            (chrome, "WhatsApp - Google Chrome", Target::WhatsApp),
            (chrome, "(3) WhatsApp - Google Chrome", Target::WhatsApp),
            (r"C:\Program Files\Mozilla Firefox\firefox.exe", "(12) WhatsApp — Mozilla Firefox", Target::WhatsApp),
            (chrome, "Telegram Web - Google Chrome", Target::Telegram),
            (chrome, "• Discord | #memes | edit - Google Chrome", Target::Discord),
            (chrome, "How to use WhatsApp on a PC - Google Chrome", Target::Other),
            (chrome, "Instagram • Messages - Google Chrome", Target::Other),
            (r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop\WhatsApp.Root.exe", "", Target::WhatsApp),
            (r"C:\Windows\System32\ApplicationFrameHost.exe", "WhatsApp", Target::WhatsApp),
            (r"D:\Telegram Desktop\Telegram.exe", "Mum", Target::Telegram),
            (r"C:\Users\me\AppData\Local\Discord\app-1.0\Discord.exe", "#memes | edit - Discord", Target::Discord),
            (r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe", "discord.rs - meme-store", Target::Other),
            ("", "", Target::Other),
        ] {
            assert_eq!(target_of(exe, title), expected, "{exe} | {title}");
        }
    }
}
