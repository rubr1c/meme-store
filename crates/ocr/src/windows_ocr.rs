use crate::{prepare, OcrEngine, OcrOutput};
use anyhow::{anyhow, Context, Result};
use image::DynamicImage;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine as WinOcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

/// Windows' built-in OCR (Windows.Media.Ocr). Fast, no downloads; uses the English language pack.
pub struct WindowsOcr {
    max_dim: u32,
}

fn ensure_mta() {
    // Multithreaded COM must stay up for as long as the app runs. Windows takes it down when
    // the last thread that entered it ends, and the `windows` crate keeps the WinRT factories
    // it got in statics: after that they point at freed memory and the next read crashes the
    // app (the engine is looked for on a thread that ends at once). This keeps it alive
    // without any thread having to stay in it.
    static KEEP: std::sync::Once = std::sync::Once::new();
    KEEP.call_once(|| unsafe {
        if let Ok(cookie) = CoIncrementMTAUsage() {
            std::mem::forget(cookie);
        }
    });
    // WinRT needs the thread in a COM apartment; an error just means it already is.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
}

fn engine() -> Result<WinOcrEngine> {
    ensure_mta();
    let lang = Language::CreateLanguage(&HSTRING::from("en-US"))?;
    if WinOcrEngine::IsLanguageSupported(&lang)? {
        return Ok(WinOcrEngine::TryCreateFromLanguage(&lang)?);
    }
    WinOcrEngine::TryCreateFromUserProfileLanguages()
        .context("no OCR language installed (add English in Windows Settings › Language)")
}

impl WindowsOcr {
    pub fn new() -> Result<Self> {
        let _probe = engine()?;
        let max_dim = WinOcrEngine::MaxImageDimension().unwrap_or(2600);
        Ok(Self { max_dim })
    }
}

impl OcrEngine for WindowsOcr {
    fn name(&self) -> &'static str {
        "windows"
    }

    fn recognize(&self, img: &DynamicImage) -> Result<OcrOutput> {
        // The engine object is cheap; creating it per call keeps us free of thread affinity issues.
        let engine = engine()?;
        let img = prepare(img, self.max_dim);
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let mut bgra = rgba.into_raw();
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bgra)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            w as i32,
            h as i32,
            BitmapAlphaMode::Premultiplied,
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.join().map_err(|e| anyhow!("OCR failed: {e}"))?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            let t = line.Text()?.to_string();
            if !t.trim().is_empty() {
                lines.push(t.trim().to_string());
            }
        }
        Ok(OcrOutput { text: lines.join("\n") })
    }
}
