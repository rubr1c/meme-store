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

/// What to make of a video: the clips to keep (ms, in play order), sound, crop, speed and effects.
#[derive(Debug, Clone)]
pub struct Edit {
    pub keep: Vec<(i64, i64)>,
    /// Freeze frames. `holds[i]` > 0 makes clip `i` a still: the picture at `keep[i].0`, shown
    /// for that many ms (of the edit's time, so the speed applies to it too). Shorter than `keep`
    /// or empty: no stills.
    pub holds: Vec<i64>,
    pub mute: bool,
    pub crop: Option<Crop>,
    /// 0.25..=4; 1 = as it was.
    pub speed: f64,
    /// A speed that changes along the video: points of (ms in the original, speed), with a
    /// smooth rise or fall between two points and the same speed before the first and after the
    /// last. Empty: `speed` everywhere. With points, `speed` is not used.
    pub curve: Vec<(i64, f64)>,
    /// Play the result backwards (the sound too), or forwards and then back.
    pub reverse: Reverse,
    /// Deep-fry, 0..=1: loud colours, grain and a rough picture.
    pub fry: f64,
    /// Bass boost, 0..=1: more bass, louder, distorted.
    pub bass: f64,
    pub zoom: Option<Zoom>,
    /// A sound laid over the result.
    pub music: Option<Music>,
}

impl Default for Edit {
    fn default() -> Self {
        Edit { keep: vec![], holds: vec![], mute: false, crop: None, speed: 1.0, curve: vec![], reverse: Reverse::No, fry: 0.0, bass: 0.0, zoom: None, music: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reverse {
    #[default]
    No,
    Back,
    ThereAndBack,
}

/// Zoom in on a point: from 1x at `from_ms` to `scale` at `to_ms` (ms of the joined clips, before
/// the speed), staying there afterwards. `x`, `y` are the point, 0..=1 across the (cropped)
/// picture; it stays where it is while the rest grows around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub from_ms: i64,
    pub to_ms: i64,
}

impl Zoom {
    pub const MOST: f64 = 6.0;

    /// How far in the picture is at `t` seconds of the joined clips, as an ffmpeg expression.
    fn expr(&self) -> String {
        let more = self.scale.clamp(1.0, Self::MOST) - 1.0;
        let (a, b) = (self.from_ms.max(0) as f64 / 1000.0, self.to_ms as f64 / 1000.0);
        if b - a < 0.02 {
            return format!("(1+{more:.4}*gte(t\\,{a:.3}))");
        }
        // Eases in and out, like the editor's preview.
        let u = format!("clip((t-{a:.3})/{:.3}\\,0\\,1)", b - a);
        format!("(1+{more:.4}*{u}*{u}*(3-2*{u}))")
    }
}

/// A sound file laid over the result: it starts `at_ms` into the result and is cut off where
/// the result ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Music {
    pub path: std::path::PathBuf,
    /// 0..=2; 1 = as loud as it is.
    pub volume: f64,
    pub at_ms: i64,
}

/// One stretch of an edit, in play order: a clip (`a`..`b` of the original), or a still (the
/// picture at `a`, held for `hold` ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seg {
    pub a: i64,
    pub b: i64,
    pub hold: i64,
}

impl Seg {
    pub fn still(&self) -> bool {
        self.hold > 0
    }
    /// How long it is in the joined clips, in ms.
    pub fn len(&self) -> i64 {
        if self.still() { self.hold } else { self.b - self.a }
    }
    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }
}

/// The longest a freeze frame may last.
pub const MAX_HOLD_MS: i64 = 30_000;

/// The edit's clips and stills in play order, cleaned up like [`clean_parts`].
pub fn segments(edit: &Edit, duration_ms: i64) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::with_capacity(edit.keep.len());
    for (i, &(a, b)) in edit.keep.iter().enumerate() {
        let hold = edit.holds.get(i).copied().unwrap_or(0);
        if hold > 0 {
            // (Not the very end: there may be no picture left to take there.)
            let a = a.clamp(0, (duration_ms - 120).max(0));
            out.push(Seg { a, b: a, hold: hold.clamp(MIN_PART_MS, MAX_HOLD_MS) });
            continue;
        }
        let (a, b) = (a.max(0), b.min(duration_ms));
        if b - a < MIN_PART_MS {
            continue;
        }
        match out.last_mut() {
            Some(last) if !last.still() && (a - last.b).abs() <= 20 => last.b = b,
            _ => out.push(Seg { a, b, hold: 0 }),
        }
    }
    out
}

/// The slowest and the fastest an edit plays.
pub const SLOWEST: f64 = 0.25;
pub const FASTEST: f64 = 4.0;

/// The speed at `ms` of the original. `points` are (ms, ln of the speed), in order.
fn speed_at(points: &[(f64, f64)], ms: f64) -> f64 {
    let i = points.partition_point(|p| p.0 <= ms);
    if i == 0 {
        return points[0].1.exp();
    }
    if i == points.len() {
        return points[i - 1].1.exp();
    }
    let ((t0, v0), (t1, v1)) = (points[i - 1], points[i]);
    let u = ((ms - t0) / (t1 - t0).max(1e-9)).clamp(0.0, 1.0);
    // Eases out of one point and into the next (the editor draws the same line).
    (v0 + (v1 - v0) * u * u * (3.0 - 2.0 * u)).exp()
}

/// How the time of the joined clips becomes the time of the result: stretches that each play
/// at one speed. A curve is followed in small steps (a new stretch for every 2% of speed).
#[derive(Debug, Clone)]
pub struct Pace {
    steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy)]
struct Step {
    /// Where it starts in the joined clips and how long it is there, in ms.
    at: f64,
    len: f64,
    /// Where it starts in the result, in ms.
    out: f64,
    speed: f64,
}

impl Pace {
    /// More steps than this make ffmpeg's command line too long.
    const MOST: usize = 250;

