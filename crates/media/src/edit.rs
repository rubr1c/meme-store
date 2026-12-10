//! Cutting videos: keep some parts, drop the rest, optionally without the sound.
//!
//! Each kept part is opened as its own input with a fast seek (`-ss` before `-i`), so ffmpeg
//! only decodes the parts that are kept, and the cuts land on the exact frame because the
//! result is re-encoded. Memes are short, so a fast x264 preset takes seconds.

use crate::{command, probe_video, Ffmpeg};
use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Stdio;

/// Phone videos with "reserved" colour tags make ffmpeg fail; these fix them (see shrink.rs).
const COLOR_FIXES: [Option<&str>; 3] = [
    None,
    Some("h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"),
    Some("hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"),
];

/// Parts shorter than this are dropped (a stray click on the timeline).
const MIN_PART_MS: i64 = 50;

/// Sort the parts to keep, clamp them to the video and join ones that touch or overlap.
pub fn clean_parts(keep: &[(i64, i64)], duration_ms: i64) -> Vec<(i64, i64)> {
    let mut parts: Vec<(i64, i64)> = keep
        .iter()
        .map(|&(a, b)| (a.max(0), b.min(duration_ms)))
        .filter(|(a, b)| b - a >= MIN_PART_MS)
        .collect();
    parts.sort_unstable();
    let mut out: Vec<(i64, i64)> = Vec::with_capacity(parts.len());
    for (a, b) in parts {
        match out.last_mut() {
            Some(last) if a <= last.1 + 20 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Does the file have a sound track?
pub fn has_audio(ff: &Ffmpeg, path: &Path) -> Result<bool> {
    let out = command(&ff.ffprobe)
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .context("running ffprobe")?;
    Ok(out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// The file's overall bitrate in bits per second, if ffprobe knows it.
fn bitrate(ff: &Ffmpeg, path: &Path) -> Option<u64> {
    let out = command(&ff.ffprobe)
        .args(["-v", "error", "-show_entries", "format=bit_rate", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn secs(ms: i64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// Write an MP4 of `src` with only the `keep` parts (ms), joined in order.
/// `progress` gets 0.0..=1.0 as ffmpeg works.
pub fn cut_video(ff: &Ffmpeg, src: &Path, keep: &[(i64, i64)], mute: bool, dst: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
    let info = probe_video(ff, src)?;
    let duration = info.duration_ms.filter(|d| *d > 0).context("can't tell how long the video is")?;
    let parts = clean_parts(keep, duration);
    if parts.is_empty() {
        bail!("nothing is left to keep");
    }
    let audio = !mute && has_audio(ff, src)?;
    let total_ms: i64 = parts.iter().map(|(a, b)| b - a).sum();
    // Never bigger per second than the original: an edit shouldn't grow past Discord's limit
    // or take longer to upload than the original did.
    let cap = bitrate(ff, src).filter(|b| *b > 200_000).map(|b| {
        let video = b.saturating_sub(if audio { 160_000 } else { 0 }).max(300_000);
        (format!("{}", video), format!("{}", video * 2))
    });
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }

    let n = parts.len();
    let mut first_err = String::new();
    for fix in COLOR_FIXES {
        let mut cmd = command(&ff.ffmpeg);
        cmd.args(["-v", "error", "-y", "-nostats", "-progress", "pipe:1"]);
        for &(a, b) in &parts {
            if let Some(bsf) = fix {
                cmd.args(["-bsf:v", bsf]);
            }
            cmd.args(["-ss", &secs(a), "-t", &secs(b - a), "-i"]).arg(src);
        }
        if n == 1 {
            cmd.args(["-map", "0:v:0"]);
            if audio {
                cmd.args(["-map", "0:a:0"]);
            }
        } else {
            let mut graph = String::new();
            for i in 0..n {
                graph.push_str(&format!("[{i}:v:0]"));
                if audio {
                    graph.push_str(&format!("[{i}:a:0]"));
                }
            }
            graph.push_str(&format!("concat=n={n}:v=1:a={}[v]", u8::from(audio)));
            if audio {
                graph.push_str("[a]");
            }
            cmd.args(["-filter_complex", &graph, "-map", "[v]"]);
            if audio {
                cmd.args(["-map", "[a]"]);
            }
        }
        cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-pix_fmt", "yuv420p"]);
        if let Some((max, buf)) = &cap {
            cmd.args(["-maxrate", max, "-bufsize", buf]);
        }
        if audio {
            cmd.args(["-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
        } else {
            cmd.arg("-an");
        }
        cmd.args(["-movflags", "+faststart"]).arg(dst);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = cmd.spawn().context("running ffmpeg")?;
        let mut stderr = child.stderr.take().context("ffmpeg stderr")?;
        // Read errors on the side so a chatty stderr can never block ffmpeg.
        let errors = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        if let Some(out) = child.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<i64>().ok()) {
                    progress(((us / 1000) as f32 / total_ms as f32).clamp(0.0, 0.99));
                }
            }
        }
        let status = child.wait()?;
        let err = errors.join().unwrap_or_default().trim().to_string();
        if status.success() {
            progress(1.0);
            return Ok(());
        }
        if first_err.is_empty() {
            first_err = err.clone();
        }
        if fix.is_none() && !err.contains("color space") && !err.contains("colorspace") {
            break;
        }
    }
    let _ = std::fs::remove_file(dst);
    bail!("ffmpeg failed: {}", first_err.lines().last().unwrap_or_default())
}

/// A strip of `frames` small pictures across the video, for the editor's timeline.
/// Every picture is `tile_w`×`tile_h` (cropped to fill), so the strip can be stretched evenly.
pub fn filmstrip(ff: &Ffmpeg, src: &Path, duration_ms: i64, frames: u32, tile_w: u32, tile_h: u32, dst: &Path) -> Result<()> {
    let n = frames.max(2) as i64;
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut graph = String::new();
    for i in 0..n {
        graph.push_str(&format!(
            "[{i}:v:0]scale={tile_w}:{tile_h}:force_original_aspect_ratio=increase:flags=fast_bilinear,crop={tile_w}:{tile_h},setsar=1[s{i}];"
        ));
    }
    for i in 0..n {
        graph.push_str(&format!("[s{i}]"));
    }
    graph.push_str(&format!("hstack=inputs={n}"));
    let mut first_err = String::new();
    for fix in COLOR_FIXES {
        let mut cmd = command(&ff.ffmpeg);
        cmd.args(["-v", "error", "-y"]);
        for i in 0..n {
            // The middle of each slice; a fast seek only decodes from the keyframe before it.
            let at = duration_ms * (2 * i + 1) / (2 * n);
            if let Some(bsf) = fix {
                cmd.args(["-bsf:v", bsf]);
            }
            // Only the keyframe at or before each point is decoded: close enough for a thumbnail.
            cmd.args(["-noaccurate_seek", "-skip_frame", "nokey", "-ss", &secs(at), "-i"]).arg(src);
        }
        cmd.args(["-filter_complex", &graph, "-frames:v", "1", "-q:v", "5"]).arg(dst);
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

    /// A 10 s test video with a beep.
    fn sample(ff: &Ffmpeg, dir: &Path) -> std::path::PathBuf {
        let src = dir.join("in.mp4");
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=10", "-f", "lavfi", "-i", "sine=frequency=440:duration=10"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        src
    }

    #[test]
    fn parts_are_sorted_clamped_and_joined() {
        assert_eq!(clean_parts(&[(5000, 7000), (-10, 1000), (990, 2000), (9000, 99_000), (3000, 3010)], 10_000), vec![(0, 2000), (5000, 7000), (9000, 10_000)]);
        assert!(clean_parts(&[(100, 120)], 10_000).is_empty());
    }

    #[test]
    fn cuts_trims_and_mutes() {
        let Some(ff) = ffmpeg() else {
            eprintln!("ffmpeg not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());

        // Two parts joined: 2 s + 2 s, with sound.
        let out = dir.path().join("cut.mp4");
        let mut seen = Vec::new();
        cut_video(&ff, &src, &[(6000, 8000), (1000, 3000)], false, &out, |p| seen.push(p)).unwrap();
        let d = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((3900..=4150).contains(&d), "joined length {d} ms");
        assert!(has_audio(&ff, &out).unwrap());
        assert_eq!(seen.last(), Some(&1.0));
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "progress only goes up");

        // A trim without the sound.
        let out = dir.path().join("trim.mp4");
        cut_video(&ff, &src, &[(2500, 7500)], true, &out, |_| {}).unwrap();
        let d = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((4900..=5100).contains(&d), "trimmed length {d} ms");
        assert!(!has_audio(&ff, &out).unwrap());

        // Nothing kept is an error, and leaves no file behind.
        let out = dir.path().join("none.mp4");
        assert!(cut_video(&ff, &src, &[(20_000, 30_000)], false, &out, |_| {}).is_err());
        assert!(!out.exists());
    }

    #[test]
    fn filmstrip_is_one_row_of_tiles() {
        let Some(ff) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());
        let out = dir.path().join("strip.jpg");
        filmstrip(&ff, &src, 10_000, 12, 96, 54, &out).unwrap();
        assert_eq!(image::image_dimensions(&out).unwrap(), (96 * 12, 54));
    }
}
