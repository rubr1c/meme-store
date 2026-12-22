//! Sounds: the picture a sound is shown as, the sound of a video as its own file, and a
//! smaller copy for upload limits.

use crate::{command, probe_video, Ffmpeg};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Size of the waveform picture (the thumbnail of a sound).
pub const WAVE_SIZE: (u32, u32) = (512, 288);

fn run(ff: &Ffmpeg, args: impl FnOnce(&mut std::process::Command)) -> Result<()> {
    let mut cmd = command(&ff.ffmpeg);
    cmd.args(["-v", "error", "-y"]);
    args(&mut cmd);
    let out = cmd.output().context("running ffmpeg")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("ffmpeg failed: {}", err.lines().last().unwrap_or("").trim());
    }
    Ok(())
}

/// Draw the sound's waveform as a PNG (see-through background), `WAVE_SIZE` big.
pub fn waveform(ff: &Ffmpeg, src: &Path, dst: &Path) -> Result<()> {
    let (w, h) = WAVE_SIZE;
    // Mono, and a square-root scale so quiet parts still show.
    let graph = format!("[0:a:0]aformat=channel_layouts=mono,showwavespic=s={w}x{h}:colors=0xb5f36b:scale=sqrt");
    run(ff, |cmd| {
        cmd.arg("-i").arg(src).args(["-filter_complex", &graph, "-frames:v", "1", "-update", "1", "-f", "image2", "-c:v", "png"]).arg(dst);
    })
}

/// How long the sound is, in milliseconds.
pub fn duration_ms(ff: &Ffmpeg, src: &Path) -> Option<i64> {
    probe_video(ff, src).ok().and_then(|i| i.duration_ms).filter(|d| *d > 0)
}

/// Save a video's sound as an MP3 (`from_ms..to_ms`, or all of it).
pub fn from_video(ff: &Ffmpeg, src: &Path, dst: &Path) -> Result<()> {
    if !crate::edit::has_audio(ff, src)? {
        bail!("this video has no sound");
    }
    run(ff, |cmd| {
        cmd.arg("-i").arg(src).args(["-vn", "-map", "0:a:0", "-c:a", "libmp3lame", "-q:a", "2", "-f", "mp3"]).arg(dst);
    })?;
    if std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(dst);
        bail!("no sound came out of the video");
    }
    Ok(())
}

/// A picture with a sound: an MP4 that shows the picture for as long as the sound plays (at
/// most `MOST_MS`). `sound` may be a sound file or a video, whose sound is used. See-through
/// parts of the picture become white; the long side is 1920 at most.
pub fn onto_picture(ff: &Ffmpeg, picture: &Path, sound: &Path, dst: &Path) -> Result<()> {
    if !crate::edit::has_audio(ff, sound)? {
        bail!("there is no sound in that");
    }
    let ms = duration_ms(ff, sound).filter(|d| *d > 0).context("can't tell how long the sound is")?.min(MOST_MS);
    let secs = format!("{:.3}", ms as f64 / 1000.0);
    run(ff, |cmd| {
        cmd.args(["-loop", "1", "-framerate", "30", "-i"]).arg(picture).arg("-i").arg(sound).args([
            "-filter_complex",
            "[0:v]format=rgba,scale='trunc(iw*min(1,1920/max(iw,ih))/2+0.5)*2':'trunc(ih*min(1,1920/max(iw,ih))/2+0.5)*2':flags=lanczos,split[a][b];\
             [a]drawbox=x=0:y=0:w=iw:h=ih:color=white@1:t=fill:replace=1[white];[white][b]overlay=format=auto,format=yuv420p[v]",
            "-map", "[v]", "-map", "1:a:0", "-t", &secs,
            "-c:v", "libx264", "-tune", "stillimage", "-preset", "veryfast", "-crf", "20", "-r", "30",
            "-c:a", "aac", "-b:a", "160k", "-ac", "2", "-movflags", "+faststart", "-f", "mp4",
        ]);
        cmd.arg(dst);
    })?;
    if std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = std::fs::remove_file(dst);
        bail!("no video came out");
    }
    Ok(())
}

/// The longest video made from a picture and a sound.
pub const MOST_MS: i64 = 10 * 60_000;

