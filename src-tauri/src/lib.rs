mod autostart;
mod clipboard;
mod commands;
mod discord;
mod import;
mod mainwin;
mod gifs;
mod picker;
mod tray;
mod vision;
mod watch;
mod state;
mod templates;
mod workers;

use meme_core::Library;
use state::{AppState, ImportProgress};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};
use tokio::sync::Notify;

/// Memes stay in the trash this long before they are deleted for good.
const TRASH_DAYS: i64 = 30;

/// For trying a build next to the installed app: `MEME_STORE_TEST=<folder>` uses that folder as
/// the library (a copy), runs beside the installed Meme Store instead of handing over to it,
/// and leaves Discord and the yt-dlp update alone.
pub(crate) fn test_root() -> Option<std::path::PathBuf> {
    std::env::var_os("MEME_STORE_TEST").filter(|v| !v.is_empty()).map(std::path::PathBuf::from)
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,meme_store_lib=debug".into()),
        )
        .init();

    let mut builder = tauri::Builder::default();
    if test_root().is_none() {
        // One Meme Store at a time: starting it again (e.g. from the pinned taskbar icon while it
        // sits in the tray) shows the running one. `--quit` asks the running one to exit (used
        // by the updater).
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|a| a == "--quit") {
                mainwin::remember(app);
                app.exit(0);
            } else if !args.iter().any(|a| a == autostart::HIDDEN) {
                mainwin::show(app);
            }
        }));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // Closing the main window hides it to the tray; Quit is in the tray menu.
        .on_window_event(|w, e| {
            if w.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                    api.prevent_close();
                    mainwin::hide(w.app_handle());
                }
            }
        })
        .setup(|app| {
            // `--quit` with no Meme Store running: nothing to do.
            if std::env::args().any(|a| a == "--quit") {
                std::process::exit(0);
            }
            let root = match test_root() {
                Some(dir) => dir,
                None => app.path().app_data_dir()?.join("library"),
            };
            let lib = Arc::new(Library::open(&root)?);
            app.asset_protocol_scope().allow_directory(&root, true)?;

            let ff_dir = lib.get_setting("ffmpeg_dir")?.map(std::path::PathBuf::from);
            let ffmpeg = meme_media::Ffmpeg::locate(ff_dir.as_deref());
            if ffmpeg.is_none() {
                tracing::warn!("ffmpeg not found: video thumbnails disabled");
            }
            tracing::info!(root = %root.display(), "library opened");
            // Thumbnails got sharper (512 px): remake the old ones once, in the background.
            match lib.requeue_thumbs_if_size_changed(meme_media::THUMB_SIZE) {
                Ok(n) if n > 0 => tracing::info!("remaking {n} thumbnails at {} px", meme_media::THUMB_SIZE),
                Ok(_) => {}
                Err(e) => tracing::error!("queueing thumbnails: {e:#}"),
            }
            // Uploads that ran out of tries (e.g. a bad connection) get another go each start.
            match meme_core::jobs::retry_failed(&lib.conn(), Some(meme_core::jobs::UPLOAD)) {
                Ok(n) if n > 0 => tracing::info!("retrying {n} failed uploads"),
                Ok(_) => {}
                Err(e) => tracing::error!("retrying failed uploads: {e:#}"),
            }

            // Looked for on a thread of its own: Windows' text reader puts the thread it is
            // tried on into multithreaded COM, and a window can't be made on such a thread
            // afterwards (the main window is made later now, so that crashed the start).
            let ocr: Option<Arc<dyn meme_ocr::OcrEngine>> =
                std::thread::spawn(meme_ocr::default_engine).join().ok().flatten().map(Arc::from);
            tracing::info!(engine = ocr.as_ref().map(|e| e.name()).unwrap_or("none"), "OCR");

            let ytdlp = meme_fetch::locate_ytdlp();
            tracing::info!(ytdlp = ?ytdlp, "link downloads");
            let fetcher = Arc::new(meme_fetch::Fetcher::new(ytdlp.clone(), ffmpeg.as_ref().map(|f| f.ffmpeg.clone())));
            // Video sites change all the time: keep the app's own yt-dlp current (checked
            // every few hours, updated at most daily), so YouTube, Instagram, TikTok… keep working.
            let tools = app.path().app_data_dir()?.join("tools");
            let f = fetcher.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                while test_root().is_none() {
                    match meme_fetch::keep_ytdlp_current(&tools, ytdlp.as_deref()).await {
                        Ok(exe) => f.set_ytdlp(Some(exe)),
                        Err(e) => tracing::warn!("yt-dlp: {e}"),
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(4 * 60 * 60)).await;
                }
            });

            // (`MEME_STORE_CLIP=<folder>`: models that are already downloaded, for test runs.)
            let models = match std::env::var_os("MEME_STORE_CLIP") {
                Some(dir) => std::path::PathBuf::from(dir),
                None => app.path().app_data_dir()?.join("models").join("clip"),
            };
            let vision = Arc::new(vision::Vision::new(models, vision::runtime_file(app.handle()), &root, &lib));
            let state = AppState {
                vision,
                lib,
                ffmpeg,
                ocr,
                jobs_notify: Arc::new(Notify::new()),
                import: Arc::new(Mutex::new(ImportProgress::default())),
                discord: Arc::new(discord::DiscordState::default()),
                fetcher,
                gifs: Arc::default(),
            };
            let cache_root = root.clone();
            std::thread::spawn(move || gifs::clean_cache(&cache_root));
            workers::spawn_all(app.handle().clone(), &state);
            if test_root().is_none() {
                discord::start(app.handle().clone(), &state);
            }
            let hidden = std::env::args().any(|a| a == autostart::HIDDEN);
            picker::setup(app.handle(), &state.lib, !hidden);
            vision::start(app.handle().clone(), state.vision.clone(), state.lib.clone());
            watch::start(app.handle().clone(), &state);
            // The trash keeps memes for 30 days.
            let (lib2, handle) = (state.lib.clone(), app.handle().clone());
            tauri::async_runtime::spawn(async move {
                loop {
                    let l = lib2.clone();
                    match tauri::async_runtime::spawn_blocking(move || l.purge_trash(TRASH_DAYS)).await {
                        Ok(Ok(n)) if n > 0 => {
                            tracing::info!("emptied {n} memes older than {TRASH_DAYS} days from the trash");
                            let _ = handle.emit("library-changed", ());
                        }
                        Ok(Err(e)) => tracing::error!("emptying old trash: {e:#}"),
                        _ => {}
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(6 * 60 * 60)).await;
                }
            });
            if let Err(e) = tray::setup(app.handle()) {
                tracing::error!("tray icon: {e:#}");
            }
            app.manage(state);
            autostart::keep_current();
            // Started by Windows at sign-in: stay in the tray until asked for.
            if !hidden {
                mainwin::show(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::library_info,
            commands::search,
            commands::get_item,
            commands::update_item,
            commands::set_favorite,
            commands::set_pinned,
            commands::add_tags,
            commands::remove_tags,
            commands::move_items,
            commands::add_to_folders,
            commands::remove_from_folders,
            commands::item_memberships,
            commands::set_memberships,
            commands::folder_counts_for,
            commands::delete_items,
            commands::trash_items,
            commands::restore_items,
            commands::empty_trash,
            commands::copy_for_discord,
            commands::edit_video,
            commands::add_text,
            commands::save_sound,
            commands::add_picture,
            commands::picture_with_sound,
            templates::template_set,
            templates::template_popular,
            templates::template_add,
            commands::edit_source,
            commands::video_strip,
            commands::discord_copy_limit,
            commands::set_discord_copy_limit,
            commands::create_text_item,
            commands::list_folders,
            commands::create_folder,
            commands::rename_folder,
            commands::move_folder,
            commands::delete_folder,
            commands::list_tags,
            commands::rename_tag,
            commands::delete_tag,
            commands::list_saved_searches,
            commands::save_search,
            commands::delete_saved_search,
            commands::rescan_text,
            commands::set_ocr_text,
            commands::job_stats,
            commands::failed_jobs,
            commands::retry_failed_jobs,
            commands::clear_failed_jobs,
            commands::import_paths,
            commands::import_status,
            commands::import_links,
            commands::paste_import,
            commands::copy_files,
            commands::copy_image,
            commands::copy_text,
            commands::reveal_item,
            commands::open_item,
            commands::open_url,
            discord::discord_status,
            discord::discord_connect,
            discord::discord_disconnect,
            discord::discord_guilds,
            discord::discord_channels,
            discord::discord_save_settings,
            discord::discord_sync_now,
            discord::discord_upload_missing,
            discord::discord_set_commands,
            discord::discord_user_install,
            discord::discord_rescan_channel,
            discord::copy_discord_links,
            discord::discord_download_skipped,
            discord::discord_set_backup_enabled,
            discord::discord_set_backup_interval,
            discord::discord_backup_now,
            discord::discord_list_backups,
            discord::discord_restore_backup,
            discord::discord_refetch_missing,
            picker::picker_show,
            picker::picker_hide,
            picker::picker_ready,
            picker::picker_settings,
            picker::picker_set_hotkey,
            picker::picker_set_autopaste,
            picker::picker_recent,
            picker::picker_pick,
            picker::picker_target,
            gifs::gif_home,
            gifs::gif_trending,
            gifs::gif_search,
            gifs::gif_favorite,
            gifs::gif_pick,
            gifs::copy_gif_mp4,
            commands::mark_used,
            commands::duplicate_groups,
            commands::mark_not_duplicates,
            commands::merge_duplicates,
            commands::tags_for,
            commands::copy_video_frame,
            commands::app_version,
            commands::open_library_folder,
            watch::watch_list,
            watch::watch_add,
            watch::watch_remove,
            vision::vision_status,
            vision::vision_enable,
            vision::vision_disable,
            autostart::autostart_get,
            autostart::autostart_set,
            mainwin::main_busy,
            mainwin::main_show,
        ])
        .build(tauri::generate_context!())
        .expect("error while running Meme Store")
        .run(|_, e| {
            // With the main window freed and the picker closed there may be no window left:
            // the app goes on in the tray. Quit (which gives a code) still quits.
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = e {
                api.prevent_exit();
            }
        });
}
