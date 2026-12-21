//! Changing the speed of sound along a curve without changing its pitch.
//!
//! ffmpeg's `atempo` can be told a new tempo while it runs, but it loses its place a little at
//! every change: after a smooth ramp the sound was up to 0.13 s ahead of the picture. Here every
//! piece of the result is taken from the exact place in the original that the picture shows at
//! that moment, so the two can't drift apart.
//!
//! The method is WSOLA: the result is built from overlapping 40 ms windows of the original. Each
//! window is taken from where the curve says, give or take 10 ms, at the spot that carries on
//! best from the window before it, so the waves join without clicks.

use anyhow::Result;
use std::io::Write;

/// Samples per second this works at (the caller decodes to it).
pub const RATE: u32 = 48_000;
const WIN: usize = 1920;
const HOP: usize = WIN / 2;
const SEARCH: isize = 480;
/// The first search runs on a copy with every 4th sample.
const COARSE: usize = 4;

/// Write `frames` frames of 16-bit sound to `out`. `input` is interleaved 16-bit sound with
/// `channels` channels at [`RATE`]; `source_at` says which second of it plays at a second of the
/// result (it must never go backwards).
pub fn stretch(input: &[i16], channels: usize, frames: usize, source_at: impl Fn(f64) -> f64, mut out: impl Write) -> Result<()> {
    let ch = channels.max(1);
    let n = input.len() / ch;
    let mono: Vec<i16> = input.chunks_exact(ch).map(|f| (f.iter().map(|s| *s as i32).sum::<i32>() / ch as i32) as i16).collect();
    let coarse: Vec<i16> = mono.chunks(COARSE).map(|c| (c.iter().map(|s| *s as i32).sum::<i32>() / c.len() as i32) as i16).collect();
    let window: Vec<f32> = (0..WIN).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WIN as f32).cos()).collect();

    // `acc` holds the result from `done` on: finished frames leave it HOP at a time.
    let mut acc = vec![0f32; WIN * ch];
    let mut bytes = Vec::with_capacity(HOP * ch * 2);
    let mut written = 0usize;
    let mut last: Option<isize> = None;
    let mut k = 0usize;
    while written < frames {
        // Window k is centred on frame k * HOP of the result.
        let ideal = (source_at((k * HOP) as f64 / RATE as f64) * RATE as f64).round() as isize - HOP as isize;
        let from = match last {
            // Carrying straight on is best whenever it is close enough to where we should be.
            Some(q) if (q + HOP as isize - ideal).abs() <= SEARCH => q + HOP as isize,
            Some(q) => best_start(&mono, &coarse, q + HOP as isize, ideal),
            None => ideal,
        };
        last = Some(from);
        for (i, w) in window.iter().enumerate() {
            let at = from + i as isize;
            if at < 0 || at as usize >= n {
                continue;
            }
            let frame = &input[at as usize * ch..at as usize * ch + ch];
            for (c, s) in frame.iter().enumerate() {
                acc[i * ch + c] += *s as f32 * w;
            }
        }
        // The first window's first half lies before the start; from then on every window
        // finishes the HOP frames before its centre.
        if k > 0 {
            let take = HOP.min(frames - written);
            bytes.clear();
            for s in &acc[..take * ch] {
                bytes.extend((s.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16).to_le_bytes());
            }
            out.write_all(&bytes)?;
            written += take;
        }
        acc.copy_within(HOP * ch.., 0);
        acc[HOP * ch..].fill(0.0);
        k += 1;
    }
    out.flush()?;
    Ok(())
}

/// Where near `ideal` to take the next window from, so that its start sounds most like `natural`
/// (where the last window would have carried on).
fn best_start(mono: &[i16], coarse: &[i16], natural: isize, ideal: isize) -> isize {
    let c = COARSE as isize;
    let rough = best_match(coarse, natural.div_euclid(c), (ideal - SEARCH).div_euclid(c), (ideal + SEARCH).div_euclid(c), HOP / COARSE, 1);
    best_match(mono, natural, rough * c - c + 1, rough * c + c - 1, HOP, 2)
}

/// The start in `lo..=hi` whose `len` samples match the ones at `template` best (every `step`th
/// sample is compared).
fn best_match(s: &[i16], template: isize, lo: isize, hi: isize, len: usize, step: usize) -> isize {
    let get = |i: isize| if i < 0 || i as usize >= s.len() { 0f32 } else { s[i as usize] as f32 };
    let want: Vec<f32> = (0..len).step_by(step).map(|i| get(template + i as isize)).collect();
    let mut best = (f32::MIN, lo);
    for q in lo..=hi {
        let (mut dot, mut power) = (0f32, 1f32);
        for (j, w) in want.iter().enumerate() {
            let v = get(q + (j * step) as isize);
            dot += v * w;
            power += v * v;
        }
        let score = dot / power.sqrt();
        if score > best.0 {
            best = (score, q);
        }
    }
    best.1
}