/// Re-encode a sound as an MP3 of at most `limit` bytes.
pub fn shrink(ff: &Ffmpeg, src: &Path, limit: u64, dst: &Path) -> Result<PathBuf> {
    let secs = duration_ms(ff, src).context("can't tell how long the sound is")? as f64 / 1000.0;
    let mut last = 0u64;
    for share in [0.95, 0.85, 0.7] {
        let kbps = (limit as f64 * 8.0 / 1000.0 / secs * share).floor().min(192.0);
        if kbps < 24.0 {
            bail!("the sound is too long to fit in {} MB", limit / 1_048_576);
        }
        let rate = format!("{kbps}k");
        // Low bitrates sound better in mono at a lower sample rate.
        let (channels, hz) = if kbps < 64.0 { ("1", "24000") } else { ("2", "44100") };
        run(ff, |cmd| {
            cmd.arg("-i").arg(src).args(["-vn", "-map", "0:a:0", "-c:a", "libmp3lame", "-b:a", &rate, "-ac", channels, "-ar", hz, "-f", "mp3"]).arg(dst);
        })?;
        last = std::fs::metadata(dst).map(|m| m.len()).unwrap_or(u64::MAX);
        if last <= limit {
            return Ok(dst.to_path_buf());
        }
    }
    let _ = std::fs::remove_file(dst);
    bail!("couldn't get the sound under {} MB (got {:.1} MB)", limit / 1_048_576, last as f64 / 1_048_576.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MediaKind;

    fn tone(ff: &Ffmpeg, dst: &Path, secs: u32, video: bool) {
        let mut cmd = std::process::Command::new(&ff.ffmpeg);
        cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("sine=frequency=440:duration={secs}")]);
        if video {
            cmd.args(["-f", "lavfi", "-i", &format!("testsrc=duration={secs}:size=160x120:rate=10"), "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]);
        }
        assert!(cmd.arg(dst).status().unwrap().success());
    }

    #[test]
    fn a_sound_gets_a_waveform_thumbnail_and_a_length() {
        let Some(ff) = Ffmpeg::locate(None) else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        for name in ["boom.mp3", "boom.ogg", "boom.wav", "boom.m4a", "boom.flac"] {
            let src = dir.path().join(name);
            tone(&ff, &src, 2, false);
            let thumb = dir.path().join(format!("{name}.jpg"));
            assert_eq!(crate::make_thumbnail(Some(&ff), &src, MediaKind::Audio, &thumb).unwrap(), (0, 0), "{name}");
            let img = crate::open_image(&thumb).unwrap();
            assert_eq!((img.width(), img.height()), WAVE_SIZE, "{name}");
            // Not an empty picture: the wave's green is in it.
            let green = img.to_rgb8().pixels().filter(|p| p[1] > 180 && p[2] < 160).count();
            assert!(green > 500, "{name}: {green} wave pixels");
            let ms = duration_ms(&ff, &src).unwrap();
            assert!((1900..=2200).contains(&ms), "{name}: {ms} ms");
        }
        assert!(crate::make_thumbnail(None, &dir.path().join("boom.mp3"), MediaKind::Audio, &dir.path().join("x.jpg")).is_err());
    }

    #[test]
    fn the_sound_of_a_video_becomes_an_mp3() {
        let Some(ff) = Ffmpeg::locate(None) else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.mp4");
        tone(&ff, &video, 3, true);
        let out = dir.path().join("clip.mp3");
        from_video(&ff, &video, &out).unwrap();
        let head = std::fs::read(&out).unwrap();
        assert!(head.starts_with(b"ID3") || head[0] == 0xFF, "an MP3");
        let ms = duration_ms(&ff, &out).unwrap();
        assert!((2900..=3200).contains(&ms), "{ms} ms");

        // A silent video has nothing to save.
        let silent = dir.path().join("silent.mp4");
        let made = std::process::Command::new(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=1:size=160x120:rate=10", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&silent)
            .status()
            .unwrap();
        assert!(made.success());
        let err = from_video(&ff, &silent, &dir.path().join("none.mp3")).unwrap_err();
        assert!(err.to_string().contains("no sound"), "{err}");
    }

    #[test]
    fn a_long_sound_is_shrunk_to_fit() {
        let Some(ff) = Ffmpeg::locate(None) else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("long.wav");
        tone(&ff, &src, 20, false); // ~1.7 MB of WAV
        let limit = 150 * 1024;
        let out = crate::shrink::shrink_to_fit(Some(&ff), &src, MediaKind::Audio, limit, &dir.path().join("out"), "long").unwrap();
        assert_eq!(out.extension().unwrap(), "mp3");
        assert!(std::fs::metadata(&out).unwrap().len() <= limit);
        let ms = duration_ms(&ff, &out).unwrap();
        assert!((19_800..=20_400).contains(&ms), "all of it is kept: {ms} ms");
        // Far too long for the limit: say so instead of making noise.
        assert!(shrink(&ff, &src, 20 * 1024, &dir.path().join("no.mp3")).is_err());
    }

    #[test]
    fn a_picture_with_a_sound_becomes_a_video() {
        let Some(ff) = Ffmpeg::locate(None) else { return eprintln!("ffmpeg not found: skipped") };
        let dir = tempfile::tempdir().unwrap();
        let pic = dir.path().join("pic.png");
        image::RgbaImage::from_fn(301, 199, |x, _| image::Rgba([40, 40, 200, if x < 50 { 0 } else { 255 }])).save(&pic).unwrap();
        let boom = dir.path().join("boom.mp3");
        tone(&ff, &boom, 3, false);
        let out = dir.path().join("out.mp4");
        onto_picture(&ff, &pic, &boom, &out).unwrap();
        let info = probe_video(&ff, &out).unwrap();
        // Even sides, as long as the sound.
        assert_eq!((info.width, info.height), (Some(302), Some(200)));
        assert!((2900..=3250).contains(&info.duration_ms.unwrap()), "{:?}", info.duration_ms);
        assert!(crate::edit::has_audio(&ff, &out).unwrap());
        // See-through parts are white, the rest is the picture.
        let frame = dir.path().join("frame.png");
        crate::video_frame(&ff, &out, 1000, &frame, None).unwrap();
        let rgb = crate::open_image(&frame).unwrap().to_rgb8();
        assert!(rgb.get_pixel(10, 100).0.iter().all(|c| *c > 225), "{:?}", rgb.get_pixel(10, 100));
        assert!(rgb.get_pixel(200, 100)[2] > 150 && rgb.get_pixel(200, 100)[0] < 90, "{:?}", rgb.get_pixel(200, 100));

        // The sound of a video does as well; a picture has no sound to give.
        let video = dir.path().join("clip.mp4");
        tone(&ff, &video, 2, true);
        onto_picture(&ff, &pic, &video, &out).unwrap();
        let ms = probe_video(&ff, &out).unwrap().duration_ms.unwrap();
        assert!((1900..=2250).contains(&ms), "{ms} ms");
        assert!(onto_picture(&ff, &pic, &pic, &out).is_err());
    }
}
