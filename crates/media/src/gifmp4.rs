//! GIFs as MP4s for chat apps. WhatsApp turns a pasted .gif into a still picture; what it calls
//! a GIF is a silent MP4 with an empty `loop` box right after the first (`ftyp`) box. That box
//! is what its own checker looks for.

use crate::{command, edit, shrink::run_with_color_fix, Ffmpeg};
use anyhow::{bail, Context, Result};
use std::path::Path;

const LOOP_BOX: [u8; 12] = [0, 0, 0, 12, b'l', b'o', b'o', b'p', 0, 0, 0, 0];

/// Turn an animated GIF into a tagged MP4. See-through parts become white.
pub fn gif_to_mp4(ff: &Ffmpeg, src: &Path, dst: &Path) -> Result<()> {
    write_whole(dst, |tmp| {
        run_with_color_fix(ff, |cmd| {
            cmd.arg("-i").arg(src).args([
                "-filter_complex",
                // Even sides (H.264 needs them), on a white background of the same size. Without a
                // fixed rate ffmpeg moves frames by up to 0.3 s and forgets how long the last one
                // stays; at 50 a second every GIF time fits, and repeated frames cost next to nothing.
                "[0:v]fps=50,format=rgba,scale=trunc(iw/2+0.5)*2:trunc(ih/2+0.5)*2:flags=lanczos,split[a][b];\
                 [a]drawbox=x=0:y=0:w=iw:h=ih:color=white@1:t=fill:replace=1[white];[white][b]overlay=format=auto,format=yuv420p",
                "-an", "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-movflags", "+faststart", "-f", "mp4",
            ]);
            cmd.arg(tmp);
        })?;
        tag(tmp)
    })
}

/// Longest video that is turned into a GIF.
pub const GIF_MAX_MS: i64 = 60_000;

/// Turn a video into a tagged MP4 without sound, small enough for a chat app.
pub fn video_to_gif_mp4(ff: &Ffmpeg, src: &Path, dst: &Path) -> Result<()> {
    write_whole(dst, |tmp| {
        run_with_color_fix(ff, |cmd| {
            cmd.arg("-i").arg(src).args([
                "-map", "0:v:0", "-an", "-sn", "-dn",
                // At most 720 on the long side; H.264 needs even sides.
                "-vf", "scale='trunc(iw*min(1,720/max(iw,ih))/2)*2':'trunc(ih*min(1,720/max(iw,ih))/2)*2':flags=lanczos,format=yuv420p",
                "-fpsmax", "30", "-c:v", "libx264", "-preset", "veryfast", "-crf", "23",
                // WhatsApp takes these up to 16 MB: a minute at this rate fits.
                "-maxrate", "1800k", "-bufsize", "3600k", "-movflags", "+faststart", "-f", "mp4",
            ]);
            cmd.arg(tmp);
        })?;
        tag(tmp)
    })
}

/// A video as a real `.gif` with its own colours: at most `width` wide, `fps` pictures a second,
/// no sound. `halfway` is called once the colours are chosen.
pub fn video_to_gif(ff: &Ffmpeg, src: &Path, dst: &Path, width: u32, fps: u32, halfway: impl FnMut()) -> Result<()> {
    let graph = format!("[0:v:0]fps={fps},scale='min({width},iw)':-1:flags=lanczos");
    let input = |cmd: &mut std::process::Command| {
        cmd.arg("-i").arg(src);
    };
    crate::shrink::two_pass_gif(ff, input, 1, &graph, "stats_mode=diff", "dither=bayer:bayer_scale=5:diff_mode=rectangle", dst, halfway)
}

