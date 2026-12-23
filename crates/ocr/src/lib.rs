//! OCR behind a small trait so engines can be swapped (Windows built-in now, ONNX models later).

#[cfg(windows)]
mod windows_ocr;


use anyhow::Result;
use image::DynamicImage;

#[derive(Debug, Clone, Default)]
pub struct OcrOutput {
    /// Recognized lines joined with '\n'.
    pub text: String,
}

pub trait OcrEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn recognize(&self, img: &DynamicImage) -> Result<OcrOutput>;
}

/// The best engine available on this machine, if any.
pub fn default_engine() -> Option<Box<dyn OcrEngine>> {
    #[cfg(windows)]
    {
        match windows_ocr::WindowsOcr::new() {
            Ok(e) => return Some(Box::new(e)),
            Err(e) => tracing::warn!("Windows OCR unavailable: {e:#}"),
        }
    }
    None
}

/// Merge text from several frames (videos), dropping repeated lines.
pub fn merge_texts(parts: &[String]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in parts {
        for line in p.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if seen.insert(line.to_lowercase()) {
                out.push(line.to_string());
            }
        }
    }
    out.join("\n")
}

/// Scale images into the size range OCR engines like best: tiny memes get upscaled,
/// huge screenshots get downscaled.
pub fn prepare(img: &DynamicImage, max_dim: u32) -> DynamicImage {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let long = w.max(h);
    let target = if long < 900 {
        (long * 2).min(1800)
    } else if long > max_dim {
        max_dim
    } else {
        return img.clone();
    };
    let scale = target as f32 / long as f32;
    img.resize(
        ((w as f32 * scale) as u32).max(1),
        ((h as f32 * scale) as u32).max(1),
        image::imageops::FilterType::CatmullRom,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_frames() {
        let m = merge_texts(&["WHEN YOU\nhello".into(), "when you\nworld".into()]);
        assert_eq!(m, "WHEN YOU\nhello\nworld");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    /// Run with MEME_OCR_SAMPLES=<dir of images> to print what the engine reads.
    #[test]
    fn reads_samples_if_provided() {
        let Ok(dir) = std::env::var("MEME_OCR_SAMPLES") else { return };
        let engine = super::default_engine().expect("engine");
        for e in walk(std::path::Path::new(&dir)) {
            let Ok(img) = image::open(&e) else { continue };
            let t0 = std::time::Instant::now();
            let out = engine.recognize(&img).unwrap();
            println!("{} ({} ms): {:?}", e.display(), t0.elapsed().as_millis(), out.text);
        }
    }

    /// The app looks for the engine on a thread that ends at once, and reads text on other
    /// threads later. When that first thread was the only one in multithreaded COM, Windows
    /// tore COM down behind it and the next read crashed the whole app (1.0.0 to 1.1.1).
    #[test]
    fn reads_after_the_thread_that_found_the_engine_is_gone() {
        let engine = std::thread::spawn(super::default_engine).join().unwrap().expect("engine");
        std::thread::sleep(std::time::Duration::from_millis(300));
        for _ in 0..2 {
            let engine = &engine;
            std::thread::scope(|s| {
                s.spawn(move || {
                    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(400, 200, image::Rgb([255, 255, 255])));
                    engine.recognize(&img).expect("reads");
                });
            });
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() { v.extend(walk(&p)); } else { v.push(p); }
        }
        v
    }
}
