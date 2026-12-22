//! Templates: blank meme pictures to start from in the meme maker. A template is a meme
//! with a mark (`items.template_at`) and, once the meme maker has written it, the layout of
//! its text boxes. Popular ones can be added from imgflip's public list.

use crate::state::{AppState, CmdError, CmdResult};
use meme_core::library::AddOptions;
use serde::Serialize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use tauri::State;

#[derive(Debug, Clone, Serialize)]
pub struct Popular {
    pub id: String,
    pub name: String,
    pub url: String,
    pub width: i64,
    pub height: i64,
}

/// The list is asked for once per run of the app.
static LIST: Mutex<Vec<Popular>> = Mutex::new(Vec::new());

/// Make a meme a template (or stop it being one). `layout` is where its texts go, as the meme
/// maker wrote it; without one the layout it has is kept.
#[tauri::command]
pub async fn template_set(state: State<'_, AppState>, id: i64, on: bool, layout: Option<String>) -> CmdResult<()> {
    if layout.as_ref().is_some_and(|l| l.len() > 20_000 || serde_json::from_str::<serde_json::Value>(l).is_err()) {
        return Err(CmdError("that layout can't be read".into()));
    }
    Ok(state.lib.set_template(id, on, layout.as_deref())?)
}

/// Popular blank memes to pick from (needs the internet; kept for the rest of the run).
#[tauri::command]
pub async fn template_popular(state: State<'_, AppState>) -> CmdResult<Vec<Popular>> {
    let have = LIST.lock().unwrap().clone();
    if !have.is_empty() {
        return Ok(have);
    }
    let list: Vec<Popular> = state
        .fetcher
        .popular_templates()
        .await
        .map_err(|e| CmdError(e.to_string()))?
        .into_iter()
        .map(|t| Popular { id: t.id, name: t.name, url: t.url, width: t.width, height: t.height })
        .collect();
    *LIST.lock().unwrap() = list.clone();
    Ok(list)
}

/// Add a popular template to the library (no folder) and mark it; returns the meme's id. One
/// that is in the library already is only marked.
#[tauri::command]
pub async fn template_add(state: State<'_, AppState>, url: String, name: String) -> CmdResult<i64> {
    static N: AtomicU32 = AtomicU32::new(0);
    let tmp = state.lib.storage.tmp_path(&format!("template-{}-{}", meme_core::now_ms(), N.fetch_add(1, Ordering::Relaxed)));
    if let Err(e) = state.fetcher.template_download(&url, &tmp).await {
        let _ = std::fs::remove_file(&tmp);
        return Err(CmdError(format!("couldn't get that template: {e}")));
    }
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || " -_'".contains(c) { c } else { ' ' }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let lib = state.lib.clone();
    let title = clean.clone();
    let added = tokio::task::spawn_blocking(move || -> anyhow::Result<i64> {
        let stored = lib.storage.ingest_tmp(&tmp)?;
        if stored.kind != meme_core::Kind::Image {
            anyhow::bail!("that template is not a picture");
        }
        let out = lib.register_stored(&stored, &AddOptions { source_name: Some(format!("{} (template).{}", if title.is_empty() { "meme" } else { &title }, stored.ext)), ..Default::default() })?;
        lib.set_template(out.item_id, true, None)?;
        Ok(out.item_id)
    })
    .await
    .map_err(|e| CmdError(e.to_string()))??;
    crate::discord::queue_uploads_if_on(&state.lib);
    state.jobs_notify.notify_waiters();
    Ok(added)
}
