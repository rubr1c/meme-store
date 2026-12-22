//! Start with Windows: a value under the user's `Run` key that starts Meme Store hidden in the
//! tray (`--hidden`), so the picker hotkey, the bot and uploads are there after signing in.

use crate::state::CmdResult;

/// Started by Windows at sign-in: no window, only the tray.
pub const HIDDEN: &str = "--hidden";

#[cfg(windows)]
mod sys {
    use super::HIDDEN;
    use std::io;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Meme Store";

    fn command() -> io::Result<String> {
        Ok(format!("\"{}\" {HIDDEN}", std::env::current_exe()?.display()))
    }

    fn saved() -> Option<String> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN).ok()?.get_value::<String, _>(NAME).ok()
    }

    pub fn enabled() -> bool {
        saved().is_some()
    }

    pub fn set(on: bool) -> io::Result<()> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
        if on {
            return key.set_value(NAME, &command()?);
        }
        match key.delete_value(NAME) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// The app may have been installed somewhere else since the option was switched on.
    pub fn keep_current() {
        if let (Some(old), Ok(now)) = (saved(), command()) {
            if old != now && !cfg!(debug_assertions) {
                let _ = set(true);
            }
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn enabled() -> bool {
        false
    }
    pub fn set(_on: bool) -> std::io::Result<()> {
        Err(std::io::Error::other("only on Windows"))
    }
    pub fn keep_current() {}
}

pub use sys::keep_current;

#[tauri::command]
pub fn autostart_get() -> bool {
    sys::enabled()
}

#[tauri::command]
pub fn autostart_set(on: bool) -> CmdResult<bool> {
    sys::set(on).map_err(|e| anyhow::anyhow!("couldn't change the Windows startup setting: {e}"))?;
    Ok(sys::enabled())
}
