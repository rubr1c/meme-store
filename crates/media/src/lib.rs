//! Media helpers: thumbnails, video probing/frames (via ffmpeg), perceptual hashes.

use anyhow::{anyhow, bail, Context, Result};
use image::{DynamicImage, GenericImageView, ImageReader, Rgb, RgbImage};
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod caption;
pub mod edit;
pub mod gifedit;
pub mod gifmp4;
pub mod shrink;
pub mod sound;
pub mod stretch;

pub const THUMB_SIZE: u32 = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Gif,
    Video,
    /// A sound: no picture of its own (its thumbnail is a drawing of the waveform).
    Audio,
}

/// Locations of the ffmpeg/ffprobe executables.
#[derive(Debug, Clone)]
pub struct Ffmpeg {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Ffmpeg {
    /// Look for ffmpeg in an explicit directory first, then on PATH.
    pub fn locate(dir: Option<&Path>) -> Option<Self> {
        let exe = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let candidates: Vec<PathBuf> = dir
            .map(|d| vec![d.to_path_buf()])
            .unwrap_or_default()
            .into_iter()
            .chain(std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default())
            .collect();
        for d in candidates {
            let ff = d.join(exe("ffmpeg"));
            let fp = d.join(exe("ffprobe"));
            if ff.is_file() && fp.is_file() {
                return Some(Self { ffmpeg: ff, ffprobe: fp });
            }
        }
        None
    }
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[derive(Debug, Clone, Copy, Default)]
pub struct VideoInfo {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
}

pub fn probe_video(ff: &Ffmpeg, path: &Path) -> Result<VideoInfo> {
    let out = command(&ff.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height:format=duration", "-of", "json"])
        .arg(path)
        .output()
        .context("running ffprobe")?;
    if !out.status.success() {
        bail!("ffprobe failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let stream = &v["streams"][0];
    Ok(VideoInfo {
        width: stream["width"].as_i64(),
        height: stream["height"].as_i64(),
        duration_ms: v["format"]["duration"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .map(|s| (s * 1000.0) as i64),
    })
}

/// Grab one frame of a video at `at_ms` as a JPEG, scaled to fit `max` pixels wide.
pub fn video_frame(ff: &Ffmpeg, src: &Path, at_ms: i64, dst: &Path, max: Option<u32>) -> Result<()> {
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    // Some phone/TikTok exports tag their color space as "reserved", which ffmpeg's
    // filters refuse. If the plain run fails, rewrite those tags to BT.709 and retry.
    const FIXES: [Option<&str>; 3] = [
        None,
        Some("h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"),
        Some("hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"),
    ];
    let mut first_err = String::new();
    for fix in FIXES {
        let mut cmd = command(&ff.ffmpeg);
        cmd.args(["-v", "error", "-y", "-ss", &format!("{:.3}", at_ms as f64 / 1000.0)]);
        if let Some(bsf) = fix {
            cmd.args(["-bsf:v", bsf]);
        }
        cmd.arg("-i").arg(src).args(["-frames:v", "1"]);
        if let Some(m) = max {
            cmd.args(["-vf", &format!("scale='min({m},iw)':-2")]);
        }
        let out = cmd.args(["-q:v", "4"]).arg(dst).output().context("running ffmpeg")?;
        if out.status.success() && dst.exists() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if first_err.is_empty() {
            first_err = err.clone();
        }
        if fix.is_none() && !err.contains("color space") && !err.contains("colorspace") {
            break;
        }
    }
    bail!("ffmpeg failed: {first_err}")
}

/// Frames at 10%/50%/90% (or fewer for very short clips), for OCR.
pub fn video_frames(ff: &Ffmpeg, src: &Path, duration_ms: Option<i64>, out_dir: &Path, stem: &str) -> Result<Vec<PathBuf>> {
    let dur = duration_ms.unwrap_or(0);
    let points: Vec<i64> = if dur > 1500 { vec![dur / 10, dur / 2, dur * 9 / 10] } else { vec![0] };
    let mut frames = Vec::new();
    for (i, at) in points.into_iter().enumerate() {
        let p = out_dir.join(format!("{stem}-{i}.jpg"));
        if video_frame(ff, src, at, &p, Some(1280)).is_ok() {
            frames.push(p);
        }
    }
    if frames.is_empty() {
        bail!("couldn't extract any frames");
    }
    Ok(frames)
}

pub fn open_image(path: &Path) -> Result<DynamicImage> {
    Ok(ImageReader::open(path)?.with_guessed_format()?.decode()?)
}

/// Create a JPEG thumbnail. Returns the source dimensions when known.
pub fn make_thumbnail(ff: Option<&Ffmpeg>, src: &Path, kind: MediaKind, dst: &Path) -> Result<(u32, u32)> {
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    match kind {
        MediaKind::Image | MediaKind::Gif => {
            let img = open_image(src)?;
            let dims = img.dimensions();
            save_thumb(&img, dst)?;
            Ok(dims)
        }
        MediaKind::Video => {
            let ff = ff.ok_or_else(|| anyhow!("ffmpeg not found (needed for video thumbnails)"))?;
            let info = probe_video(ff, src).unwrap_or_default();
            let at = info.duration_ms.map(|d| (d / 4).min(1500)).unwrap_or(0);
            let tmp = dst.with_extension("frame.jpg");
            let res = video_frame(ff, src, at, &tmp, None)
                .or_else(|_| video_frame(ff, src, 0, &tmp, None))
                .and_then(|_| open_image(&tmp))
                .and_then(|img| save_thumb(&img, dst));
            let _ = std::fs::remove_file(&tmp);
            res?;
            Ok((info.width.unwrap_or(0) as u32, info.height.unwrap_or(0) as u32))
        }
        MediaKind::Audio => {
            let ff = ff.ok_or_else(|| anyhow!("ffmpeg not found (needed to draw a sound)"))?;
            let tmp = dst.with_extension("wave.png");
            let res = sound::waveform(ff, src, &tmp).and_then(|_| open_image(&tmp)).and_then(|img| save_thumb(&img, dst));
            let _ = std::fs::remove_file(&tmp);
            res?;
            Ok((0, 0))
        }
    }
}

fn save_thumb(img: &DynamicImage, dst: &Path) -> Result<()> {
    let t = img.thumbnail(THUMB_SIZE, THUMB_SIZE);
    // Flatten transparency onto the app's dark background (JPEG has no alpha).
    let rgba = t.to_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    let bg = [24u16, 24, 27];
    for (x, y, p) in rgba.enumerate_pixels() {
        let a = p[3] as u16;
        let mix = |c: u8, b: u16| ((c as u16 * a + b * (255 - a)) / 255) as u8;
        out.put_pixel(x, y, Rgb([mix(p[0], bg[0]), mix(p[1], bg[1]), mix(p[2], bg[2])]));
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(dst)?);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 82).encode_image(&out)?;
    Ok(())
}

/// 64-bit gradient (dHash-style) perceptual hash; similar images differ in few bits.
pub fn perceptual_hash(img: &DynamicImage) -> i64 {
    let hasher = image_hasher::HasherConfig::new()
        .hash_size(8, 8)
        .hash_alg(image_hasher::HashAlg::Gradient)
        .to_hasher();
    let h = hasher.hash_image(img);
    let mut bytes = [0u8; 8];
    for (i, b) in h.as_bytes().iter().take(8).enumerate() {
        bytes[i] = *b;
    }
    i64::from_le_bytes(bytes)
}

pub fn hamming(a: i64, b: i64) -> u32 {
    (a ^ b).count_ones()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_and_phash() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big.png");
        let img = image::RgbaImage::from_fn(1000, 500, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 200]));
        img.save(&src).unwrap();
        let dst = dir.path().join("t/thumb.jpg");
        let dims = make_thumbnail(None, &src, MediaKind::Image, &dst).unwrap();
        assert_eq!(dims, (1000, 500));
        let t = open_image(&dst).unwrap();
        assert_eq!(t.dimensions(), (THUMB_SIZE, THUMB_SIZE / 2));

        let a = perceptual_hash(&open_image(&src).unwrap());
        let b = perceptual_hash(&t);
        assert!(hamming(a, b) <= 10, "resized copy should hash close: {}", hamming(a, b));
    }

    #[test]
    fn video_thumbnail_when_ffmpeg_available() {
        let Some(ff) = Ffmpeg::locate(None) else { return };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("clip.mp4");
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=duration=2:size=320x240:rate=10", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let info = probe_video(&ff, &src).unwrap();
        assert_eq!((info.width, info.height), (Some(320), Some(240)));
        assert!((1900..2200).contains(&info.duration_ms.unwrap()));
        let dst = dir.path().join("v.jpg");
        assert_eq!(make_thumbnail(Some(&ff), &src, MediaKind::Video, &dst).unwrap(), (320, 240));
        let frames = video_frames(&ff, &src, info.duration_ms, dir.path(), "f").unwrap();
        assert_eq!(frames.len(), 3);
    }
}
