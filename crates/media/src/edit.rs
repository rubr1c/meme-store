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

/// The clips to keep, in the order they play: clamped to the video, slivers dropped, and a clip
/// that carries straight on from the one before joined to it. Clips may repeat footage (a
/// trimmed clip can reach into its neighbour's part), so they are never sorted or merged.
pub fn clean_parts(keep: &[(i64, i64)], duration_ms: i64) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = Vec::with_capacity(keep.len());
    for &(a, b) in keep {
        let (a, b) = (a.max(0), b.min(duration_ms));
        if b - a < MIN_PART_MS {
            continue;
        }
        match out.last_mut() {
            Some(last) if (a - last.1).abs() <= 20 => last.1 = b,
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

/// Limits (`-maxrate`, `-bufsize`) so a result is never bigger per second than the original: it
/// shouldn't grow past Discord's limit or take longer to upload than the original did.
pub(crate) fn bitrate_cap(ff: &Ffmpeg, path: &Path, audio: bool) -> Option<(String, String)> {
    let b = bitrate(ff, path).filter(|b| *b > 200_000)?;
    let video = b.saturating_sub(if audio { 160_000 } else { 0 }).max(300_000);
    Some((video.to_string(), (video * 2).to_string()))
}

fn secs(ms: i64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// A rectangle of the picture to keep, in pixels of the video as it is shown (after rotation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Crop {
    /// The ffmpeg filter. Sizes are made even (x264 needs that) and the box is kept inside the
    /// picture, whatever the numbers say.
    fn filter(&self) -> String {
        let w = (self.w.max(16)) & !1;
        let h = (self.h.max(16)) & !1;
        let (x, y) = (self.x & !1, self.y & !1);
        format!("crop=w='min({w}\\,iw)':h='min({h}\\,ih)':x='min({x}\\,iw-ow)':y='min({y}\\,ih-oh)'")
    }
}

/// What to make of a video: the clips to keep (ms, in play order), sound, crop and speed.
#[derive(Debug, Clone)]
pub struct Edit {
    pub keep: Vec<(i64, i64)>,
    pub mute: bool,
    pub crop: Option<Crop>,
    /// 0.25..=4; 1 = as it was.
    pub speed: f64,
}

/// `atempo` only goes from 0.5 to 2 per step, so chain steps for other speeds.
fn atempo(speed: f64) -> String {
    let mut s = speed;
    let mut steps = Vec::new();
    while s > 2.0 {
        steps.push("atempo=2".to_string());
        s /= 2.0;
    }
    while s < 0.5 {
        steps.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    steps.push(format!("atempo={s:.4}"));
    steps.join(",")
}

/// Write an MP4 of `src` with only the kept clips, joined in order, cropped and sped up as
/// asked. `progress` gets 0.0..=1.0 as ffmpeg works.
pub fn cut_video(ff: &Ffmpeg, src: &Path, edit: &Edit, dst: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
    let info = probe_video(ff, src)?;
    let duration = info.duration_ms.filter(|d| *d > 0).context("can't tell how long the video is")?;
    let parts = clean_parts(&edit.keep, duration);
    if parts.is_empty() {
        bail!("nothing is left to keep");
    }
    let speed = if edit.speed.is_finite() { edit.speed.clamp(0.25, 4.0) } else { 1.0 };
    let sped = (speed - 1.0).abs() > 0.001;
    let crop = edit.crop;
    let audio = !edit.mute && has_audio(ff, src)?;
    let total_ms = (parts.iter().map(|(a, b)| b - a).sum::<i64>() as f64 / speed).max(1.0);
    let cap = bitrate_cap(ff, src, audio);
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }

    let n = parts.len();
    let done = run_with_progress(ff, total_ms, &mut progress, |cmd, fix| {
        for &(a, b) in &parts {
            if let Some(bsf) = fix {
                cmd.args(["-bsf:v", bsf]);
            }
            cmd.args(["-ss", &secs(a), "-t", &secs(b - a), "-i"]).arg(src);
        }
        if n == 1 && crop.is_none() && !sped {
            cmd.args(["-map", "0:v:0"]);
            if audio {
                cmd.args(["-map", "0:a:0"]);
            }
        } else {
            // Join the clips (if more than one), then crop and change the speed.
            let mut graph = String::new();
            let (vin, ain) = if n == 1 {
                ("[0:v:0]".to_string(), "[0:a:0]".to_string())
            } else {
                for i in 0..n {
                    graph.push_str(&format!("[{i}:v:0]"));
                    if audio {
                        graph.push_str(&format!("[{i}:a:0]"));
                    }
                }
                graph.push_str(&format!("concat=n={n}:v=1:a={}[vj]", u8::from(audio)));
                if audio {
                    graph.push_str("[aj]");
                }
                graph.push(';');
                ("[vj]".to_string(), "[aj]".to_string())
            };
            let mut vf: Vec<String> = Vec::new();
            if let Some(c) = crop {
                vf.push(c.filter());
            }
            if sped {
                vf.push(format!("setpts=PTS/{speed:.4}"));
            }
            // The frames come out of the decoder upright, but a phone clip's "rotate" tag
            // rides along through the graph and would turn the edit sideways: drop it.
            vf.push("sidedata=delete:type=DISPLAYMATRIX".into());
            graph.push_str(&format!("{vin}{}[v]", vf.join(",")));
            if audio {
                let af = if sped { atempo(speed) } else { "anull".into() };
                graph.push_str(&format!(";{ain}{af}[a]"));
            }
            cmd.args(["-filter_complex", &graph, "-map", "[v]"]);
            if audio {
                cmd.args(["-map", "[a]"]);
            }
        }
        cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-pix_fmt", "yuv420p"]);
        cmd.args(["-metadata:s:v:0", "rotate=0"]);
        if let Some((max, buf)) = &cap {
            cmd.args(["-maxrate", max, "-bufsize", buf]);
        }
        if audio {
            cmd.args(["-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
        } else {
            cmd.arg("-an");
        }
        cmd.args(["-movflags", "+faststart"]).arg(dst);
    });
    if done.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    done
}

/// Run ffmpeg with what `args` adds, telling `progress` (0.0..=1.0) how far it is. If a phone
/// video's "reserved" colour tags make it fail, it runs again with a fix for `args` to put
/// before the video's `-i`.
pub(crate) fn run_with_progress(
    ff: &Ffmpeg,
    total_ms: f64,
    progress: &mut impl FnMut(f32),
    args: impl Fn(&mut std::process::Command, Option<&str>),
) -> Result<()> {
    let mut first_err = String::new();
    for fix in COLOR_FIXES {
        let mut cmd = command(&ff.ffmpeg);
        cmd.args(["-v", "error", "-y", "-nostats", "-progress", "pipe:1"]);
        args(&mut cmd, fix);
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
                    progress(((us as f64 / 1000.0) / total_ms).clamp(0.0, 0.99) as f32);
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
    bail!("ffmpeg failed: {}", first_err.lines().last().unwrap_or_default())
}

/// A strip of `frames` small pictures across the video, for the editor's timeline. `exact`: not
/// the nearest keyframe but the frame itself (slower; for GIFs made into MP4s, which have few).
/// Every picture is `tile_w`×`tile_h` (cropped to fill), so the strip can be stretched evenly.
#[allow(clippy::too_many_arguments)]
pub fn filmstrip(ff: &Ffmpeg, src: &Path, duration_ms: i64, exact: bool, frames: u32, tile_w: u32, tile_h: u32, dst: &Path) -> Result<()> {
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
            if !exact {
                // Only the keyframe at or before each point is decoded: close enough.
                cmd.args(["-noaccurate_seek", "-skip_frame", "nokey"]);
            }
            cmd.args(["-ss", &secs(at), "-i"]).arg(src);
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
    fn clips_keep_their_play_order() {
        // Play order is kept, footage may repeat, and a clip that carries on is joined.
        assert_eq!(
            clean_parts(&[(5000, 7000), (-10, 1000), (1000, 2000), (9000, 99_000), (3000, 3010), (1500, 2500)], 10_000),
            vec![(5000, 7000), (0, 2000), (9000, 10_000), (1500, 2500)]
        );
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
        cut_video(&ff, &src, &Edit { keep: vec![(6000, 8000), (1000, 3000)], mute: false, crop: None, speed: 1.0 }, &out, |p| seen.push(p)).unwrap();
        let d = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((3900..=4150).contains(&d), "joined length {d} ms");
        assert!(has_audio(&ff, &out).unwrap());
        assert_eq!(seen.last(), Some(&1.0));
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "progress only goes up");

        // A trim without the sound.
        let out = dir.path().join("trim.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(2500, 7500)], mute: true, crop: None, speed: 1.0 }, &out, |_| {}).unwrap();
        let d = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((4900..=5100).contains(&d), "trimmed length {d} ms");
        assert!(!has_audio(&ff, &out).unwrap());

        // Nothing kept is an error, and leaves no file behind.
        let out = dir.path().join("none.mp4");
        assert!(cut_video(&ff, &src, &Edit { keep: vec![(20_000, 30_000)], mute: false, crop: None, speed: 1.0 }, &out, |_| {}).is_err());
        assert!(!out.exists());
    }

    #[test]
    fn crops_one_part_or_joined_parts() {
        let Some(ff) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());
        let size = |p: &Path| {
            let i = probe_video(&ff, p).unwrap();
            (i.width.unwrap(), i.height.unwrap())
        };

        let out = dir.path().join("one.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 2000)], mute: false, crop: Some(Crop { x: 101, y: 51, w: 201, h: 99 }), speed: 1.0 }, &out, |_| {}).unwrap();
        assert_eq!(size(&out), (200, 98), "even sizes");

        let out = dir.path().join("two.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 1000), (5000, 6000)], mute: false, crop: Some(Crop { x: 0, y: 0, w: 360, h: 360 }), speed: 1.0 }, &out, |_| {}).unwrap();
        assert_eq!(size(&out), (360, 360));
        assert!(has_audio(&ff, &out).unwrap());

        // A box past the edge is pulled back inside the picture.
        let out = dir.path().join("edge.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 1000)], mute: true, crop: Some(Crop { x: 600, y: 300, w: 900, h: 100 }), speed: 1.0 }, &out, |_| {}).unwrap();
        assert_eq!(size(&out), (640, 100));
    }

    #[test]
    fn rotated_phone_videos_come_out_upright() {
        let Some(ff) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let flat = sample(&ff, dir.path());
        // The same 640x360 frames, tagged to show turned a quarter (360x640), like a phone clip.
        let src = dir.path().join("phone.mp4");
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-display_rotation", "90", "-i"])
            .arg(&flat)
            .args(["-c", "copy"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let shown = |p: &Path| {
            let out = command(&ff.ffprobe)
                .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height:stream_side_data=rotation", "-of", "csv=p=0"])
                .arg(p)
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(",").to_string()
        };
        assert!(shown(&src).ends_with("90"), "sample is tagged: {}", shown(&src));
        for (name, edit) in [
            ("joined.mp4", Edit { keep: vec![(0, 1000), (3000, 4000)], mute: false, crop: None, speed: 1.0 }),
            ("cropped.mp4", Edit { keep: vec![(0, 1000)], mute: false, crop: Some(Crop { x: 0, y: 0, w: 360, h: 320 }), speed: 1.0 }),
            ("fast.mp4", Edit { keep: vec![(0, 2000)], mute: true, crop: None, speed: 2.0 }),
            ("trimmed.mp4", Edit { keep: vec![(1000, 2000)], mute: false, crop: None, speed: 1.0 }),
        ] {
            let out = dir.path().join(name);
            cut_video(&ff, &src, &edit, &out, |_| {}).unwrap();
            let want = if name == "cropped.mp4" { "360,320" } else { "360,640" };
            assert_eq!(shown(&out), want, "{name} should be upright with no rotate tag");
        }
    }

    #[test]
    fn speeds_up_and_slows_down_with_the_sound() {
        let Some(ff) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());
        let len = |p: &Path| probe_video(&ff, p).unwrap().duration_ms.unwrap();

        let out = dir.path().join("fast.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 4000), (6000, 8000)], mute: false, crop: None, speed: 2.0 }, &out, |_| {}).unwrap();
        assert!((2900..=3150).contains(&len(&out)), "6 s at 2x: {} ms", len(&out));
        assert!(has_audio(&ff, &out).unwrap());

        let out = dir.path().join("slow.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 2000)], mute: false, crop: None, speed: 0.5 }, &out, |_| {}).unwrap();
        assert!((3900..=4150).contains(&len(&out)), "2 s at 0.5x: {} ms", len(&out));

        // Clips may repeat footage, in any order.
        let out = dir.path().join("again.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(5000, 6000), (0, 1000), (5000, 6000)], mute: false, crop: None, speed: 1.0 }, &out, |_| {}).unwrap();
        assert!((2900..=3150).contains(&len(&out)), "three 1 s clips: {} ms", len(&out));
        assert_eq!(atempo(4.0), "atempo=2,atempo=2.0000");
    }

    #[test]
    fn filmstrip_is_one_row_of_tiles() {
        let Some(ff) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());
        let out = dir.path().join("strip.jpg");
        filmstrip(&ff, &src, 10_000, false, 12, 96, 54, &out).unwrap();
        assert_eq!(image::image_dimensions(&out).unwrap(), (96 * 12, 54));
    }
}
