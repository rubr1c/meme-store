//! Putting text on memes. The editor draws the words itself, as a see-through picture the size
//! of the result, so what was seen is exactly what is saved; here it is laid over the meme.
//! A caption bar makes the result taller: the meme then starts below it.

use crate::{edit, probe_video, shrink, Ffmpeg, MediaKind};
use anyhow::{bail, Context, Result};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use std::path::Path;

/// Sizes in pixels of the result.
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    /// The meme itself.
    pub w: u32,
    pub h: u32,
    /// Height of the caption bar above it (0 = none).
    pub bar: u32,
}

const MAX_SIDE: u32 = 16_384;

/// Lay `overlay` (a PNG of `w` × `h + bar`) over the meme and write `dst`. Pictures come out as
/// PNG or JPEG, GIFs as GIF, videos as MP4 with their sound. Returns the file extension.
pub fn add_text(
    ff: Option<&Ffmpeg>,
    src: &Path,
    kind: MediaKind,
    layout: Layout,
    overlay: &Path,
    dst: &Path,
    mut progress: impl FnMut(f32),
) -> Result<&'static str> {
    let Layout { w, h, bar } = layout;
    if w == 0 || h == 0 || w > MAX_SIDE || h.saturating_add(bar) > MAX_SIDE {
        bail!("the picture is too big to put text on");
    }
    let size = image::image_dimensions(overlay).context("reading the text")?;
    if size != (w, h + bar) {
        bail!("the text doesn't fit the picture ({}×{} on {w}×{})", size.0, size.1, h + bar);
    }
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    let made = match kind {
        MediaKind::Image => picture(src, layout, overlay, dst),
        MediaKind::Gif => gif(ff.context("ffmpeg is needed to put text on GIFs")?, src, layout, overlay, dst, &mut progress).map(|_| "gif"),
        MediaKind::Video => video(ff.context("ffmpeg is needed to put text on videos")?, src, layout, overlay, dst, &mut progress).map(|_| "mp4"),
        MediaKind::Audio => Err(anyhow::anyhow!("a sound has no picture to write on")),
    };
    match &made {
        Ok(_) => progress(1.0),
        Err(_) => {
            let _ = std::fs::remove_file(dst);
        }
    }
    made
}

/// The picture the way browsers show it: turned as its EXIF tag says.
fn upright(src: &Path) -> Result<DynamicImage> {
    let mut decoder = ImageReader::open(src)?.with_guessed_format()?.into_decoder()?;
    let turn = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(turn);
    Ok(img)
}

/// A WebP that moves would silently become a still.
fn is_moving_webp(src: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 21];
    std::fs::File::open(src).and_then(|mut f| f.read_exact(&mut head)).is_ok()
        && &head[..4] == b"RIFF"
        && &head[8..16] == b"WEBPVP8X"
        && head[20] & 0x02 != 0
}

fn picture(src: &Path, Layout { w, h, bar }: Layout, overlay: &Path, dst: &Path) -> Result<&'static str> {
    if is_moving_webp(src) {
        bail!("text can't be put on animated WebP pictures");
    }
    let img = upright(src)?;
    let img = if (img.width(), img.height()) == (w, h) { img } else { img.resize_exact(w, h, image::imageops::FilterType::Lanczos3) };
    let see_through = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p[3] < 255);
    let mut out = RgbaImage::new(w, h + bar);
    image::imageops::replace(&mut out, &img.to_rgba8(), 0, bar as i64);
    image::imageops::overlay(&mut out, &crate::open_image(overlay)?.to_rgba8(), 0, 0);

    let png = see_through || ImageReader::open(src)?.with_guessed_format()?.format() != Some(image::ImageFormat::Jpeg);
    let mut file = std::io::BufWriter::new(std::fs::File::create(dst)?);
    if png {
        // A picture that isn't see-through needs no alpha channel.
        let out = if see_through { DynamicImage::from(out) } else { DynamicImage::from(DynamicImage::from(out).to_rgb8()) };
        out.write_to(&mut file, image::ImageFormat::Png)?;
        Ok("png")
    } else {
        let rgb = DynamicImage::from(out).to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 93).encode_image(&rgb)?;
        Ok("jpg")
    }
}

