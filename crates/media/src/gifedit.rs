//! Editing GIFs: the same cuts, crop and speed as for videos (`edit::Edit`), but on the GIF's own
//! frames. They keep their exact colours: each new frame stores only the pixels that changed, so
//! its palette nearly always has room for all of them. Two or three frames are in memory at a time.

use crate::edit::{clean_parts, Crop, Edit, Pace};
use anyhow::{bail, Context, Result};
use gif::{DisposalMethod, Encoder, Frame, Repeat};
use image::{codecs::gif::GifDecoder, AnimationDecoder, RgbaImage};
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

/// The GIF's pictures as they are shown, each with its start and end in ms.
fn frames(src: &Path) -> Result<impl Iterator<Item = Result<(i64, i64, RgbaImage)>>> {
    let decoder = GifDecoder::new(BufReader::new(File::open(src)?))?;
    let mut at = 0i64;
    Ok(decoder.into_frames().map(move |f| {
        let f = f?;
        let (n, d) = f.delay().numer_denom_ms();
        let ms = (n / d.max(1)) as i64;
        // Browsers and ffmpeg show frames with no real delay for a tenth of a second.
        let ms = if ms < 20 { 100 } else { ms };
        let start = at;
        at += ms;
        Ok((start, at, f.into_buffer()))
    }))
}

/// How long the GIF plays once, in ms.
pub fn duration_ms(src: &Path) -> Result<i64> {
    let mut end = 0;
    for f in frames(src)? {
        end = f?.1;
    }
    Ok(end)
}

/// Write the parts of `src` that `edit` keeps to `dst` (a GIF that loops forever; GIFs have no
/// sound, so `mute` means nothing). `progress` gets 0.0..=1.0.
pub fn cut_gif(src: &Path, edit: &Edit, dst: &Path, mut progress: impl FnMut(f32)) -> Result<()> {
    let parts = clean_parts(&edit.keep, duration_ms(src)?);
    if parts.is_empty() {
        bail!("nothing is left to keep");
    }
    let pace = Pace::of(edit, &parts);
    let total = parts.iter().map(|(a, b)| b - a).sum::<i64>() as f64;
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    let made = (|| {
        let mut out: Option<Writer<BufWriter<File>>> = None;
        let mut played = 0i64;
        for &(a, b) in &parts {
            for f in frames(src)? {
                let (start, end, pic) = f?;
                if end <= a {
                    continue;
                }
                if start >= b {
                    break;
                }
                let pic = match edit.crop {
                    Some(c) => crop(pic, c),
                    None => pic,
                };
                let at = played + start.max(a) - a;
                // GIF time is counted in hundredths of a second.
                let cs = |ms: i64| (pace.out_ms(ms as f64) / 10.0).round() as i64;
                let w = match &mut out {
                    Some(w) => w,
                    None => out.insert(Writer::new(BufWriter::new(File::create(dst)?), pic.width(), pic.height())?),
                };
                w.show(pic, cs(at))?;
                w.end = cs(played + end.min(b) - a);
                progress((at as f64 / total).clamp(0.0, 0.99) as f32);
            }
            played += b - a;
        }
        out.context("nothing is left to keep")?.finish()
    })();
    match &made {
        Ok(()) => progress(1.0),
        Err(_) => {
            let _ = std::fs::remove_file(dst);
        }
    }
    made
}

/// The crop box, kept inside the picture whatever the numbers say.
fn crop(pic: RgbaImage, c: Crop) -> RgbaImage {
    let (w, h) = (c.w.clamp(1, pic.width()), c.h.clamp(1, pic.height()));
    let (x, y) = (c.x.min(pic.width() - w), c.y.min(pic.height() - h));
    image::imageops::crop_imm(&pic, x, y, w, h).to_image()
}

/// Shortest time a frame may show, in hundredths: players slow anything faster down.
const MIN_DELAY: i64 = 2;

/// Writes pictures as a GIF. A picture is held back until the next one is known: only then is
/// it clear how long it shows, and whether it has to be cleared away.
struct Writer<W: Write> {
    gif: Encoder<W>,
    /// What is on screen before the held picture is drawn (none = empty).
    screen: Option<RgbaImage>,
    held: Option<(RgbaImage, i64)>,
    /// When the last picture stops showing.
    end: i64,
}

impl<W: Write> Writer<W> {
    fn new(out: W, w: u32, h: u32) -> Result<Self> {
        let side = |n: u32| u16::try_from(n).context("the GIF is too big");
        let mut gif = Encoder::new(out, side(w)?, side(h)?, &[])?;
        gif.set_repeat(Repeat::Infinite)?;
        Ok(Self { gif, screen: None, held: None, end: 0 })
    }