/// Make a downloaded MP4 ready to paste as a GIF: no sound track, tagged.
pub fn mp4_as_gif(ff: Option<&Ffmpeg>, src: &Path, dst: &Path) -> Result<()> {
    write_whole(dst, |tmp| {
        match ff {
            Some(ff) if edit::has_audio(ff, src).unwrap_or(false) => {
                let out = command(&ff.ffmpeg)
                    .args(["-v", "error", "-y", "-i"])
                    .arg(src)
                    .args(["-map", "0:v:0", "-c", "copy", "-movflags", "+faststart", "-f", "mp4"])
                    .arg(tmp)
                    .output()
                    .context("running ffmpeg")?;
                if !out.status.success() {
                    bail!("ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr).trim());
                }
            }
            _ => {
                std::fs::copy(src, tmp)?;
            }
        }
        tag(tmp)
    })
}

/// Make the file under another name first, so a half-made one is never used.
fn write_whole(dst: &Path, make: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    if let Some(dir) = dst.parent() {
        std::fs::create_dir_all(dir)?;
    }
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dst.with_extension(format!("{}-{n}.tmp", std::process::id()));
    let made = make(&tmp).and_then(|_| Ok(std::fs::rename(&tmp, dst)?));
    if made.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    made
}

fn tag(path: &Path) -> Result<()> {
    let tagged = tag_bytes(std::fs::read(path)?)?;
    Ok(std::fs::write(path, tagged)?)
}

/// Put the `loop` box after `ftyp`. Everything behind it moves by 12 bytes, so the tables of
/// where the frames are (`stco` / `co64`) move along.
fn tag_bytes(mut data: Vec<u8>) -> Result<Vec<u8>> {
    let boxes = boxes(&data, 0, data.len())?;
    let first = match boxes.first() {
        Some(b) if &b.kind == b"ftyp" => b.end,
        _ => bail!("not an MP4"),
    };
    if boxes.iter().any(|b| &b.kind == b"loop") {
        return Ok(data);
    }
    if boxes.iter().any(|b| &b.kind == b"moof") {
        bail!("fragmented MP4s can't be tagged");
    }
    if let Some(moov) = boxes.iter().find(|b| &b.kind == b"moov") {
        shift_offsets(&mut data, moov.body, moov.end, first as u64)?;
    }
    data.splice(first..first, LOOP_BOX);
    Ok(data)
}

struct Mp4Box {
    kind: [u8; 4],
    body: usize,
    end: usize,
}

fn u32_at(d: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(d.get(at..at + 4).context("cut-off MP4")?.try_into()?))
}
fn u64_at(d: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(d.get(at..at + 8).context("cut-off MP4")?.try_into()?))
}

fn boxes(d: &[u8], mut at: usize, end: usize) -> Result<Vec<Mp4Box>> {
    let mut out = Vec::new();
    while at + 8 <= end {
        let kind: [u8; 4] = d.get(at + 4..at + 8).context("cut-off MP4")?.try_into()?;
        let (size, head) = match u32_at(d, at)? {
            0 => ((end - at) as u64, 8),
            1 => (u64_at(d, at + 8)?, 16),
            n => (n as u64, 8),
        };
        if size < head || size > (end - at) as u64 {
            bail!("damaged MP4");
        }
        out.push(Mp4Box { kind, body: at + head as usize, end: at + size as usize });
        at += size as usize;
    }
    Ok(out)
}