    /// `parts` are the clips and stills as [`segments`] gives them.
    pub fn of(edit: &Edit, parts: &[Seg]) -> Pace {
        let ok = |v: f64| if v.is_finite() { v.clamp(SLOWEST, FASTEST) } else { 1.0 };
        let mut points: Vec<(f64, f64)> = edit.curve.iter().map(|(t, v)| (*t as f64, ok(*v).ln())).collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let joined = parts.iter().map(|p| p.len() as f64).sum::<f64>();
        if points.is_empty() {
            return Pace { steps: vec![Step { at: 0.0, len: joined, out: 0.0, speed: ok(edit.speed) }] };
        }
        let mut within = 0.02f64;
        loop {
            let steps = Self::follow(&points, parts, within.ln_1p());
            if steps.len() <= Self::MOST {
                return Pace { steps };
            }
            within *= 1.5;
        }
    }

    fn follow(points: &[(f64, f64)], parts: &[Seg], within: f64) -> Vec<Step> {
        // (start, length, time it takes, the speed it began with)
        let mut raw: Vec<(f64, f64, f64, f64)> = Vec::new();
        let mut pos = 0.0;
        for part in parts {
            // A still plays at the speed of the place it was taken from.
            let (a, b) = (part.a as f64, (part.a + part.len()) as f64);
            let mut t = a;
            while t < b {
                let dt = (b - t).min(10.0);
                let speed = speed_at(points, if part.still() { a } else { t + dt / 2.0 });
                match raw.last_mut() {
                    Some(last) if (speed / last.3).ln().abs() <= within => {
                        last.1 += dt;
                        last.2 += dt / speed;
                    }
                    _ => raw.push((pos, dt, dt / speed, speed)),
                }
                pos += dt;
                t += dt;
            }
        }
        let mut out = 0.0;
        raw.into_iter()
            .map(|(at, len, takes, _)| {
                let step = Step { at, len, out, speed: len / takes };
                out += takes;
                step
            })
            .collect()
    }

    /// The one speed, if it is the same everywhere.
    pub fn flat(&self) -> Option<f64> {
        (self.steps.len() == 1).then(|| self.steps[0].speed)
    }

    /// How long the result is, in ms.
    pub fn total_ms(&self) -> f64 {
        self.steps.last().map_or(0.0, |s| s.out + s.len / s.speed)
    }

    /// When `ms` of the joined clips plays in the result.
    pub fn out_ms(&self, ms: f64) -> f64 {
        let i = self.steps.partition_point(|s| s.at <= ms).max(1) - 1;
        let s = self.steps[i];
        s.out + (ms - s.at).clamp(0.0, s.len) / s.speed
    }

    /// What of the joined clips plays at `ms` of the result.
    pub fn source_ms(&self, ms: f64) -> f64 {
        let i = self.steps.partition_point(|s| s.out <= ms).max(1) - 1;
        let s = self.steps[i];
        s.at + ((ms - s.out) * s.speed).clamp(0.0, s.len)
    }

    /// The ffmpeg filter that gives every frame its new time.
    fn setpts(&self) -> String {
        let last = self.steps.len() - 1;
        let terms: Vec<String> = self
            .steps
            .iter()
            .enumerate()
            // The last step is left open, for frames a hair past the end.
            .map(|(i, s)| format!("clip(T-{:.3}\\,0\\,{:.3})*{:.6}", s.at / 1000.0, if i == last { s.len / 1000.0 + 60.0 } else { s.len / 1000.0 }, 1.0 / s.speed))
            .collect();
        format!("setpts='({})/TB'", terms.join("+"))
    }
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

/// Write an MP4 of `src` with only the kept clips, joined in order, cropped, sped up and with the
/// effects asked for. `progress` gets 0.0..=1.0 as ffmpeg works.
pub fn cut_video(ff: &Ffmpeg, src: &Path, edit: &Edit, dst: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
    let info = probe_video(ff, src)?;
    let duration = info.duration_ms.filter(|d| *d > 0).context("can't tell how long the video is")?;
    let parts = segments(edit, duration);
    if parts.is_empty() {
        bail!("nothing is left to keep");
    }
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    let pace = Pace::of(edit, &parts);
    let own = !edit.mute && has_audio(ff, src)?;
    let music = edit.music.as_ref().filter(|m| m.volume > 0.001);
    let twice = edit.reverse == Reverse::ThereAndBack;
    let last = Finish {
        edit,
        music,
        total_ms: pace.total_ms().max(1.0) * if twice { 2.0 } else { 1.0 },
        cap: bitrate_cap(ff, src, own || music.is_some()),
    };
    if edit.reverse == Reverse::No {
        return forward(ff, src, edit, &parts, &pace, own, Some(&last), dst, &mut progress);
    }
    // Backwards: first the edit as it plays forwards, nearly lossless, then that turned around.
    let mid = dst.with_extension("fwd.mkv");
    let made = forward(ff, src, edit, &parts, &pace, own, None, &mid, &mut |p| progress(p * 0.5))
        .and_then(|()| turn_around(ff, &mid, twice, own, &last, dst, &mut |p| progress(0.5 + p * 0.5)));
    let _ = std::fs::remove_file(&mid);
    if made.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    made
}

/// What is done last, to the picture and the sound as they will play: deep-fry, the added
/// sound, bass boost, and how the file is written.
struct Finish<'a> {
    edit: &'a Edit,
    music: Option<&'a Music>,
    /// How long the result is.
    total_ms: f64,
    cap: Option<(String, String)>,
}

