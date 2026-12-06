//! End-to-end: import meme images, run the thumbnail + OCR jobs the way the app's workers do,
//! then find memes by the text inside them.

use meme_core::jobs;
use meme_core::search::SearchRequest;
use meme_core::{Kind, Library};

#[test]
fn import_thumbnail_ocr_and_search() {
    let Some(engine) = meme_ocr::default_engine() else { return };
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open(dir.path().join("lib")).unwrap();
    // Classic white Impact text with a black outline over a gradient.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let code = lib.add_file(&src.join("code-compiles.png"), &Default::default()).unwrap().item_id;
    let game = lib.add_file(&src.join("lag.png"), &Default::default()).unwrap().item_id;

    // Thumbnail worker.
    loop {
        // Bind the claim first so the DB lock is released before the body runs.
        let claimed = jobs::claim(&lib.conn(), jobs::THUMB).unwrap();
        let Some(job) = claimed else { break };
        let item = lib.get_item(job.item_id.unwrap()).unwrap();
        let thumb = lib.storage.thumb_path(item.hash.as_deref().unwrap());
        meme_media::make_thumbnail(None, item.summary.media_path.as_ref().unwrap().as_ref(), meme_media::MediaKind::Image, &thumb).unwrap();
        lib.mark_thumb(item.summary.id, true).unwrap();
        jobs::complete(&lib.conn(), job.id).unwrap();
    }
    // OCR worker.
    loop {
        // Bind the claim first so the DB lock is released before the body runs.
        let claimed = jobs::claim(&lib.conn(), jobs::OCR).unwrap();
        let Some(job) = claimed else { break };
        let item = lib.get_item(job.item_id.unwrap()).unwrap();
        assert_eq!(item.summary.kind, Kind::Image);
        let img = meme_media::open_image(item.summary.media_path.as_ref().unwrap().as_ref()).unwrap();
        let text = engine.recognize(&img).unwrap().text;
        println!("item {} -> {text:?}", item.summary.id);
        lib.set_ocr(item.summary.id, &text, engine.name(), None).unwrap();
        jobs::complete(&lib.conn(), job.id).unwrap();
    }
    assert!(jobs::stats(&lib.conn()).unwrap().is_empty(), "all jobs drained");

    let find = |q: &str| -> Vec<i64> {
        lib.search(&SearchRequest { query: q.into(), ..Default::default() }).unwrap().items.into_iter().map(|i| i.id).collect()
    };
    assert_eq!(find("compiles"), vec![code]);
    assert_eq!(find("\"first try\""), vec![code], "phrases inside the meme");
    assert_eq!(find("said no one"), vec![game]);
    assert_eq!(find("game"), vec![game]);
    assert_eq!(find("tag:game"), Vec::<i64>::new(), "text in images is not turned into tags");
    assert!(lib.get_item(code).unwrap().summary.thumb_path.is_some());
}
