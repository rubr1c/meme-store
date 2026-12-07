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

/// What the clipboard holds, in the order a paste should prefer it.
pub enum Clip {
    /// Files copied in Explorer (or with this app's Copy).
    Files(Vec<String>),
    /// Text that is only links.
    Links(String),
    /// A picture (e.g. Copy Image in a browser or Discord), as RGBA.
    Image { width: u32, height: u32, rgba: Vec<u8> },
    Text(String),
    Empty,
}

pub fn read() -> Result<Clip> {
    #[cfg(windows)]
    if clipboard_win::is_format_avail(clipboard_win::formats::CF_HDROP) {
        let files: Vec<String> = clipboard_win::get_clipboard(clipboard_win::formats::FileList)
            .map_err(|e| anyhow!("reading copied files: {e}"))?;
        if !files.is_empty() {
            return Ok(Clip::Files(files));
        }
    }
    let mut cb = arboard::Clipboard::new()?;
    let text = cb.get_text().ok().filter(|t| !t.trim().is_empty());
    if let Some(t) = &text {
        if meme_fetch::is_only_links(t) {
            return Ok(Clip::Links(t.clone()));
        }
    }
    if let Ok(img) = cb.get_image() {
        return Ok(Clip::Image { width: img.width as u32, height: img.height as u32, rgba: img.bytes.into_owned() });
    }
    Ok(text.map(Clip::Text).unwrap_or(Clip::Empty))
}