impl Finish<'_> {
    fn fry(&self) -> f64 {
        if self.edit.fry.is_finite() { self.edit.fry.clamp(0.0, 1.0) } else { 0.0 }
    }
    fn bass(&self) -> f64 {
        if self.edit.bass.is_finite() { self.edit.bass.clamp(0.0, 1.0) } else { 0.0 }
    }
    fn needed(&self) -> bool {
        self.fry() > 0.001 || self.bass() > 0.001 || self.music.is_some()
    }

    /// Add the last steps to the filter graph. `v` and `a` are the picture and (if there is one)
    /// the sound so far; `music` is the number of the added sound's input. Returns what to map.
    fn graph(&self, g: &mut Vec<String>, v: &str, a: Option<&str>, music: Option<usize>) -> (String, Option<String>) {
        let fry = self.fry();
        let mut vout = v.to_string();
        if fry > 0.001 {
            g.push(format!(
                "{v}eq=saturation={:.3}:contrast={:.3}:gamma={:.3},unsharp=5:5:{:.3}:5:5:0,noise=alls={:.0}:allf=t[fried]",
                1.0 + 2.0 * fry,
                1.0 + 0.8 * fry,
                1.0 + 0.15 * fry,
                3.0 * fry,
                36.0 * fry
            ));
            vout = "[fried]".into();
        }
        let mut aout = a.map(str::to_string);
        if let (Some(m), Some(k)) = (self.music, music) {
            let end = self.total_ms / 1000.0;
            let volume = if m.volume.is_finite() { m.volume.clamp(0.0, 2.0) } else { 1.0 };
            g.push(format!("[{k}:a:0]aresample=48000,aformat=channel_layouts=stereo,volume={volume:.3},adelay={}:all=1[music]", m.at_ms.max(0)));
            match &aout {
                Some(own) => g.push(format!("{own}[music]amix=inputs=2:duration=longest:normalize=0,atrim=0:{end:.3}[mixed]")),
                None => g.push(format!("[music]atrim=0:{end:.3}[mixed]")),
            }
            aout = Some("[mixed]".into());
        }
        let bass = self.bass();
        if let (Some(a), true) = (&aout, bass > 0.001) {
            // More bass, louder, and cut off flat at the top: that is the sound of it.
            g.push(format!("{a}bass=g={:.1}:f=110:w=0.8,volume={:.1}dB,asoftclip=type=hard[boosted]", 20.0 * bass, 16.0 * bass));
            aout = Some("[boosted]".into());
        }
        (vout, aout)
    }

    /// How the result is written. A deep-fried one is also squeezed harder.
    fn encode(&self, cmd: &mut std::process::Command, sound: bool) {
        let crf = (21.0 + 19.0 * self.fry()).round() as i64;
        cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", &crf.to_string(), "-pix_fmt", "yuv420p"]);
        cmd.args(["-metadata:s:v:0", "rotate=0"]);
        if let Some((max, buf)) = &self.cap {
            cmd.args(["-maxrate", max, "-bufsize", buf]);
        }
        if sound {
            cmd.args(["-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
        } else {
            cmd.arg("-an");
        }
        cmd.args(["-movflags", "+faststart"]);
    }
}

/// Render the edit as it plays forwards. With `last` that is the result; without, a nearly
/// lossless file at a fixed frame rate, for [`turn_around`].
#[allow(clippy::too_many_arguments)]
fn forward(
    ff: &Ffmpeg,
    src: &Path,
    edit: &Edit,
    parts: &[Seg],
    pace: &Pace,
    own: bool,
    last: Option<&Finish>,
    dst: &Path,
    mut progress: &mut dyn FnMut(f32),
) -> Result<()> {
    let curved = pace.flat().is_none();
    let speed = pace.flat().unwrap_or(1.0);
    let sped = curved || (speed - 1.0).abs() > 0.001;
    let stills = parts.iter().any(Seg::still);
    let zoom = edit.zoom.filter(|z| z.scale.is_finite() && z.scale > 1.001);
    let music = last.and_then(|l| l.music);
    // Along a curve the sound is made first, as a file of its own (see stretch.rs).
    let sound = if curved && own { Some(curved_sound(ff, src, parts, pace, dst)?) } else { None };
    let rate = if curved || stills || last.is_none() { frame_rate(ff, src) } else { 0.0 };
    let n = parts.len();
    let plain = n == 1 && !stills && edit.crop.is_none() && !sped && zoom.is_none() && last.is_some_and(|l| !l.needed());

    let done = run_with_progress(ff, pace.total_ms().max(1.0), &mut progress, |cmd, fix| {
        for p in parts {
            if let Some(bsf) = fix {
                cmd.args(["-bsf:v", bsf]);
            }
            // A still needs only its one picture.
            let len = if p.still() { 1000 } else { p.len() };
            cmd.args(["-ss", &secs(p.a), "-t", &secs(len), "-i"]).arg(src);
        }
        let mut inputs = n;
        let mut input = |cmd: &mut std::process::Command, path: &Path| {
            cmd.arg("-i").arg(path);
            inputs += 1;
            inputs - 1
        };
        let wav = sound.as_deref().map(|w| input(cmd, w));
        let tune = music.map(|m| input(cmd, &m.path));
        let has_sound;
        if plain {
            cmd.args(["-map", "0:v:0"]);
            if own {
                cmd.args(["-map", "0:a:0"]);
            }
            has_sound = own;
        } else {
            let mut g: Vec<String> = Vec::new();
            // The sound of the clips is joined here, unless it comes from the file made above.
            let joined_sound = own && !curved;
            for (i, p) in parts.iter().enumerate().filter(|(_, p)| p.still()) {
                let d = secs(p.hold);
                g.push(format!("[{i}:v:0]fps=fps={rate:.3},trim=end_frame=1,tpad=stop_mode=clone:stop_duration={d},trim=duration={d},setpts=PTS-STARTPTS[v{i}]"));
                if joined_sound {
                    g.push(format!("anullsrc=r=48000:cl=stereo,atrim=0:{d}[a{i}]"));
                }
            }
            let pic = |i: usize| if parts[i].still() { format!("[v{i}]") } else { format!("[{i}:v:0]") };
            let snd = |i: usize| if parts[i].still() { format!("[a{i}]") } else { format!("[{i}:a:0]") };
            let (mut v, a) = if n == 1 {
                (pic(0), snd(0))
            } else {
                let mut join = String::new();
                for i in 0..n {
                    join.push_str(&pic(i));
                    if joined_sound {
                        join.push_str(&snd(i));
                    }
                }
                join.push_str(&format!("concat=n={n}:v=1:a={}[vj]", u8::from(joined_sound)));
                if joined_sound {
                    join.push_str("[aj]");
                }
                g.push(join);
                ("[vj]".to_string(), "[aj]".to_string())
            };
            // Crop, zoom, then the speed.
            let mut vf: Vec<String> = Vec::new();
            if let Some(c) = edit.crop {
                vf.push(c.filter());
            }
            if let Some(z) = zoom {
                // The picture, grown, laid over itself so that the point stays where it is.
                let e = z.expr();
                let (x, y) = (z.x.clamp(0.0, 1.0), z.y.clamp(0.0, 1.0));
                vf.push("split[za][zb]".into());
                g.push(format!("{v}{}", vf.join(",")));
                g.push(format!("[zb]scale=w='iw*{e}':h='ih*{e}':eval=frame[zz]"));
                g.push(format!("[za][zz]overlay=x='-main_w*({e}-1)*{x:.4}':y='-main_h*({e}-1)*{y:.4}':eval=frame[zo]"));
                v = "[zo]".into();
                vf.clear();
            }
            if curved {
                // Fast parts would keep every frame and slow parts would have too few: back to
                // the video's own frame rate.
                vf.push(pace.setpts());
                vf.push(format!("fps=fps={rate:.3}"));
            } else {
                if sped {
                    vf.push(format!("setpts=PTS/{speed:.4}"));
                }
                if last.is_none() {
                    vf.push(format!("fps=fps={rate:.3}"));
                }
            }
            // The frames come out of the decoder upright, but a phone clip's "rotate" tag
            // rides along through the graph and would turn the edit sideways: drop it.
            vf.push("sidedata=delete:type=DISPLAYMATRIX".into());
            g.push(format!("{v}{}[v]", vf.join(",")));
            let mut aout = None;
            if let Some(k) = wav {
                g.push(format!("[{k}:a:0]anull[a]"));
                aout = Some("[a]");
            } else if own {
                g.push(format!("{a}{}[a]", if sped { atempo(speed) } else { "anull".into() }));
                aout = Some("[a]");
            }
            let (vmap, amap) = match last {
                Some(l) => l.graph(&mut g, "[v]", aout, tune),
                None => ("[v]".to_string(), aout.map(str::to_string)),
            };
            cmd.args(["-filter_complex", &g.join(";"), "-map", &vmap]);
            if let Some(a) = &amap {
                cmd.args(["-map", a]);
            }
            has_sound = amap.is_some();
        }
        match last {
            Some(l) => l.encode(cmd, has_sound),
            None => {
                // Many keyframes, so every piece of it can be opened quickly.
                cmd.args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "12", "-g", "15", "-pix_fmt", "yuv420p"]);
                if has_sound {
                    cmd.args(["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2"]);
                } else {
                    cmd.arg("-an");
                }
            }
        }
        cmd.arg(dst);
    });
    if let Some(wav) = &sound {
        let _ = std::fs::remove_file(wav);
    }
    if done.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    done
}