    fn show(&mut self, pic: RgbaImage, at: i64) -> Result<()> {
        let Some((held, since)) = self.held.take() else {
            self.held = Some((pic, 0));
            return Ok(());
        };
        // Sped up past what players can show: drop pictures. And the same picture again only
        // shows longer.
        if at - since < MIN_DELAY || held == pic {
            self.held = Some((held, since));
            return Ok(());
        }
        // A GIF can't make single pixels see-through again, only clear a whole frame's area.
        let clear = held.pixels().zip(pic.pixels()).any(|(a, b)| a[3] != 0 && b[3] == 0);
        self.write(&held, at - since, clear)?;
        self.screen = (!clear).then_some(held);
        self.held = Some((pic, at));
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        if let Some((held, since)) = self.held.take() {
            let shown = (self.end - since).max(MIN_DELAY);
            self.write(&held, shown, false)?;
        }
        self.gif.into_inner()?.flush()?;
        Ok(())
    }

    fn write(&mut self, pic: &RgbaImage, cs: i64, clear: bool) -> Result<()> {
        let (w, h) = pic.dimensions();
        let same = |x: u32, y: u32| match &self.screen {
            Some(s) => s.get_pixel(x, y) == pic.get_pixel(x, y),
            None => pic.get_pixel(x, y)[3] == 0,
        };
        // Only the area that changed; everything if it is cleared afterwards.
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        if clear || self.screen.is_none() {
            (x0, y0, x1, y1) = (0, 0, w, h);
        } else {
            for y in 0..h {
                for x in 0..w {
                    if !same(x, y) {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                    }
                }
            }
            if x1 == 0 {
                (x0, y0, x1, y1) = (0, 0, 1, 1);
            }
        }
        let (fw, fh) = (x1 - x0, y1 - y0);
        let mut changed = Vec::with_capacity((fw * fh * 4) as usize);
        let mut whole = Vec::with_capacity((fw * fh * 4) as usize);
        let mut holes = false;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = pic.get_pixel(x, y).0;
                holes |= p[3] == 0;
                whole.extend(p);
                changed.extend(if same(x, y) { [0; 4] } else { p });
            }
        }
        // With more colours than a palette holds they are approximated, and then dark pixels
        // could be taken for "unchanged": store the whole area instead.
        let mut pixels = if !holes && too_many_colours(&changed) { whole } else { changed };
        let mut frame = Frame::from_rgba_speed(fw as u16, fh as u16, &mut pixels, 5);
        (frame.left, frame.top) = (x0 as u16, y0 as u16);
        frame.delay = cs.clamp(MIN_DELAY, u16::MAX as i64) as u16;
        frame.dispose = if clear { DisposalMethod::Background } else { DisposalMethod::Keep };
        self.gif.write_frame(&frame)?;
        Ok(())
    }
}