fn gif(ff: &Ffmpeg, src: &Path, Layout { w, h, bar }: Layout, overlay: &Path, dst: &Path, progress: &mut impl FnMut(f32)) -> Result<()> {
    let total = h + bar;
    let graph = format!(
        "[0:v:0]format=rgba,scale={w}:{h}:flags=lanczos,setsar=1,pad={w}:{total}:0:{bar}:color=black@0[meme];\
         [meme][1:v:0]overlay=0:0:format=rgb,format=rgba"
    );
    let inputs = |cmd: &mut std::process::Command| {
        cmd.arg("-i").arg(src).arg("-i").arg(overlay);
    };
    shrink::two_pass_gif(ff, inputs, 2, &graph, "stats_mode=full", "dither=bayer:bayer_scale=4:diff_mode=rectangle", dst, || progress(0.5))
}

fn video(ff: &Ffmpeg, src: &Path, Layout { w, h, bar }: Layout, overlay: &Path, dst: &Path, progress: &mut impl FnMut(f32)) -> Result<()> {
    let total_ms = probe_video(ff, src)?.duration_ms.unwrap_or(0).max(1) as f64;
    let audio = edit::has_audio(ff, src)?;
    let cap = edit::bitrate_cap(ff, src, audio);
    let total = h + bar;
    // Crisp words need a little more than the clip alone; x264 wants even sides.
    let graph = format!(
        "[0:v:0]scale={w}:{h}:flags=lanczos,setsar=1,pad={w}:{total}:0:{bar}:color=white[meme];\
         [meme][1:v:0]overlay=0:0:format=auto,crop=trunc(iw/2)*2:trunc(ih/2)*2:0:0,format=yuv420p,sidedata=delete:type=DISPLAYMATRIX[v]"
    );
    edit::run_with_progress(ff, total_ms, progress, |cmd, fix| {
        if let Some(bsf) = fix {
            cmd.args(["-bsf:v", bsf]);
        }
        cmd.arg("-i").arg(src).arg("-i").arg(overlay);
        cmd.args(["-filter_complex", &graph, "-map", "[v]"]);
        cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-metadata:s:v:0", "rotate=0"]);
        if let Some((max, buf)) = &cap {
            cmd.args(["-maxrate", max, "-bufsize", buf]);
        }
        if audio {
            cmd.args(["-map", "0:a:0", "-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
        }
        cmd.args(["-movflags", "+faststart", "-f", "mp4"]).arg(dst);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command;
    use image::Rgba;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);

    fn ffmpeg() -> Option<Ffmpeg> {
        Ffmpeg::locate(Some(Path::new("C:/tools/ffmpeg/bin")))
    }

    /// Words, as the editor sends them: a white bar, and a red block on the meme's middle.
    fn overlay(dir: &Path, l: Layout) -> std::path::PathBuf {
        let mut o = RgbaImage::new(l.w, l.h + l.bar);
        for (x, y, p) in o.enumerate_pixels_mut() {
            if y < l.bar {
                *p = Rgba([255, 255, 255, 255]);
            } else if (l.w / 4..l.w * 3 / 4).contains(&x) && (l.bar + l.h / 4..l.bar + l.h * 3 / 4).contains(&y) {
                *p = RED;
            }
        }
        let path = dir.join("text.png");
        o.save(&path).unwrap();
        path
    }

    fn near(p: Rgba<u8>, want: [u8; 3]) -> bool {
        (0..3).all(|i| p[i].abs_diff(want[i]) < 24)
    }

    /// The bar is white, the block red, and the meme's corner keeps its own colour.
    fn check(img: &RgbaImage, l: Layout, corner: [u8; 3]) {
        assert_eq!(img.dimensions(), (l.w, l.h + l.bar));
        let (bar, block, own) = (*img.get_pixel(l.w / 2, l.bar / 2), *img.get_pixel(l.w / 2, l.bar + l.h / 2), *img.get_pixel(5, l.bar + 5));
        assert!(near(bar, [255, 255, 255]), "bar {bar:?}");
        assert!(near(block, [255, 0, 0]), "block {block:?}");
        assert!(near(own, corner), "corner {own:?}");
    }

    #[test]
    fn pictures_keep_their_format_and_transparency() {
        let dir = tempfile::tempdir().unwrap();
        let l = Layout { w: 300, h: 200, bar: 60 };
        let text = overlay(dir.path(), l);
        let out = dir.path().join("out");

        let jpg = dir.path().join("a.jpg");
        image::RgbImage::from_pixel(300, 200, image::Rgb([0, 0, 200])).save(&jpg).unwrap();
        assert_eq!(add_text(None, &jpg, MediaKind::Image, l, &text, &out, |_| {}).unwrap(), "jpg");
        check(&crate::open_image(&out).unwrap().to_rgba8(), l, [0, 0, 200]);

        // Small pictures are made bigger so the words stay sharp.
        let png = dir.path().join("a.png");
        image::RgbImage::from_pixel(150, 100, image::Rgb([0, 200, 0])).save(&png).unwrap();
        assert_eq!(add_text(None, &png, MediaKind::Image, l, &text, &out, |_| {}).unwrap(), "png");
        check(&crate::open_image(&out).unwrap().to_rgba8(), l, [0, 200, 0]);

        RgbaImage::new(300, 200).save(&png).unwrap();
        add_text(None, &png, MediaKind::Image, l, &text, &out, |_| {}).unwrap();
        assert_eq!(crate::open_image(&out).unwrap().to_rgba8().get_pixel(5, 65)[3], 0, "still see-through");

        // Words made for another size are refused, and nothing is left behind.
        assert!(add_text(None, &png, MediaKind::Image, Layout { bar: 10, ..l }, &text, &out, |_| {}).is_err());
        assert!(add_text(None, &png, MediaKind::Image, Layout { w: 0, ..l }, &text, &out, |_| {}).is_err());
    }

    #[test]
    fn gifs_keep_moving() {
        let Some(ff) = ffmpeg() else { return };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.gif");
        // Blue for a second, then green, at 10 pictures a second; odd sizes.
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=blue:size=151x101:rate=10:duration=1", "-f", "lavfi", "-i", "color=lime:size=151x101:rate=10:duration=1"])
            .args(["-filter_complex", "[0][1]concat=n=2"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        let l = Layout { w: 301, h: 201, bar: 40 };
        let text = overlay(dir.path(), l);
        let out = dir.path().join("out");
        assert_eq!(add_text(Some(&ff), &src, MediaKind::Gif, l, &text, &out, |_| {}).unwrap(), "gif");
        let frames = |p: &Path| {
            use image::AnimationDecoder;
            let d = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(std::fs::File::open(p).unwrap())).unwrap();
            d.into_frames().collect_frames().unwrap()
        };
        let ms = |fs: &[image::Frame]| fs.iter().map(|f| f.delay().numer_denom_ms().0 / f.delay().numer_denom_ms().1.max(1)).sum::<u32>();
        let (before, after) = (frames(&src), frames(&out));
        check(after[0].buffer(), l, [0, 0, 255]);
        check(after.last().unwrap().buffer(), l, [0, 255, 0]);
        assert!(ms(&before).abs_diff(ms(&after)) <= 100, "{} ms became {} ms", ms(&before), ms(&after));
    }

    #[test]
    fn videos_keep_their_sound_and_length() {
        let Some(ff) = ffmpeg() else { return };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.mp4");
        let ok = command(&ff.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=blue:size=320x240:rate=30:duration=3", "-f", "lavfi", "-i", "sine=duration=3"])
            .args(["-pix_fmt", "yuv420p", "-shortest"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        let l = Layout { w: 320, h: 240, bar: 64 };
        let text = overlay(dir.path(), l);
        let out = dir.path().join("out");
        let mut seen = vec![];
        assert_eq!(add_text(Some(&ff), &src, MediaKind::Video, l, &text, &out, |p| seen.push(p)).unwrap(), "mp4");
        assert_eq!(seen.last(), Some(&1.0));
        let info = probe_video(&ff, &out).unwrap();
        assert!((2900..=3150).contains(&info.duration_ms.unwrap()), "{:?}", info);
        assert!(edit::has_audio(&ff, &out).unwrap());
        let frame = dir.path().join("f.png");
        for at in [0, 2500] {
            crate::video_frame(&ff, &out, at, &frame, None).unwrap();
            check(&crate::open_image(&frame).unwrap().to_rgba8(), l, [0, 0, 255]);
        }
    }

    #[test]
    fn notices_webps_that_move() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.webp");
        for (flags, moving) in [(0x02u8, true), (0x10, false)] {
            let mut b = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
            b.extend([flags, 0, 0, 0]);
            std::fs::write(&p, b).unwrap();
            assert_eq!(is_moving_webp(&p), moving);
        }
    }
}
