use anyhow::{anyhow, Result};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// Copy files as a file list (CF_HDROP): pasting in Discord attaches the actual files.
#[cfg(windows)]
pub fn set_files(paths: &[PathBuf]) -> Result<()> {
    let strs: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let _clip = clipboard_win::Clipboard::new_attempts(10).map_err(|e| anyhow!("clipboard busy: {e}"))?;
    clipboard_win::raw::empty().map_err(|e| anyhow!("clipboard: {e}"))?;
    clipboard_win::raw::set_file_list(&strs).map_err(|e| anyhow!("clipboard: {e}"))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn set_files(_paths: &[PathBuf]) -> Result<()> {
    Err(anyhow!("copying files is only supported on Windows"))
}

pub fn set_image(path: &Path) -> Result<()> {
    let img = meme_media::open_image(path)?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut cb = arboard::Clipboard::new()?;
    cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: Cow::Owned(img.into_raw()) })?;
    Ok(())
}

pub fn set_text(text: &str) -> Result<()> {
    arboard::Clipboard::new()?.set_text(text.to_string())?;
    Ok(())
}
