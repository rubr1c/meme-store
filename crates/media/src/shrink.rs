//! Make a copy of a meme that fits under a size limit (Discord's upload limit), keeping it as
//! good as the limit allows: videos are re-encoded at the bitrate that fits, GIFs get a smaller
//! palette, size and frame rate, big pictures become JPEGs, sounds become MP3s at a lower bitrate.

use crate::{command, probe_video, Ffmpeg, MediaKind};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Re-encode `src` into `dst_dir/<stem>.<ext>` so it is at most `limit` bytes.
/// Returns the new file. Tries a few times, smaller each time.
pub fn shrink_to_fit(ff: Option<&Ffmpeg>, src: &Path, kind: MediaKind, limit: u64, dst_dir: &Path, stem: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dst_dir)?;
    match kind {
        MediaKind::Video => shrink_video(ff.context("ffmpeg is needed to shrink videos")?, src, limit, &dst_dir.join(format!("{stem}.mp4"))),
        MediaKind::Gif => shrink_gif(ff.context("ffmpeg is needed to shrink GIFs")?, src, limit, &dst_dir.join(format!("{stem}.gif"))),
        MediaKind::Image => shrink_image(src, limit, &dst_dir.join(format!("{stem}.jpg"))),
        MediaKind::Audio => crate::sound::shrink(ff.context("ffmpeg is needed to shrink sounds")?, src, limit, &dst_dir.join(format!("{stem}.mp3"))),
    }
}

fn size_of(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX)
}

fn shrink_video(ff: &Ffmpeg, src: &Path, limit: u64, dst: &Path) -> Result<PathBuf> {
    let info = probe_video(ff, src)?;
    let secs = info.duration_ms.filter(|d| *d > 0).context("can't tell how long the video is")? as f64 / 1000.0;
    let mut last = 0u64;
    // Encoders overshoot a little, and the container adds a bit: aim lower, then lower again.
    for share in [0.90, 0.75, 0.60] {
        let total_kbps = limit as f64 * 8.0 / 1000.0 / secs * share;
        let audio_kbps: f64 = if total_kbps > 700.0 { 96.0 } else if total_kbps > 250.0 { 64.0 } else { 32.0 };
        let video_kbps = (total_kbps - audio_kbps).floor();
        if video_kbps < 50.0 {
            bail!("the video is too long to fit in {} MB", limit / 1_048_576);
        }
        // Fewer pixels when the bitrate is low, so it stays sharp instead of blocky.
        let height = match video_kbps as u32 {
            k if k > 3000 => 1080,
            k if k > 1400 => 720,
            k if k > 700 => 540,
            k if k > 300 => 432,
            _ => 360,
        };
        let v = format!("{video_kbps}k");
        let max = format!("{}k", (video_kbps * 1.1) as u32);
        let buf = format!("{}k", (video_kbps * 2.0) as u32);
        let a = format!("{audio_kbps}k");
        let scale = format!("scale=-2:'min({height},ih)':flags=lanczos");
        run_with_color_fix(ff, |cmd| {
            cmd.arg("-i").arg(src).args([
                "-map", "0:v:0", "-map", "0:a:0?", "-vf", &scale, "-c:v", "libx264", "-preset", "faster",
                "-b:v", &v, "-maxrate", &max, "-bufsize", &buf, "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", &a,
                "-ac", "2", "-movflags", "+faststart",
            ]);
            cmd.arg(dst);
        })?;
        last = size_of(dst);
        if last <= limit {
            return Ok(dst.to_path_buf());
        }
    }
    let _ = std::fs::remove_file(dst);
    bail!("couldn't get the video under {} MB (got {:.1} MB)", limit / 1_048_576, last as f64 / 1_048_576.0)
}

fn shrink_gif(ff: &Ffmpeg, src: &Path, limit: u64, dst: &Path) -> Result<PathBuf> {
    let mut last = 0u64;
    for (width, fps, colors) in [(480, 20, 192), (400, 15, 128), (320, 12, 96), (240, 10, 64), (180, 8, 48)] {
        let vf = format!(
            "[0:v:0]fps={fps},scale='min({width},iw)':-1:flags=lanczos"
        );
        let colors = format!("max_colors={colors}:stats_mode=diff");
        let input = |cmd: &mut std::process::Command| {
            cmd.arg("-i").arg(src);
        };
        two_pass_gif(ff, input, 1, &vf, &colors, "dither=bayer:bayer_scale=4", dst, || {})?;
        last = size_of(dst);
        if last <= limit {
            return Ok(dst.to_path_buf());
        }
    }
    let _ = std::fs::remove_file(dst);
    bail!("couldn't get the GIF under {} MB (got {:.1} MB)", limit / 1_048_576, last as f64 / 1_048_576.0)
}