/// More pieces than this make ffmpeg's command line too long.
const MOST_PIECES: i64 = 100;

/// Turn `mid` (what [`forward`] makes without `last`) around: backwards, or (`twice`) forwards
/// and then back. ffmpeg's `reverse` keeps every picture it is given in memory, so the video
/// goes through it in short pieces, the last piece first.
fn turn_around(ff: &Ffmpeg, mid: &Path, twice: bool, sound: bool, last: &Finish, dst: &Path, mut progress: &mut dyn FnMut(f32)) -> Result<()> {
    let info = probe_video(ff, mid)?;
    let rate = frame_rate(ff, mid);
    let len_ms = info.duration_ms.filter(|d| *d > 0).context("can't tell how long the edit is")?;
    let frames = ((len_ms as f64 / 1000.0 * rate).round() as i64).max(1);
    let (w, h) = (info.width.unwrap_or(1280).max(16), info.height.unwrap_or(720).max(16));
    // About 96 MB of pictures at a time (little in the tests, so they go through many pieces).
    let room: i64 = if cfg!(test) { 6 } else { 96 };
    let per = ((room * 1024 * 1024) / (w * h * 3 / 2)).clamp(4, 300).max((frames + MOST_PIECES - 1) / MOST_PIECES);
    let pieces = (frames + per - 1) / per;
    run_with_progress(ff, last.total_ms, &mut progress, |cmd, _| {
        let mut g: Vec<String> = Vec::new();
        let mut inputs = 0usize;
        let mut order = String::new();
        let mut count = 0;
        // The whole of it: for its sound, and for the way there.
        if twice || sound {
            cmd.arg("-i").arg(mid);
            inputs += 1;
        }
        if twice {
            order.push_str("[0:v:0]");
            count += 1;
        }
        for k in (0..pieces).rev() {
            // Half a frame early, so the cuts fall between two pictures.
            let from = if k == 0 { 0.0 } else { ((k * per) as f64 - 0.5) / rate };
            let to = (((k + 1) * per) as f64 - 0.5) / rate;
            cmd.args(["-ss", &format!("{from:.5}"), "-t", &format!("{:.5}", to - from), "-i"]).arg(mid);
            g.push(format!("[{inputs}:v:0]reverse,setpts=PTS-STARTPTS[r{k}]"));
            order.push_str(&format!("[r{k}]"));
            inputs += 1;
            count += 1;
        }
        g.push(format!("{order}concat=n={count}:v=1:a=0[v]"));
        let mut aout = None;
        if sound {
            if twice {
                g.push("[0:a:0]asplit[af][ab]".into());
                g.push("[ab]areverse[ar]".into());
                g.push("[af][ar]concat=n=2:v=0:a=1[a]".into());
            } else {
                g.push("[0:a:0]areverse[a]".into());
            }
            aout = Some("[a]");
        }
        let tune = last.music.map(|m| {
            cmd.arg("-i").arg(&m.path);
            inputs
        });
        let (v, a) = last.graph(&mut g, "[v]", aout, tune);
        cmd.args(["-filter_complex", &g.join(";"), "-map", &v]);
        if let Some(a) = &a {
            cmd.args(["-map", a]);
        }
        last.encode(cmd, a.is_some());
        cmd.arg(dst);
    })
}

