//! Picture search. CLIP (ViT-B/32, the 8-bit ONNX files from `Xenova/clip-vit-base-patch32`)
//! turns a picture, or a few words about one, into 512 numbers; a picture and words that
//! belong together get numbers that point the same way. So "cat on a skateboard" finds the
//! meme without any text or tag on it, and one meme finds others that look like it.
//!
//! The two models are files of 89 MB and 65 MB that are downloaded once (the app does that).
//! Each is loaded only when it is needed and let go again afterwards: the one for pictures
//! while new memes are being looked at, the one for words while someone is searching.
//!
//! The models run on ONNX Runtime, Microsoft's `onnxruntime.dll`, which ships with the app and
//! is loaded the first time a model is (linking it into the exe needs a newer compiler than
//! every build machine has, and would cost start-up time for people who never search pictures).

mod store;
mod tokens;

pub use store::{unit, Vectors};
pub use tokens::Tokenizer;

use anyhow::{anyhow, Context, Result};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How many numbers describe a picture.
pub const DIM: usize = 512;
/// The side of the square the picture model looks at.
const SIDE: u32 = 224;
const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_58, 0.275_777_11];

/// The files picture search needs: (name on disk, where it comes from, size in bytes).
pub const FILES: &[(&str, &str, u64)] = &[
    ("vision.onnx", "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/vision_model_quantized.onnx", 89_117_001),
    ("text.onnx", "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/text_model_quantized.onnx", 64_504_507),
    ("vocab.json", "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/vocab.json", 862_328),
    ("merges.txt", "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/merges.txt", 524_619),
];

/// All the model files are in `dir`, whole.
pub fn installed(dir: &Path) -> bool {
    FILES.iter().all(|(name, _, size)| std::fs::metadata(dir.join(name)).is_ok_and(|m| m.len() == *size))
}

/// ONNX Runtime allows one environment per process; `dll` is loaded for the first one.
fn environment(dll: &Path) -> Result<Environment> {
    static ENV: Mutex<Option<Environment>> = Mutex::new(None);
    let mut env = ENV.lock().unwrap();
    if env.is_none() {
        anyhow::ensure!(dll.is_file(), "onnxruntime.dll is missing ({})", dll.display());
        let builder = ort::init_from(dll).map_err(|e| anyhow!("loading {}: {e}", dll.display()))?;
        *env = Some(builder.with_name("meme-store").build().map_err(|e| anyhow!("starting ONNX Runtime: {e}"))?);
    }
    Ok(env.clone().unwrap())
}

fn open(dll: &Path, file: &Path, threads: usize) -> Result<Session> {
    let env = environment(dll)?;
    let mut builder = Session::builder(&env)
        .map_err(|e| anyhow!("{e}"))?
        .with_intra_threads(threads)
        .map_err(|e| anyhow!("{e}"))?;
    builder.commit_from_file(file).map_err(|e| anyhow!("loading {}: {e}", file.display()))
}

/// The two models, each loaded when first used.
pub struct Clip {
    dir: PathBuf,
    /// Where `onnxruntime.dll` is.
    dll: PathBuf,
    /// How many processor threads a model may use.
    threads: usize,
    vision: Mutex<Option<Session>>,
    text: Mutex<Option<(Session, Tokenizer)>>,
}

impl Clip {
    pub fn new(dir: impl Into<PathBuf>, dll: impl Into<PathBuf>, threads: usize) -> Self {
        Self { dir: dir.into(), dll: dll.into(), threads: threads.max(1), vision: Mutex::new(None), text: Mutex::new(None) }
    }