/// Make a GIF in two runs: first its colours, then the pictures. In one run ffmpeg would keep
/// every frame in memory until it had seen the last one. `inputs` adds the `n` inputs, `graph`
/// makes the pictures from them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn two_pass_gif(
    ff: &Ffmpeg,
    inputs: impl Fn(&mut std::process::Command),
    n: usize,
    graph: &str,
    palettegen: &str,
    paletteuse: &str,
    dst: &Path,
    mut halfway: impl FnMut(),
) -> Result<()> {
    let colors = dst.with_extension("colors.png");
    let made = run_with_color_fix(ff, |cmd| {
        inputs(cmd);
        cmd.args(["-filter_complex", &format!("{graph},palettegen={palettegen}"), "-frames:v", "1", "-update", "1"]).arg(&colors);
    })
    .and_then(|_| {
        halfway();
        run_with_color_fix(ff, |cmd| {
            inputs(cmd);
            cmd.arg("-i").arg(&colors);
            cmd.args(["-filter_complex", &format!("{graph}[pic];[pic][{n}:v]paletteuse={paletteuse}"), "-loop", "0", "-f", "gif"]).arg(dst);
        })
    });
    let _ = std::fs::remove_file(&colors);
    made
}

fn shrink_image(src: &Path, limit: u64, dst: &Path) -> Result<PathBuf> {
    use image::codecs::jpeg::JpegEncoder;
    let img = crate::open_image(src)?;
    let mut last = 0u64;
    for (side, quality) in [(4096u32, 90u8), (3072, 85), (2048, 82), (1600, 78), (1200, 72), (960, 68), (720, 62), (540, 55)] {
        let fitted = if img.width().max(img.height()) > side { img.resize(side, side, image::imageops::FilterType::Lanczos3) } else { img.clone() };
        let rgb = fitted.to_rgb8();
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb)?;
        last = out.len() as u64;
        if last <= limit {
            std::fs::write(dst, &out)?;
            return Ok(dst.to_path_buf());
        }
    }
    bail!("couldn't get the picture under {} MB (got {:.1} MB)", limit / 1_048_576, last as f64 / 1_048_576.0)
}

/// Run ffmpeg; if a phone video's "reserved" colour tags make it fail, retry with them fixed.
pub(crate) fn run_with_color_fix(ff: &Ffmpeg, args: impl Fn(&mut std::process::Command)) -> Result<()> {
    const FIXES: [Option<&str>; 3] = [
        None,
        Some("h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"),
        Some("hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"),
    ];
    let mut first_err = String::new();
    for fix in FIXES {
        let mut cmd = command(&ff.ffmpeg);
        cmd.args(["-v", "error", "-y"]);
        if let Some(bsf) = fix {
            cmd.args(["-bsf:v", bsf]);
        }
        args(&mut cmd);
        let out = cmd.output().context("running ffmpeg")?;
        if out.status.success() {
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
    bail!("ffmpeg failed: {}", first_err.lines().last().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ffmpeg() -> Option<Ffmpeg> {
        Ffmpeg::locate(Some(Path::new("C:/tools/ffmpeg/bin")))
    }

    #[test]
    fn big_picture_becomes_a_jpeg_under_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        // Noise doesn't compress: a 2000×2000 PNG of it is several MB.
        let mut seed = 1u32;
        let img = image::RgbImage::from_fn(2000, 2000, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        });
        let src = dir.path().join("big.png");
        img.save(&src).unwrap();
        let limit = 1_048_576;
        assert!(size_of(&src) > limit);
        let out = shrink_to_fit(None, &src, MediaKind::Image, limit, &dir.path().join("out"), "big").unwrap();
        assert!(size_of(&out) <= limit, "{} bytes", size_of(&out));
        assert_eq!(out.extension().unwrap(), "jpg");
    }

    #[test]
    fn video_and_gif_fit_under_the_limit() {
        let Some(ff) = ffmpeg() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // 6 s of noisy 720p video with sound, encoded nearly lossless so it's big.
        let src = dir.path().join("clip.mp4");
        let made = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=6", "-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
            .args(["-vf", "noise=alls=40:allf=t", "-c:v", "libx264", "-crf", "8", "-c:a", "aac", "-shortest"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(made.success());
        let limit = 600 * 1024;
        assert!(size_of(&src) > limit, "test clip is {} bytes", size_of(&src));
        let out = shrink_to_fit(Some(&ff), &src, MediaKind::Video, limit, &dir.path().join("out"), "clip").unwrap();
        assert!(size_of(&out) <= limit, "video came out {} bytes", size_of(&out));
        let info = probe_video(&ff, &out).unwrap();
        assert!(info.duration_ms.unwrap() > 5500, "whole video kept");

        let gif = dir.path().join("anim.gif");
        let made = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=3", "-vf", "noise=alls=30:allf=t"])
            .arg(&gif)
            .status()
            .unwrap();
        assert!(made.success());
        let glimit = size_of(&gif) / 3;
        let out = shrink_to_fit(Some(&ff), &gif, MediaKind::Gif, glimit, &dir.path().join("out"), "anim").unwrap();
        assert!(size_of(&out) <= glimit, "gif came out {} of {} bytes", size_of(&out), glimit);
    }
}