/// The video's frames per second (30 if ffprobe can't tell), at most 60.
fn frame_rate(ff: &Ffmpeg, path: &Path) -> f64 {
    let rate = command(&ff.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=avg_frame_rate", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()
        .and_then(|out| {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let (n, d) = text.split_once('/')?;
            Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?)
        })
        .filter(|r| r.is_finite() && *r >= 1.0)
        .unwrap_or(30.0);
    rate.min(60.0)
}

/// The sound of the joined clips, played along the curve: a WAV file next to `dst`.
fn curved_sound(ff: &Ffmpeg, src: &Path, parts: &[Seg], pace: &Pace, dst: &Path) -> Result<std::path::PathBuf> {
    use crate::stretch;
    let (raw, wav) = (dst.with_extension("sound.raw"), dst.with_extension("sound.wav"));
    // Every clip's sound is made exactly as long as the clip, so it lines up with the picture.
    // A still has no sound.
    let mut cmd = command(&ff.ffmpeg);
    cmd.args(["-v", "error", "-y", "-nostdin"]);
    let mut graph = String::new();
    let mut input = 0;
    for (i, p) in parts.iter().enumerate() {
        let d = secs(p.len());
        if p.still() {
            graph.push_str(&format!("anullsrc=r={}:cl=stereo,atrim=0:{d}[p{i}];", stretch::RATE));
        } else {
            cmd.args(["-vn", "-ss", &secs(p.a), "-t", &d, "-i"]).arg(src);
            graph.push_str(&format!("[{input}:a:0]aresample={},apad=whole_dur={d},atrim=0:{d}[p{i}];", stretch::RATE));
            input += 1;
        }
    }
    for i in 0..parts.len() {
        graph.push_str(&format!("[p{i}]"));
    }
    graph.push_str(&format!("concat=n={}:v=0:a=1[a]", parts.len()));
    cmd.args(["-filter_complex", &graph, "-map", "[a]", "-ac", "2", "-ar", &stretch::RATE.to_string(), "-f", "s16le"]).arg(&raw);
    let out = cmd.output().context("running ffmpeg")?;
    let made = (|| {
        if !out.status.success() {
            bail!("ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or_default());
        }
        let input: Vec<i16> = std::fs::read(&raw)?.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let frames = (pace.total_ms() / 1000.0 * stretch::RATE as f64).round() as usize;
        let mut file = std::io::BufWriter::new(std::fs::File::create(&wav)?);
        std::io::Write::write_all(&mut file, &stretch::wav_header(2, frames))?;
        stretch::stretch(&input, 2, frames, |secs| pace.source_ms(secs * 1000.0) / 1000.0, file)
    })();
    let _ = std::fs::remove_file(&raw);
    if made.is_err() {
        let _ = std::fs::remove_file(&wav);
    }
    made.map(|()| wav)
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

    fn segs(parts: &[(i64, i64)]) -> Vec<Seg> {
        parts.iter().map(|&(a, b)| Seg { a, b, hold: 0 }).collect()
    }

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
        cut_video(&ff, &src, &Edit { keep: vec![(6000, 8000), (1000, 3000)], mute: false, crop: None, speed: 1.0, curve: vec![], ..Default::default() }, &out, |p| seen.push(p)).unwrap();
        let d = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((3900..=4150).contains(&d), "joined length {d} ms");
        assert!(has_audio(&ff, &out).unwrap());
        assert_eq!(seen.last(), Some(&1.0));
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "progress only goes up");

        // A trim without the sound.
        let out = dir.path().join("trim.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(2500, 7500)], mute: true, crop: None, speed: 1.0, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
        let d = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((4900..=5100).contains(&d), "trimmed length {d} ms");
        assert!(!has_audio(&ff, &out).unwrap());

        // Nothing kept is an error, and leaves no file behind.
        let out = dir.path().join("none.mp4");
        assert!(cut_video(&ff, &src, &Edit { keep: vec![(20_000, 30_000)], mute: false, crop: None, speed: 1.0, curve: vec![], ..Default::default() }, &out, |_| {}).is_err());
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
        cut_video(&ff, &src, &Edit { keep: vec![(0, 2000)], mute: false, crop: Some(Crop { x: 101, y: 51, w: 201, h: 99 }), speed: 1.0, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
        assert_eq!(size(&out), (200, 98), "even sizes");

        let out = dir.path().join("two.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 1000), (5000, 6000)], mute: false, crop: Some(Crop { x: 0, y: 0, w: 360, h: 360 }), speed: 1.0, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
        assert_eq!(size(&out), (360, 360));
        assert!(has_audio(&ff, &out).unwrap());

        // A box past the edge is pulled back inside the picture.
        let out = dir.path().join("edge.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 1000)], mute: true, crop: Some(Crop { x: 600, y: 300, w: 900, h: 100 }), speed: 1.0, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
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
            ("joined.mp4", Edit { keep: vec![(0, 1000), (3000, 4000)], mute: false, crop: None, speed: 1.0, curve: vec![], ..Default::default() }),
            ("cropped.mp4", Edit { keep: vec![(0, 1000)], mute: false, crop: Some(Crop { x: 0, y: 0, w: 360, h: 320 }), speed: 1.0, curve: vec![], ..Default::default() }),
            ("fast.mp4", Edit { keep: vec![(0, 2000)], mute: true, crop: None, speed: 2.0, curve: vec![], ..Default::default() }),
            ("trimmed.mp4", Edit { keep: vec![(1000, 2000)], mute: false, crop: None, speed: 1.0, curve: vec![], ..Default::default() }),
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
        cut_video(&ff, &src, &Edit { keep: vec![(0, 4000), (6000, 8000)], mute: false, crop: None, speed: 2.0, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
        assert!((2900..=3150).contains(&len(&out)), "6 s at 2x: {} ms", len(&out));
        assert!(has_audio(&ff, &out).unwrap());

        let out = dir.path().join("slow.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 2000)], mute: false, crop: None, speed: 0.5, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
        assert!((3900..=4150).contains(&len(&out)), "2 s at 0.5x: {} ms", len(&out));

        // Clips may repeat footage, in any order.
        let out = dir.path().join("again.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(5000, 6000), (0, 1000), (5000, 6000)], mute: false, crop: None, speed: 1.0, curve: vec![], ..Default::default() }, &out, |_| {}).unwrap();
        assert!((2900..=3150).contains(&len(&out)), "three 1 s clips: {} ms", len(&out));
        assert_eq!(atempo(4.0), "atempo=2,atempo=2.0000");
    }

    #[test]
    fn a_curve_is_followed_in_steps() {
        let edit = |curve: Vec<(i64, f64)>| Edit { speed: 2.0, curve, ..Default::default() };
        // No points: the one speed.
        let pace = Pace::of(&edit(vec![]), &segs(&[(0, 4000)]));
        assert_eq!((pace.flat(), pace.total_ms()), (Some(2.0), 2000.0));
        // Points all at one speed are flat too, and `speed` is not used.
        let pace = Pace::of(&edit(vec![(0, 1.0), (4000, 1.0)]), &segs(&[(0, 4000)]));
        assert_eq!((pace.flat(), pace.total_ms()), (Some(1.0), 4000.0));

        // 1x until 1 s, a smooth rise to 4x at 3 s, 4x after it.
        let pace = Pace::of(&edit(vec![(3000, 4.0), (1000, 1.0)]), &segs(&[(0, 5000)]));
        assert!(pace.flat().is_none());
        assert!((pace.out_ms(1000.0) - 1000.0).abs() < 2.0);
        // Half way up (in steps of speed) it plays at 2x.
        assert!((speed_at(&[(1000.0, 0.0), (3000.0, 4f64.ln())], 2000.0) - 2.0).abs() < 1e-9);
        // The rise takes as long as going through it at every speed on the way.
        let rise: f64 = (0..2000).map(|i| 1.0 / speed_at(&[(1000.0, 0.0), (3000.0, 4f64.ln())], 1000.5 + i as f64)).sum();
        assert!((pace.out_ms(3000.0) - 1000.0 - rise).abs() < 1.0);
        assert!((pace.total_ms() - (1000.0 + rise + 500.0)).abs() < 1.0);
        // There and back gives the same place, and it never runs backwards.
        let mut before = -1.0;
        for ms in (0..=5000).step_by(7) {
            let out = pace.out_ms(ms as f64);
            assert!(out > before && (pace.source_ms(out) - ms as f64).abs() < 0.01, "{ms}");
            before = out;
        }
        // The speed follows the footage: a clip from the fast end plays fast wherever it is put.
        let pace = Pace::of(&edit(vec![(3000, 4.0), (1000, 1.0)]), &segs(&[(4000, 5000), (0, 1000)]));
        assert!((pace.out_ms(1000.0) - 250.0).abs() < 0.01 && (pace.total_ms() - 1250.0).abs() < 0.01);
        // A wild curve is followed in bigger steps, so the command for ffmpeg stays short.
        let wild: Vec<(i64, f64)> = (0..400).map(|i| (i * 150, if i % 2 == 0 { 0.25 } else { 4.0 })).collect();
        let pace = Pace::of(&edit(wild), &segs(&[(0, 60_000)]));
        assert!(pace.steps.len() <= Pace::MOST && pace.setpts().len() < 12_000, "{} steps", pace.steps.len());
        // Speeds outside 0.25x to 4x are pulled in.
        assert_eq!(Pace::of(&edit(vec![(0, 99.0)]), &segs(&[(0, 4000)])).total_ms(), 1000.0);
    }

    /// When the picture turns white and when the tone starts in `p`, in ms.
    fn turn_and_tone(ff: &Ffmpeg, p: &Path) -> (f64, f64) {
        let out = command(&ff.ffmpeg)
            .args(["-v", "info", "-nostats", "-i"])
            .arg(p)
            .args(["-vf", "blackdetect=d=0.2:pix_th=0.3", "-af", "silencedetect=n=-30dB:d=0.2", "-f", "null", "-"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr).to_string();
        let after = |key: &str| -> f64 {
            let rest = log.split(key).nth(1).unwrap_or_else(|| panic!("no {key} in {log}"));
            rest.split_whitespace().next().unwrap().parse::<f64>().unwrap() * 1000.0
        };
        (after("black_end:"), after("silence_end: "))
    }

    #[test]
    fn along_a_curve_the_sound_stays_with_the_picture() {
        let Some(ff) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // Black and silent for 7 s, then white with a tone for 3 s.
        let src = dir.path().join("turn.mp4");
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=black:s=320x240:r=30:d=7", "-f", "lavfi", "-i", "color=white:s=320x240:r=30:d=3"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=10"])
            .args(["-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0[v];[2:a]volume=0:enable='lt(t,7)'[a]", "-map", "[v]", "-map", "[a]"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        let (turn, tone) = turn_and_tone(&ff, &src);
        assert!((turn - 7000.0).abs() < 50.0 && (tone - 7000.0).abs() < 50.0, "the test video: {turn} {tone}");

        // Up to 4x and back down before the turn, slow motion across it; over two clips.
        let edit = Edit {
            keep: vec![(500, 4000), (4500, 10_000)],
            curve: vec![(1000, 1.0), (2500, 4.0), (3500, 4.0), (5500, 1.0), (6500, 0.5), (8000, 0.5), (9000, 2.0)],
            ..Default::default()
        };
        let pace = Pace::of(&edit, &segs(&[(500, 4000), (4500, 10_000)]));
        let out = dir.path().join("curved.mp4");
        cut_video(&ff, &src, &edit, &out, |_| {}).unwrap();
        let want = pace.out_ms(3500.0 + 2500.0);
        let (turn, tone) = turn_and_tone(&ff, &out);
        assert!((turn - want).abs() < 50.0, "the picture turns at {turn}, not {want}");
        assert!((tone - want).abs() < 50.0, "the tone starts at {tone}, not {want}");
        let len = probe_video(&ff, &out).unwrap().duration_ms.unwrap() as f64;
        assert!((len - pace.total_ms()).abs() < 80.0, "{len} ms, not {}", pace.total_ms());
        assert!(!out.with_extension("sound.wav").exists() && !out.with_extension("sound.raw").exists());

        // Without sound it needs no sound file at all.
        cut_video(&ff, &src, &Edit { mute: true, ..edit }, &out, |_| {}).unwrap();
        assert!(!has_audio(&ff, &out).unwrap());
        let len = probe_video(&ff, &out).unwrap().duration_ms.unwrap() as f64;
        assert!((len - pace.total_ms()).abs() < 80.0, "{len} ms, not {}", pace.total_ms());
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

    /// How far apart two pictures are (0 = the same, 255 = black against white).
    fn apart(a: &Path, b: &Path) -> f64 {
        let (a, b) = (crate::open_image(a).unwrap().to_rgb8(), crate::open_image(b).unwrap().to_rgb8());
        assert_eq!(a.dimensions(), b.dimensions());
        a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.as_raw().len() as f64
    }

    fn frame_at(ff: &Ffmpeg, video: &Path, ms: i64, name: &str) -> std::path::PathBuf {
        let png = video.with_file_name(format!("{name}.png"));
        crate::video_frame(ff, video, ms, &png, None).unwrap();
        png
    }

    fn frames_in(ff: &Ffmpeg, p: &Path) -> i64 {
        let out = command(&ff.ffprobe)
            .args(["-v", "error", "-select_streams", "v:0", "-count_frames", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
            .arg(p)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().trim_end_matches(',').parse().unwrap()
    }

    #[test]
    fn segments_keep_stills_apart() {
        let edit = Edit { keep: vec![(0, 1000), (1000, 1000), (1000, 2000), (2000, 3000), (9990, 9990), (5000, 5010)], holds: vec![0, 700, 0, 0, 99_000], ..Default::default() };
        assert_eq!(
            segments(&edit, 10_000),
            vec![
                Seg { a: 0, b: 1000, hold: 0 },
                Seg { a: 1000, b: 1000, hold: 700 },
                // Two clips that carry on are joined, but never across a still.
                Seg { a: 1000, b: 3000, hold: 0 },
                // Not past the last picture, and no longer than half a minute.
                Seg { a: 9880, b: 9880, hold: MAX_HOLD_MS },
            ]
        );
        // A still takes its speed from the place it was taken.
        let pace = Pace::of(&Edit { curve: vec![(0, 1.0), (4000, 1.0), (5000, 2.0)], ..Default::default() }, &[Seg { a: 0, b: 1000, hold: 0 }, Seg { a: 6000, b: 6000, hold: 1000 }]);
        assert!((pace.total_ms() - 1500.0).abs() < 0.01);
    }

    #[test]
    fn freeze_frames_hold_the_picture() {
        let Some(ff) = ffmpeg() else {
            eprintln!("ffmpeg not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());
        let len = |p: &Path| probe_video(&ff, p).unwrap().duration_ms.unwrap();
        // Two seconds, the picture at 2 s held for a second and a half, then one more second.
        let edit = Edit { keep: vec![(0, 2000), (2000, 2000), (2000, 3000)], holds: vec![0, 1500, 0], ..Default::default() };
        let out = dir.path().join("held.mp4");
        cut_video(&ff, &src, &edit, &out, |_| {}).unwrap();
        assert!((4400..=4650).contains(&len(&out)), "{} ms", len(&out));
        assert!(has_audio(&ff, &out).unwrap());
        let (a, b, c, d) = (frame_at(&ff, &out, 2300, "a"), frame_at(&ff, &out, 3300, "b"), frame_at(&ff, &out, 1000, "c"), frame_at(&ff, &out, 4300, "d"));
        assert!(apart(&a, &b) < 1.0, "the picture stands still: {}", apart(&a, &b));
        assert!(apart(&a, &c) > 4.0 && apart(&b, &d) > 4.0, "and moves before and after: {} {}", apart(&a, &c), apart(&b, &d));
        // The still is the picture from 2 s.
        let from = frame_at(&ff, &src, 2010, "from");
        assert!(apart(&a, &from) < 6.0, "{}", apart(&a, &from));
        // The sound is quiet while the picture stands still.
        let quiet = command(&ff.ffmpeg).args(["-v", "info", "-nostats", "-i"]).arg(&out).args(["-af", "silencedetect=n=-30dB:d=0.5", "-f", "null", "-"]).output().unwrap();
        let log = String::from_utf8_lossy(&quiet.stderr).to_string();
        let start: f64 = log.split("silence_start: ").nth(1).expect("a quiet part").split_whitespace().next().unwrap().parse().unwrap();
        assert!((start - 2.0).abs() < 0.15, "quiet from {start} s");

        // At twice the speed everything is half as long, the still too.
        cut_video(&ff, &src, &Edit { speed: 2.0, ..edit.clone() }, &out, |_| {}).unwrap();
        assert!((2150..=2400).contains(&len(&out)), "{} ms", len(&out));
        // Along a curve, with the sound made on the side.
        let curved = Edit { curve: vec![(0, 1.0), (3000, 2.0)], ..edit.clone() };
        let want = Pace::of(&curved, &segments(&curved, 10_000)).total_ms();
        cut_video(&ff, &src, &curved, &out, |_| {}).unwrap();
        assert!((len(&out) as f64 - want).abs() < 120.0, "{} ms, not {want}", len(&out));
        assert!(has_audio(&ff, &out).unwrap());
        // Only a still: a picture that stands for two seconds.
        cut_video(&ff, &src, &Edit { keep: vec![(5000, 5000)], holds: vec![2000], ..Default::default() }, &out, |_| {}).unwrap();
        assert!((1900..=2150).contains(&len(&out)), "{} ms", len(&out));
    }

    #[test]
    fn plays_backwards_piece_by_piece() {
        let Some(ff) = ffmpeg() else {
            eprintln!("ffmpeg not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = sample(&ff, dir.path());
        let len = |p: &Path| probe_video(&ff, p).unwrap().duration_ms.unwrap();
        let out = dir.path().join("back.mp4");
        let mut seen = Vec::new();
        cut_video(&ff, &src, &Edit { keep: vec![(2000, 5000)], reverse: Reverse::Back, ..Default::default() }, &out, |p| seen.push(p)).unwrap();
        assert!((2900..=3150).contains(&len(&out)), "{} ms", len(&out));
        // Every picture once, although it went through in pieces of 11.
        assert_eq!(frames_in(&ff, &out), 90);
        assert!(has_audio(&ff, &out).unwrap());
        assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen.last() == Some(&1.0), "progress only goes up");
        // Picture 15 of 90 backwards is picture 74 forwards, and so on.
        for (new, old) in [(500, 2000 + 2460), (1500, 2000 + 1460), (2500, 2000 + 460)] {
            let (got, same, other) = (frame_at(&ff, &out, new, "got"), frame_at(&ff, &src, old, "same"), frame_at(&ff, &src, 2000 + new, "other"));
            assert!(apart(&got, &same) < 3.5 && apart(&got, &same) * 3.0 < apart(&got, &other), "{new} ms backwards: {} against {}", apart(&got, &same), apart(&got, &other));
        }
        assert!(!out.with_extension("fwd.mkv").exists());

        // There and back, at twice the speed, without the sound.
        cut_video(&ff, &src, &Edit { keep: vec![(2000, 6000)], mute: true, speed: 2.0, reverse: Reverse::ThereAndBack, ..Default::default() }, &out, |_| {}).unwrap();
        assert!((3900..=4150).contains(&len(&out)), "{} ms", len(&out));
        assert!(!has_audio(&ff, &out).unwrap());
        // 2 s there, then back: half a second before the end it shows what was at 3 s.
        let (got, same) = (frame_at(&ff, &out, 3500, "got"), frame_at(&ff, &src, 2930, "same"));
        let other = frame_at(&ff, &src, 5000, "other");
        assert!(apart(&got, &same) * 3.0 < apart(&got, &other), "{} against {}", apart(&got, &same), apart(&got, &other));
    }

    #[test]
    fn zooms_fries_and_adds_a_sound() {
        let Some(ff) = ffmpeg() else {
            eprintln!("ffmpeg not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        // Black, with a white box near the bottom right corner; no sound.
        let src = dir.path().join("box.mp4");
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=black:size=640x360:rate=30:duration=4,drawbox=x=480:y=270:w=80:h=50:color=white:t=fill"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        let tune = dir.path().join("tune.wav");
        let ok = command(&ff.ffmpeg).args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=330:duration=10"]).arg(&tune).status().unwrap();
        assert!(ok.success());
        let pixel = |video: &Path, ms: i64, x: u32, y: u32| crate::open_image(&frame_at(&ff, video, ms, "px")).unwrap().to_rgb8().get_pixel(x, y).0[0];

        // Twice as close on the bottom right corner, between 1 s and 2 s.
        let zoom = Zoom { x: 1.0, y: 1.0, scale: 2.0, from_ms: 1000, to_ms: 2000 };
        let out = dir.path().join("zoomed.mp4");
        cut_video(&ff, &src, &Edit { keep: vec![(0, 4000)], zoom: Some(zoom), ..Default::default() }, &out, |_| {}).unwrap();
        let info = probe_video(&ff, &out).unwrap();
        assert_eq!((info.width, info.height), (Some(640), Some(360)));
        // The box was at 480..560 x 270..320; twice as big around the corner it is at 320..480 x 180..280.
        assert!(pixel(&out, 500, 400, 230) < 40 && pixel(&out, 500, 520, 295) > 200, "not zoomed yet at half a second");
        assert!(pixel(&out, 3000, 400, 230) > 200 && pixel(&out, 3000, 300, 230) < 40 && pixel(&out, 3000, 400, 300) < 40, "zoomed in at 3 s");
        // Half way it is on its way.
        assert!(pixel(&out, 1500, 440, 260) > 200 && pixel(&out, 1500, 380, 215) < 40);

        // Deep-fried, with a sound that starts after a second: quiet until then, and as long as the video.
        let edit = Edit { keep: vec![(0, 4000)], fry: 0.8, bass: 0.6, music: Some(Music { path: tune.clone(), volume: 1.0, at_ms: 1000 }), ..Default::default() };
        let out = dir.path().join("fried.mp4");
        cut_video(&ff, &src, &edit, &out, |_| {}).unwrap();
        assert!(has_audio(&ff, &out).unwrap());
        let len = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((3900..=4150).contains(&len), "{len} ms");
        let quiet = command(&ff.ffmpeg).args(["-v", "info", "-nostats", "-i"]).arg(&out).args(["-af", "silencedetect=n=-30dB:d=0.3", "-f", "null", "-"]).output().unwrap();
        let log = String::from_utf8_lossy(&quiet.stderr).to_string();
        let end: f64 = log.split("silence_end: ").nth(1).expect("quiet at first").split_whitespace().next().unwrap().parse().unwrap();
        assert!((end - 1.0).abs() < 0.1, "the sound starts at {end} s");
        // Fried: the black is no longer clean.
        let (plain, fried) = (frame_at(&ff, &src, 2000, "plain"), frame_at(&ff, &out, 2000, "fried"));
        assert!(apart(&plain, &fried) > 1.5, "{}", apart(&plain, &fried));

        // A sound over the video's own sound, and both backwards-proof: the added sound is not turned around.
        let src = sample(&ff, dir.path());
        let edit = Edit { keep: vec![(0, 3000)], reverse: Reverse::Back, music: Some(Music { path: tune, volume: 0.5, at_ms: 0 }), ..Default::default() };
        let out = dir.path().join("mixed.mp4");
        cut_video(&ff, &src, &edit, &out, |_| {}).unwrap();
        assert!(has_audio(&ff, &out).unwrap());
        let len = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((2900..=3150).contains(&len), "{len} ms");
    }
}