    /// What a picture shows, as [`DIM`] numbers of length 1.
    pub fn picture(&self, file: &Path) -> Result<Vec<f32>> {
        let pixels = prepare(file)?;
        let mut slot = self.vision.lock().unwrap();
        if slot.is_none() {
            *slot = Some(open(&self.dll, &self.dir.join("vision.onnx"), self.threads)?);
        }
        let session = slot.as_mut().unwrap();
        let input = Tensor::from_array((vec![1i64, 3, SIDE as i64, SIDE as i64], pixels)).map_err(|e| anyhow!("{e}"))?;
        let outputs = session.run(ort::inputs!["pixel_values" => input]).map_err(|e| anyhow!("looking at the picture: {e}"))?;
        embedding(&outputs, "image_embeds")
    }

    /// What a few words describe, as [`DIM`] numbers of length 1.
    pub fn words(&self, text: &str) -> Result<Vec<f32>> {
        let mut slot = self.text.lock().unwrap();
        if slot.is_none() {
            let tokenizer = Tokenizer::load(&self.dir.join("vocab.json"), &self.dir.join("merges.txt"))?;
            *slot = Some((open(&self.dll, &self.dir.join("text.onnx"), self.threads)?, tokenizer));
        }
        let (session, tokenizer) = slot.as_mut().unwrap();
        let ids = tokenizer.encode(text);
        let n = ids.len() as i64;
        let takes_mask = session.inputs().iter().any(|i| i.name() == "attention_mask");
        let ids = Tensor::from_array((vec![1i64, n], ids)).map_err(|e| anyhow!("{e}"))?;
        let outputs = if takes_mask {
            let mask = Tensor::from_array((vec![1i64, n], vec![1i64; n as usize])).map_err(|e| anyhow!("{e}"))?;
            session.run(ort::inputs!["input_ids" => ids, "attention_mask" => mask])
        } else {
            session.run(ort::inputs!["input_ids" => ids])
        }
        .map_err(|e| anyhow!("reading the words: {e}"))?;
        embedding(&outputs, "text_embeds")
    }

    /// Let go of the picture model (about 150 MB) until it is needed again.
    pub fn rest_vision(&self) {
        *self.vision.lock().unwrap() = None;
    }

    /// Let go of the word model (about 100 MB) until it is needed again.
    pub fn rest_text(&self) {
        *self.text.lock().unwrap() = None;
    }

    pub fn text_loaded(&self) -> bool {
        self.text.lock().unwrap().is_some()
    }
}

fn embedding(outputs: &ort::session::SessionOutputs, name: &str) -> Result<Vec<f32>> {
    let value = outputs.get(name).ok_or_else(|| anyhow!("the model gave no {name}"))?;
    let (_, data) = value.try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
    anyhow::ensure!(data.len() == DIM, "the model gave {} numbers, not {DIM}", data.len());
    let mut v = data.to_vec();
    unit(&mut v);
    anyhow::ensure!(v.iter().all(|x| x.is_finite()), "the model gave no usable numbers");
    Ok(v)
}