/// The header of a WAV file holding `frames` frames of 16-bit sound at [`RATE`].
pub fn wav_header(channels: usize, frames: usize) -> Vec<u8> {
    let ch = channels as u32;
    let data = (frames as u32).saturating_mul(ch * 2);
    let mut h = Vec::with_capacity(44);
    h.extend(b"RIFF");
    h.extend(data.saturating_add(36).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend(1u16.to_le_bytes());
    h.extend((ch as u16).to_le_bytes());
    h.extend(RATE.to_le_bytes());
    h.extend((RATE * ch * 2).to_le_bytes());
    h.extend(((ch * 2) as u16).to_le_bytes());
    h.extend(16u16.to_le_bytes());
    h.extend(b"data");
    h.extend(data.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, secs: f64) -> Vec<i16> {
        (0..(secs * RATE as f64) as usize)
            .flat_map(|i| {
                let s = ((i as f64 * hz * std::f64::consts::TAU / RATE as f64).sin() * 12_000.0) as i16;
                [s, s]
            })
            .collect()
    }
    fn run(input: &[i16], secs: f64, source_at: impl Fn(f64) -> f64) -> Vec<i16> {
        let mut out = Vec::new();
        stretch(input, 2, (secs * RATE as f64) as usize, source_at, &mut out).unwrap();
        out.chunks_exact(4).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }
    /// How many times a second the wave goes up through zero.
    fn pitch(s: &[i16]) -> f64 {
        s.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f64 * RATE as f64 / s.len() as f64
    }
    fn loudness(s: &[i16]) -> f64 {
        (s.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
    }

    #[test]
    fn the_same_speed_gives_the_same_sound() {
        let input = tone(440.0, 1.0);
        let out = run(&input, 1.0, |t| t);
        assert_eq!(out.len(), RATE as usize);
        assert!(out.iter().zip(input.chunks_exact(2)).all(|(a, b)| (a - b[0]).abs() <= 1));
    }

    #[test]
    fn faster_and_slower_keep_the_pitch_and_the_loudness() {
        let input = tone(440.0, 4.0);
        for speed in [0.25, 0.5, 1.5, 2.0, 4.0] {
            let out = run(&input, 4.0 / speed, |t| t * speed);
            assert_eq!(out.len(), (4.0 / speed * RATE as f64) as usize);
            let body = &out[4800..out.len() - 4800];
            assert!((pitch(body) - 440.0).abs() < 6.0, "{speed}x: {} Hz", pitch(body));
            // No holes and no doubling where the windows join: every 20 ms is as loud as the tone.
            for part in body.chunks_exact(960) {
                let l = loudness(part) / (12_000.0 / 2f64.sqrt());
                assert!((0.8..1.2).contains(&l), "{speed}x: loudness {l}");
            }
        }
    }

    #[test]
    fn follows_a_curve_to_the_right_place() {
        // One second of silence, a tone, then silence again; played at 1x, then 3x from 0.5 s on.
        let mut input = vec![0i16; RATE as usize * 2];
        input.extend(tone(440.0, 1.0));
        input.extend(vec![0i16; RATE as usize * 2]);
        let source_at = |t: f64| if t < 0.5 { t } else { 0.5 + (t - 0.5) * 3.0 };
        let out = run(&input, 1.0, source_at);
        // The tone starts at second 1 of the original: 0.5 + 0.5 / 3 in the result.
        let start = out.iter().position(|s| s.abs() > 3000).unwrap() as f64 / RATE as f64;
        assert!((start - (0.5 + 0.5 / 3.0)).abs() < 0.015, "the tone starts at {start}");
        let end = out.iter().rposition(|s| s.abs() > 3000).unwrap() as f64 / RATE as f64;
        assert!((end - (0.5 + 1.5 / 3.0)).abs() < 0.015, "the tone ends at {end}");
    }

    #[test]
    fn the_header_says_how_much_follows() {
        let h = wav_header(2, 48_000);
        assert_eq!(h.len(), 44);
        assert_eq!(u32::from_le_bytes([h[40], h[41], h[42], h[43]]), 192_000);
    }
}