fn too_many_colours(rgba: &[u8]) -> bool {
    let mut seen = std::collections::HashSet::with_capacity(257);
    rgba.chunks_exact(4).any(|p| {
        seen.insert([p[0], p[1], p[2], p[3]]);
        seen.len() > 256
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    type Shown = Vec<(i64, i64, RgbaImage)>;

    fn all(p: &Path) -> Shown {
        frames(p).unwrap().map(|f| f.unwrap()).collect()
    }
    fn edit(keep: &[(i64, i64)], speed: f64, crop: Option<Crop>) -> Edit {
        Edit { keep: keep.to_vec(), mute: false, crop, speed, curve: vec![] }
    }
    /// What shows at `ms`.
    fn at(s: &Shown, ms: i64) -> &RgbaImage {
        &s.iter().find(|(a, b, _)| (*a..*b).contains(&ms)).unwrap().2
    }

    /// 20 frames of 100 ms, 60×41: a coloured square walks over a picture with 200 colours;
    /// `holes`: over nothing instead, so it has to be cleared away behind it.
    fn sample(dir: &Path, holes: bool) -> std::path::PathBuf {
        let path = dir.join(if holes { "holes.gif" } else { "full.gif" });
        let mut w = Writer::new(File::create(&path).unwrap(), 60, 41).unwrap();
        for i in 0..20u32 {
            let pic = RgbaImage::from_fn(60, 41, |x, y| {
                if (i * 2..i * 2 + 10).contains(&x) && (10..20).contains(&y) {
                    Rgba([255, (i * 10) as u8, 0, 255])
                } else if holes {
                    Rgba([0; 4])
                } else {
                    Rgba([0, ((x * 41 + y) % 200) as u8, 90, 255])
                }
            });
            w.show(pic, i as i64 * 10).unwrap();
            w.end = i as i64 * 10 + 10;
        }
        w.finish().unwrap();
        path
    }

    #[test]
    fn cuts_keep_the_exact_pictures() {
        let dir = tempfile::tempdir().unwrap();
        for holes in [false, true] {
            let src = sample(dir.path(), holes);
            let before = all(&src);
            assert_eq!((before.len(), before.last().unwrap().1), (20, 2000));
            let out = dir.path().join("out.gif");
            let mut seen = vec![];
            // Out of order, and starting in the middle of a frame.
            cut_gif(&src, &edit(&[(1000, 1500), (250, 600)], 1.0, None), &out, |p| seen.push(p)).unwrap();
            let after = all(&out);
            assert_eq!(after.last().unwrap().1, 850);
            for (new, old) in [(0, 1000), (450, 1450), (510, 260), (560, 310), (840, 590)] {
                assert!(at(&after, new) == at(&before, old), "holes {holes}: {new} ms should look like {old} ms");
            }
            assert_eq!(seen.last(), Some(&1.0));
        }
        assert!(cut_gif(&dir.path().join("full.gif"), &edit(&[(5000, 6000)], 1.0, None), &dir.path().join("no.gif"), |_| {}).is_err());
        assert!(!dir.path().join("no.gif").exists());
    }

    /// What the editor plays must line up with the GIF, also when its last frame stays long.
    #[test]
    fn the_mp4_of_a_gif_has_the_same_timing() {
        let Some(ff) = crate::Ffmpeg::locate(Some(Path::new("C:/tools/ffmpeg/bin"))) else { return };
        let dir = tempfile::tempdir().unwrap();
        let (gif, mp4, png) = (dir.path().join("slow.gif"), dir.path().join("slow.mp4"), dir.path().join("f.png"));
        let mut w = Writer::new(File::create(&gif).unwrap(), 64, 48).unwrap();
        for (i, at) in [(0u8, 0), (1, 270), (2, 450)] {
            w.show(RgbaImage::from_pixel(64, 48, Rgba([i * 100, 0, 0, 255])), at).unwrap();
        }
        w.end = 810;
        w.finish().unwrap();
        assert_eq!(duration_ms(&gif).unwrap(), 8100);
        crate::gifmp4::gif_to_mp4(&ff, &gif, &mp4).unwrap();
        let d = crate::probe_video(&ff, &mp4).unwrap().duration_ms.unwrap();
        assert!((8080..=8120).contains(&d), "{d} ms");
        for (ms, red) in [(2600, 0u8), (2800, 100), (4400, 100), (4600, 200), (7900, 200)] {
            crate::video_frame(&ff, &mp4, ms, &png, None).unwrap();
            let p = crate::open_image(&png).unwrap().to_rgb8().get_pixel(30, 20).0;
            assert!(p[0].abs_diff(red) < 25, "{ms} ms: {p:?}, not {red}");
        }
    }

    #[test]
    fn speeds_up_slows_down_and_crops() {
        let dir = tempfile::tempdir().unwrap();
        let src = sample(dir.path(), false);
        let before = all(&src);
        let out = dir.path().join("out.gif");
        for (speed, want) in [(0.5, 4000), (1.5, 1330), (2.0, 1000), (3.0, 670), (4.0, 500)] {
            cut_gif(&src, &edit(&[(0, 2000)], speed, None), &out, |_| {}).unwrap();
            let after = all(&out);
            assert_eq!(after.last().unwrap().1, want, "{speed}x");
            assert!(after.iter().all(|(a, b, _)| b - a >= 20));
            assert!(at(&after, want / 2 + 10) == at(&before, ((want / 2 + 10) as f64 * speed) as i64), "{speed}x");
        }
        // Frames too short to show are dropped, and the length still fits.
        cut_gif(&out, &edit(&[(0, 500)], 4.0, None), &dir.path().join("fast.gif"), |_| {}).unwrap();
        let fast = all(&dir.path().join("fast.gif"));
        assert!(fast.len() < 20 && (120..=140).contains(&fast.last().unwrap().1), "{} frames", fast.len());

        // A curve: 1x for the first half second, then up to 4x by 1.5 s and 4x from there.
        let curved = Edit { curve: vec![(500, 1.0), (1500, 4.0)], ..edit(&[(0, 2000)], 1.0, None) };
        cut_gif(&src, &curved, &out, |_| {}).unwrap();
        let after = all(&out);
        let pace = Pace::of(&curved, &[(0, 2000)]);
        let len = pace.total_ms();
        assert!((1150.0..1220.0).contains(&len), "{len} ms");
        assert_eq!(after.last().unwrap().1, (len / 10.0).round() as i64 * 10);
        for old in [50, 250, 450, 650, 850, 1050] {
            let new = pace.out_ms(old as f64).round() as i64;
            assert!(at(&after, new) == at(&before, old), "{old} ms of the GIF should show at {new} ms");
        }
        // The slow start shows each picture for 100 ms, the fast end for a quarter of that.
        assert_eq!(after.iter().filter(|f| f.1 <= 500).count(), 5);
        let last = after.last().unwrap();
        assert!((20..=30).contains(&(last.1 - last.0)), "{} ms", last.1 - last.0);

        cut_gif(&src, &edit(&[(0, 2000)], 1.0, Some(Crop { x: 11, y: 9, w: 30, h: 13 })), &out, |_| {}).unwrap();
        let after = all(&out);
        assert_eq!(after[0].2.dimensions(), (30, 13));
        assert_eq!(after[7].2.get_pixel(3, 1), before[7].2.get_pixel(14, 10));
        // A box past the edge is pulled back inside.
        cut_gif(&src, &edit(&[(0, 2000)], 1.0, Some(Crop { x: 50, y: 0, w: 30, h: 900 })), &out, |_| {}).unwrap();
        assert_eq!(all(&out)[0].2.dimensions(), (30, 41));
    }
}