fn shift_offsets(d: &mut [u8], start: usize, end: usize, from: u64) -> Result<()> {
    let by = LOOP_BOX.len() as u64;
    for b in boxes(d, start, end)? {
        match &b.kind {
            b"trak" | b"mdia" | b"minf" | b"stbl" => shift_offsets(d, b.body, b.end, from)?,
            b"stco" | b"co64" => {
                let wide = &b.kind == b"co64";
                let each = if wide { 8 } else { 4 };
                let count = u32_at(d, b.body + 4)? as usize;
                if count > (b.end - b.body).saturating_sub(8) / each {
                    bail!("damaged MP4");
                }
                for i in 0..count {
                    let at = b.body + 8 + i * each;
                    if wide {
                        let v = u64_at(d, at)?;
                        if v >= from {
                            d[at..at + 8].copy_from_slice(&(v + by).to_be_bytes());
                        }
                    } else {
                        let v = u32_at(d, at)? as u64;
                        if v >= from {
                            d[at..at + 4].copy_from_slice(&u32::try_from(v + by)?.to_be_bytes());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{open_image, probe_video, video_frame};

    fn ffmpeg() -> Option<Ffmpeg> {
        Ffmpeg::locate(Some(Path::new("C:/tools/ffmpeg/bin")))
    }
    fn run(ff: &Ffmpeg, args: &[&str], out: &Path) {
        assert!(command(&ff.ffmpeg).args(["-v", "error", "-y"]).args(args).arg(out).status().unwrap().success());
    }
    fn kinds(p: &Path) -> Vec<String> {
        let d = std::fs::read(p).unwrap();
        boxes(&d, 0, d.len()).unwrap().iter().map(|b| String::from_utf8_lossy(&b.kind).into_owned()).collect()
    }
    /// A checksum of every decoded frame.
    fn frames(ff: &Ffmpeg, p: &Path) -> String {
        let out = command(&ff.ffmpeg).args(["-v", "error", "-i"]).arg(p).args(["-map", "0:v", "-f", "framemd5", "-"]).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn a_gif_becomes_a_tagged_silent_mp4() {
        let Some(ff) = ffmpeg() else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        // Odd sides, and the left half is see-through.
        let gif = dir.path().join("odd.gif");
        let vf = "testsrc2=size=101x75:rate=10:duration=1.5,format=rgba,geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='if(lt(X,50),0,255)',split[a][b];[a]palettegen=reserve_transparent=1[p];[b][p]paletteuse";
        run(&ff, &["-f", "lavfi", "-i", vf], &gif);
        let mp4 = dir.path().join("sub").join("odd.mp4");
        gif_to_mp4(&ff, &gif, &mp4).unwrap();

        assert_eq!(&kinds(&mp4)[..3], ["ftyp", "loop", "moov"]);
        let info = probe_video(&ff, &mp4).unwrap();
        assert_eq!((info.width, info.height), (Some(102), Some(76)));
        assert!((1300..=1700).contains(&info.duration_ms.unwrap()), "{info:?}");
        assert!(!edit::has_audio(&ff, &mp4).unwrap());
        assert_eq!(frames(&ff, &mp4).lines().filter(|l| !l.starts_with('#')).count(), 75);
        let png = dir.path().join("frame.png");
        video_frame(&ff, &mp4, 500, &png, None).unwrap();
        let p = open_image(&png).unwrap().to_rgb8().get_pixel(20, 40).0;
        assert!(p.iter().all(|c| *c > 240), "see-through is white, not {p:?}");
        assert_eq!(std::fs::read_dir(mp4.parent().unwrap()).unwrap().count(), 1, "no temp files left");
    }

    #[test]
    fn a_downloaded_mp4_loses_its_sound_and_keeps_every_frame() {
        let Some(ff) = ffmpeg() else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        let test = ["-f", "lavfi", "-i", "testsrc2=size=160x120:rate=10:duration=1"];
        for (name, extra) in [
            ("front", &["-movflags", "+faststart"][..]),
            ("back", &[][..]),
            ("sound", &["-f", "lavfi", "-i", "sine=duration=1", "-c:a", "aac", "-shortest"][..]),
        ] {
            let src = dir.path().join(format!("{name}.mp4"));
            run(&ff, &[&test[..], extra, &["-pix_fmt", "yuv420p"]].concat(), &src);
            let dst = dir.path().join(format!("{name}-gif.mp4"));
            mp4_as_gif(Some(&ff), &src, &dst).unwrap();
            assert_eq!(&kinds(&dst)[..2], ["ftyp", "loop"], "{name}");
            assert!(!edit::has_audio(&ff, &dst).unwrap(), "{name}");
            assert_eq!(frames(&ff, &src), frames(&ff, &dst), "{name}");
            // Doing it again adds nothing.
            let again = tag_bytes(std::fs::read(&dst).unwrap()).unwrap();
            assert_eq!(again, std::fs::read(&dst).unwrap());
        }
    }

    #[test]
    fn a_video_becomes_a_small_tagged_silent_mp4() {
        let Some(ff) = ffmpeg() else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        let flat = dir.path().join("flat.mp4");
        run(&ff, &["-f", "lavfi", "-i", "testsrc2=size=1280x718:rate=60:duration=2", "-f", "lavfi", "-i", "sine=duration=2", "-pix_fmt", "yuv420p", "-shortest"], &flat);
        // A phone clip: lying on its side, with a tag to turn it.
        let phone = dir.path().join("phone.mp4");
        run(&ff, &["-display_rotation", "90", "-i", flat.to_str().unwrap(), "-c", "copy"], &phone);
        for (src, want) in [(&flat, (720, 402)), (&phone, (402, 720))] {
            let dst = dir.path().join("out.mp4");
            video_to_gif_mp4(&ff, src, &dst).unwrap();
            assert_eq!(&kinds(&dst)[..3], ["ftyp", "loop", "moov"]);
            assert!(!edit::has_audio(&ff, &dst).unwrap());
            let png = dir.path().join("frame.png");
            video_frame(&ff, &dst, 500, &png, None).unwrap();
            assert_eq!(image::image_dimensions(&png).unwrap(), want);
            let n = frames(&ff, &dst).lines().filter(|l| !l.starts_with('#')).count();
            assert!((58..=62).contains(&n), "{n} frames: 60 a second become 30");
        }
    }

    #[test]
    fn other_or_damaged_files_are_refused() {
        assert!(tag_bytes(b"GIF89a not an mp4 at all".to_vec()).is_err());
        assert!(tag_bytes(Vec::new()).is_err());
        assert!(tag_bytes([&[0, 0, 0, 16][..], b"ftypisom\0\0\0\0", &[0, 0, 9, 9], b"moov"].concat()).is_err());
    }

    #[test]
    fn a_video_becomes_a_real_gif() {
        let Some(ff) = Ffmpeg::locate(None) else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        let ok = std::process::Command::new(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30:duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(ok.success());
        let out = dir.path().join("clip.gif");
        let mut half = 0;
        video_to_gif(&ff, &video, &out, 200, 20, || half += 1).unwrap();
        assert_eq!(half, 1);
        let img = crate::open_image(&out).unwrap();
        assert_eq!((img.width(), img.height()), (200, 150));
        let ms = crate::gifedit::duration_ms(&out).unwrap();
        assert!((1900..=2100).contains(&ms), "{ms} ms");
        assert!(!out.with_extension("colors.png").exists());
        // Never made bigger than it is.
        video_to_gif(&ff, &video, &out, 4000, 25, || {}).unwrap();
        assert_eq!(crate::open_image(&out).unwrap().width(), 320);
    }
}