/// A picture as the model wants it: a 224 square, red/green/blue planes, normalised. Memes
/// are often wide or tall, so at most a quarter is cut from the long side and the rest is
/// squeezed, instead of CLIP's usual centre crop that would lose the ends.
fn prepare(file: &Path) -> Result<Vec<f32>> {
    let img = image::open(file).with_context(|| format!("opening {}", file.display()))?.to_rgb8();
    let (w, h) = img.dimensions();
    anyhow::ensure!(w > 0 && h > 0, "an empty picture");
    let (cw, ch) = if w > h { ((h * 4 / 3).min(w), h) } else { (w, (w * 4 / 3).min(h)) };
    let cut = image::imageops::crop_imm(&img, (w - cw) / 2, (h - ch) / 2, cw, ch).to_image();
    let small = image::imageops::resize(&cut, SIDE, SIDE, image::imageops::FilterType::CatmullRom);
    let plane = (SIDE * SIDE) as usize;
    let mut out = vec![0f32; 3 * plane];
    for (i, px) in small.pixels().enumerate() {
        for c in 0..3 {
            out[c * plane + i] = (px[c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model files, if this machine has them (`MEME_STORE_CLIP=<folder>`, or
    /// `target/models/clip` in the repository). Without them these tests do nothing.
    fn models() -> Option<PathBuf> {
        let dir = std::env::var_os("MEME_STORE_CLIP")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/models/clip"));
        (installed(&dir) && runtime().is_file()).then_some(dir)
    }

    /// `onnxruntime.dll` (`MEME_STORE_ORT=<file>`, or where `scripts/get-onnxruntime.mjs` puts it).
    fn runtime() -> PathBuf {
        std::env::var_os("MEME_STORE_ORT")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/resources/onnxruntime.dll"))
    }

    fn likeness(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn tokens_match_the_reference() {
        let Some(dir) = models() else { return eprintln!("no model files: skipped") };
        let t = Tokenizer::load(&dir.join("vocab.json"), &dir.join("merges.txt")).unwrap();
        // The well-known example from OpenAI's CLIP.
        let ids = t.encode("a photo of a cat");
        assert_eq!(ids.len(), tokens::CONTEXT);
        assert_eq!(&ids[..8], &[49406, 320, 1125, 539, 320, 2368, 49407, 49407]);
        // Capitals, extra spaces and punctuation.
        assert_eq!(&t.encode("  A PHOTO   of a cat ")[..7], &ids[..7]);
        assert_eq!(&t.encode("hello, world!")[..6], &[49406, 3306, 267, 1002, 256, 49407]);
        // Very long text is cut, and still ends with the end mark.
        let long = t.encode(&"meme ".repeat(200));
        assert_eq!(long.len(), tokens::CONTEXT);
        assert_eq!(long[tokens::CONTEXT - 1], 49407);
        assert!(long[tokens::CONTEXT - 2] != 49407);
    }

    #[test]
    fn words_find_their_picture() {
        let Some(dir) = models() else { return eprintln!("no model files: skipped") };
        let tmp = tempfile::tempdir().unwrap();
        // Three plain pictures: red, green, and black-and-white stripes.
        let paint = |name: &str, f: &dyn Fn(u32, u32) -> [u8; 3]| {
            let img = image::RgbImage::from_fn(320, 240, |x, y| image::Rgb(f(x, y)));
            let path = tmp.path().join(name);
            img.save(&path).unwrap();
            path
        };
        let red = paint("red.png", &|_, _| [220, 20, 20]);
        let green = paint("green.png", &|_, _| [20, 200, 40]);
        let stripes = paint("stripes.png", &|x, _| if (x / 20) % 2 == 0 { [0, 0, 0] } else { [255, 255, 255] });

        let clip = Clip::new(&dir, runtime(), 2);
        let pics = [clip.picture(&red).unwrap(), clip.picture(&green).unwrap(), clip.picture(&stripes).unwrap()];
        for p in &pics {
            assert!((likeness(p, p) - 1.0).abs() < 1e-3);
        }
        let best = |text: &str| {
            let w = clip.words(text).unwrap();
            let scores: Vec<f32> = pics.iter().map(|p| likeness(&w, p)).collect();
            eprintln!("{text}: {scores:?}");
            scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0
        };
        assert_eq!(best("a plain red picture"), 0);
        assert_eq!(best("the colour green"), 1);
        assert_eq!(best("black and white stripes"), 2);
        // The two plain colours are more alike than a colour and the stripes.
        assert!(likeness(&pics[0], &pics[1]) > likeness(&pics[0], &pics[2]));

        clip.rest_vision();
        clip.rest_text();
        assert!(!clip.text_loaded());
        // And it loads again by itself.
        assert_eq!(best("a plain red picture"), 0);
    }

    /// Looks at real thumbnails and prints what a few searches find, with the time and scores:
    /// `MEME_STORE_THUMBS=<a thumbs folder> MEME_STORE_ASK="a cat;a car" cargo test -p meme-vision
    /// --release -- --ignored --nocapture real_thumbnails`. Reads the folder only.
    #[test]
    #[ignore]
    fn real_thumbnails() {
        let Some(dir) = models() else { return };
        let Some(thumbs) = std::env::var_os("MEME_STORE_THUMBS").map(PathBuf::from) else { return };
        let most: usize = std::env::var("MEME_STORE_MOST").ok().and_then(|n| n.parse().ok()).unwrap_or(400);
        let mut files = Vec::new();
        for sub in std::fs::read_dir(&thumbs).unwrap().flatten() {
            if let Ok(inner) = std::fs::read_dir(sub.path()) {
                files.extend(inner.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e == "jpg")));
            }
            if files.len() >= most {
                break;
            }
        }
        files.truncate(most);
        let tmp = tempfile::tempdir().unwrap();
        let store = Vectors::open(&tmp.path().join("v.db")).unwrap();
        let clip = Clip::new(&dir, runtime(), 2);
        let t = std::time::Instant::now();
        for f in &files {
            if let Ok(v) = clip.picture(f) {
                store.put(&f.file_stem().unwrap().to_string_lossy(), &v).unwrap();
            }
        }
        println!("{} pictures in {:.1?} ({:.0?} each)", files.len(), t.elapsed(), t.elapsed() / files.len().max(1) as u32);
        let ask = std::env::var("MEME_STORE_ASK").unwrap_or_else(|_| "a cat;a dog;a car;a screenshot of a chat;a man in a suit;food;anime;spongebob".into());
        for words in ask.split(';') {
            let t = std::time::Instant::now();
            let q = clip.words(words).unwrap();
            let hits = store.nearest(&q, 8, 0.0).unwrap();
            println!("{words} ({:.0?}): {}", t.elapsed(), hits.iter().map(|h| format!("{} {:.3}", &h.0[..8], h.1)).collect::<Vec<_>>().join(", "));
            // How far the best ones stand out from the rest, and a sheet of the first 24 to look at.
            let all = store.nearest(&q, usize::MAX, -1.0).unwrap();
            let mean = all.iter().map(|h| h.1).sum::<f32>() / all.len() as f32;
            let sd = (all.iter().map(|h| (h.1 - mean).powi(2)).sum::<f32>() / all.len() as f32).sqrt();
            let z: Vec<String> = all.iter().take(24).map(|h| format!("{:.1}", (h.1 - mean) / sd)).collect();
            println!("   mean {mean:.3} sd {sd:.3}; z: {}", z.join(" "));
            if let Some(out) = std::env::var_os("MEME_STORE_SHEETS").map(PathBuf::from) {
                let mut sheet = image::RgbImage::new(6 * 160, 4 * 160);
                for (i, h) in all.iter().take(24).enumerate() {
                    let file = thumbs.join(&h.0[..2]).join(format!("{}.jpg", h.0));
                    if let Ok(img) = image::open(&file) {
                        let small = img.thumbnail(156, 156).to_rgb8();
                        image::imageops::overlay(&mut sheet, &small, (i % 6 * 160) as i64, (i / 6 * 160) as i64);
                    }
                }
                sheet.save(out.join(format!("{}.jpg", words.replace(' ', "_")))).unwrap();
            }
        }
        if let Some(first) = store.nearest(&clip.words("a cat").unwrap(), 1, 0.0).unwrap().first() {
            let v = store.get(&first.0).unwrap().unwrap();
            let like = store.nearest(&v, 8, 0.0).unwrap();
            println!("stand out: like {}, a cat {}, a car {}, asdf qwerty {}", store.standouts(&v, 500, 2.5, 0.6).unwrap().len(),
                store.standouts(&clip.words("a cat").unwrap(), 500, 2.2, 0.245).unwrap().len(),
                store.standouts(&clip.words("a car").unwrap(), 500, 2.2, 0.245).unwrap().len(),
                store.standouts(&clip.words("asdf qwerty").unwrap(), 500, 2.2, 0.245).unwrap().len());
            println!("like {}: {}", &first.0[..8], like.iter().map(|h| format!("{} {:.3}", &h.0[..8], h.1)).collect::<Vec<_>>().join(", "));
        }
    }
}
