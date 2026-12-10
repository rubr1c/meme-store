//! App-side Discord glue: bot token storage, the background sync loop, and Tauri commands.

use crate::state::{AppState, CmdError, CmdResult};
use meme_discord::client::{upload_limit, Channel, Guild, User};
use meme_discord::backup::{self, BackupEntry, BackupStatus};
use meme_discord::sync::{self, ChannelCursor, DiscordSettings, LinkResult};
use meme_discord::{ApiError, Client};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Notify;

const KEYRING_SERVICE: &str = "meme-store";
const KEYRING_USER: &str = "discord-bot-token";
const POLL_EVERY: Duration = Duration::from_secs(120);
/// While a saved token can't connect (offline), try again this often.
const RECONNECT_EVERY: Duration = Duration::from_secs(30);

/// Bot permissions: View Channel, Send Messages, Attach Files, Read Message History.
const INVITE_PERMISSIONS: u64 = 1024 | 2048 | 32768 | 65536;

#[derive(Default)]
pub struct DiscordState {
    pub client: RwLock<Option<Client>>,
    pub bot: RwLock<Option<User>>,
    pub status: Mutex<SyncStatus>,
    /// Max upload size for the configured server, in bytes.
    pub upload_limit: AtomicI64,
    /// Wakes the sync loop (e.g. after settings change or "Sync now").
    pub wake: Notify,
}

impl DiscordState {
    pub fn client(&self) -> Option<Client> {
        self.client.read().unwrap().clone()
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncStatus {
    pub running: bool,
    pub phase: String,
    pub channel: String,
    pub messages_scanned: u64,
    pub queued: u64,
    pub last_error: Option<String>,
    pub last_sync_at: Option<i64>,
}

fn keyring() -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
}

fn load_token() -> Option<String> {
    keyring().ok()?.get_password().ok().filter(|t| !t.trim().is_empty())
}

/// Connect with the saved token at startup and start the sync loop.
pub fn start(app: AppHandle, state: &AppState) {
    let discord = state.discord.clone();
    let lib = state.lib.clone();
    let jobs = state.jobs_notify.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(token) = load_token() {
            if let Err(e) = connect(&discord, &lib, &token).await {
                tracing::warn!("Discord connect at startup failed: {e}");
                set_status(&app, &discord, |s| s.last_error = Some(e.to_string()));
            }
        }
        sync_loop(app, discord, lib, jobs).await;
    });
    let (discord, lib) = (state.discord.clone(), state.lib.clone());
    tauri::async_runtime::spawn(links_loop(discord, lib));
}

/// Once a day, renew the saved Discord links so "Copy link" never has to wait for Discord.
/// Runs on its own, so a long history import doesn't hold it up.
async fn links_loop(discord: Arc<DiscordState>, lib: Arc<meme_core::Library>) {
    // Let the app start up and connect first.
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        let mut wait = Duration::from_secs(30 * 60);
        if let Some(client) = discord.client() {
            if sync::link_refresh_due(&lib) {
                match sync::refresh_links_pass(&lib, &client, Duration::from_secs(20)).await {
                    Ok(n) => tracing::info!("renewed {n} Discord links"),
                    Err(e) => {
                        tracing::warn!("renewing Discord links: {e:#}");
                        wait = Duration::from_secs(60 * 60);
                    }
                }
            }
        }
        tokio::time::sleep(wait).await;
    }
}

async fn connect(discord: &DiscordState, lib: &meme_core::Library, token: &str) -> Result<User, ApiError> {
    let client = Client::new(token).map_err(|e| ApiError::Network(e.to_string()))?;
    let me = client.me().await?;
    let limit = match sync::load_settings(lib).ok().and_then(|s| s.guild_id) {
        Some(g) => sync::guild_upload_limit(&client, &g).await,
        None => upload_limit(None),
    };
    discord.upload_limit.store(limit, Ordering::Relaxed);
    *discord.client.write().unwrap() = Some(client);
    *discord.bot.write().unwrap() = Some(me.clone());
    Ok(me)
}

/// Queue vault uploads for new memes now (instead of on the next sync pass), if uploads are on.
pub fn queue_uploads_if_on(lib: &meme_core::Library) {
    if sync::load_settings(lib).map(|s| s.auto_upload && s.vault_channel_id.is_some()).unwrap_or(false) {
        if let Err(e) = sync::queue_uploads(lib) {
            tracing::error!("queueing uploads: {e:#}");
        }
    }
}

fn set_status(app: &AppHandle, discord: &DiscordState, f: impl FnOnce(&mut SyncStatus)) {
    let snapshot = {
        let mut s = discord.status.lock().unwrap();
        f(&mut s);
        s.clone()
    };
    let _ = app.emit("discord-status", snapshot);
}

async fn sync_loop(app: AppHandle, discord: Arc<DiscordState>, lib: Arc<meme_core::Library>, jobs: Arc<Notify>) {
    loop {
        // Not connected but a token is saved (e.g. the internet was down at startup):
        // keep trying, so uploads and sync resume by themselves once it's back.
        let mut wait = POLL_EVERY;
        if discord.client().is_none() {
            if let Some(token) = load_token() {
                match connect(&discord, &lib, &token).await {
                    Ok(_) => {
                        tracing::info!("Discord reconnected");
                        set_status(&app, &discord, |s| s.last_error = None);
                        jobs.notify_waiters();
                    }
                    Err(e) => {
                        set_status(&app, &discord, |s| s.last_error = Some(format!("not connected: {e}")));
                        wait = RECONNECT_EVERY;
                    }
                }
            }
        }
        if let Some(client) = discord.client() {
            run_sync(&app, &discord, &lib, &jobs, &client).await;
            if backup::due(&lib).unwrap_or(false) {
                let limit = discord.upload_limit.load(Ordering::Relaxed);
                match backup::backup_now(&lib, &client, if limit > 0 { limit } else { upload_limit(None) }).await {
                    Ok(_) => tracing::info!("library backed up to Discord"),
                    Err(e) => tracing::warn!("backup failed: {e:#}"),
                }
                let _ = app.emit("discord-status", discord.status.lock().unwrap().clone());
            }
        }
        tokio::select! {
            _ = discord.wake.notified() => {}
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// One pass: finish importing history for every watched channel, then pick up new posts.
async fn run_sync(app: &AppHandle, discord: &DiscordState, lib: &meme_core::Library, jobs: &Notify, client: &Client) {
    let cursors: Vec<ChannelCursor> = match sync::list_cursors(lib) {
        Ok(c) => c.into_iter().filter(|c| c.watch).collect(),
        Err(e) => {
            tracing::error!("listing channels: {e:#}");
            return;
        }
    };
    set_status(app, discord, |s| {
        s.running = true;
        s.last_error = None;
        s.messages_scanned = 0;
        s.queued = 0;
    });

    // History is imported once; new posts are only picked up if the user asked for that.
    let keep_watching = sync::load_settings(lib).map(|s| s.keep_watching).unwrap_or(false);
    let mut error: Option<String> = None;
    'channels: for cur in cursors {
        let mut cur = cur;
        let label = format!("#{}", cur.name);
        if !cur.backfill_done {
            set_status(app, discord, |s| {
                s.phase = "Importing history".into();
                s.channel = label.clone();
            });
            loop {
                match sync::backfill_page(lib, client, &cur).await {
                    Ok(out) => {
                        set_status(app, discord, |s| {
                            s.messages_scanned += out.messages as u64;
                            s.queued += out.queued as u64;
                        });
                        if out.queued > 0 {
                            jobs.notify_waiters();
                            let _ = app.emit("library-changed", ());
                        }
                        if out.done {
                            break;
                        }
                        // Re-read the saved cursor so a crash right now resumes from this page.
                        match sync::list_cursors(lib).ok().and_then(|v| v.into_iter().find(|c| c.channel_id == cur.channel_id)) {
                            Some(c) => cur = c,
                            None => break,
                        }
                    }
                    Err(e) => {
                        tracing::warn!(channel = %label, "import page failed: {e}");
                        error = Some(format!("{label}: {e}"));
                        if matches!(e, ApiError::Unauthorized) {
                            break 'channels;
                        }
                        // Leave the cursor where it is; the next pass resumes from here.
                        continue 'channels;
                    }
                }
            }
        } else if keep_watching {
            set_status(app, discord, |s| {
                s.phase = "Checking for new memes".into();
                s.channel = label.clone();
            });
            match sync::poll_new(lib, client, &cur).await {
                Ok(n) => {
                    set_status(app, discord, |s| s.queued += n as u64);
                    if n > 0 {
                        jobs.notify_waiters();
                    }
                }
                Err(e) => {
                    error = Some(format!("{label}: {e}"));
                    if matches!(e, ApiError::Unauthorized) {
                        break 'channels;
                    }
                }
            }
        }
    }

    if sync::load_settings(lib).map(|s| s.auto_upload && s.vault_channel_id.is_some()).unwrap_or(false) {
        match sync::queue_uploads(lib) {
            Ok(n) if n > 0 => jobs.notify_waiters(),
            Ok(_) => {}
            Err(e) => tracing::error!("queueing uploads: {e:#}"),
        }
    }

    set_status(app, discord, |s| {
        s.running = false;
        s.phase = String::new();
        s.channel = String::new();
        s.last_error = error;
        s.last_sync_at = Some(meme_core::now_ms());
    });
    let _ = app.emit("library-changed", ());
}

// ------------------------------------------------------------------ commands

#[derive(Serialize)]
pub struct DiscordStatus {
    connected: bool,
    has_token: bool,
    bot: Option<User>,
    invite_url: Option<String>,
    settings: DiscordSettings,
    channels: Vec<ChannelCursor>,
    sync: SyncStatus,
    upload_limit: i64,
    backup: BackupStatus,
    /// Files skipped for being over the size limit: count and total bytes.
    skipped: (i64, i64),
}

#[tauri::command]
pub async fn discord_status(state: State<'_, AppState>) -> CmdResult<DiscordStatus> {
    let d = &state.discord;
    let bot = d.bot.read().unwrap().clone();
    Ok(DiscordStatus {
        connected: d.client().is_some(),
        has_token: load_token().is_some(),
        invite_url: bot.as_ref().map(|b| {
            format!("https://discord.com/oauth2/authorize?client_id={}&scope=bot&permissions={INVITE_PERMISSIONS}", b.id)
        }),
        bot,
        settings: sync::load_settings(&state.lib)?,
        channels: sync::list_cursors(&state.lib)?,
        sync: d.status.lock().unwrap().clone(),
        upload_limit: d.upload_limit.load(Ordering::Relaxed),
        backup: backup::status(&state.lib)?,
        skipped: sync::skipped_downloads(&state.lib)?,
    })
}

fn current_upload_limit(state: &AppState) -> i64 {
    let limit = state.discord.upload_limit.load(Ordering::Relaxed);
    if limit > 0 { limit } else { upload_limit(None) }
}

/// Download the files that were skipped for being over the size limit.
#[tauri::command]
pub async fn discord_download_skipped(state: State<'_, AppState>) -> CmdResult<usize> {
    let n = sync::queue_skipped(&state.lib)?;
    state.jobs_notify.notify_waiters();
    Ok(n)
}

#[tauri::command]
pub async fn discord_set_backup_enabled(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    backup::set_enabled(&state.lib, enabled)?;
    state.discord.wake.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn discord_set_backup_interval(state: State<'_, AppState>, days: i64) -> CmdResult<()> {
    backup::set_interval_days(&state.lib, days)?;
    state.discord.wake.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn discord_backup_now(state: State<'_, AppState>) -> CmdResult<BackupStatus> {
    let client = require_client(&state)?;
    Ok(backup::backup_now(&state.lib, &client, current_upload_limit(&state)).await?)
}

#[tauri::command]
pub async fn discord_list_backups(state: State<'_, AppState>) -> CmdResult<Vec<BackupEntry>> {
    let client = require_client(&state)?;
    Ok(backup::list(&state.lib, &client).await?)
}

/// Replace the library with a backup; returns how many meme files will be downloaded again.
#[tauri::command]
pub async fn discord_restore_backup(app: AppHandle, state: State<'_, AppState>, message_id: String) -> CmdResult<usize> {
    let client = require_client(&state)?;
    let n = backup::restore(&state.lib, &client, &message_id).await?;
    state.jobs_notify.notify_waiters();
    let _ = app.emit("library-changed", serde_json::json!({ "reset": true }));
    Ok(n)
}

/// Download again any meme whose file is missing on this computer.
#[tauri::command]
pub async fn discord_refetch_missing(state: State<'_, AppState>) -> CmdResult<usize> {
    let n = backup::queue_missing_files(&state.lib)?;
    state.jobs_notify.notify_waiters();
    Ok(n)
}

#[tauri::command]
pub async fn discord_connect(state: State<'_, AppState>, token: String) -> CmdResult<User> {
    let token = token.trim().trim_start_matches("Bot ").to_string();
    if token.is_empty() {
        return Err(CmdError("paste the bot token first".into()));
    }
    let me = connect(&state.discord, &state.lib, &token).await?;
    keyring()?.set_password(&token)?;
    state.discord.wake.notify_one();
    Ok(me)
}

#[tauri::command]
pub async fn discord_disconnect(state: State<'_, AppState>) -> CmdResult<()> {
    if let Ok(e) = keyring() {
        let _ = e.delete_credential();
    }
    *state.discord.client.write().unwrap() = None;
    *state.discord.bot.write().unwrap() = None;
    Ok(())
}

fn require_client(state: &AppState) -> CmdResult<Client> {
    state.discord.client().ok_or_else(|| CmdError("connect your Discord bot first".into()))
}

#[tauri::command]
pub async fn discord_guilds(state: State<'_, AppState>) -> CmdResult<Vec<Guild>> {
    Ok(require_client(&state)?.guilds().await?)
}

#[tauri::command]
pub async fn discord_channels(state: State<'_, AppState>, guild_id: String) -> CmdResult<Vec<Channel>> {
    let mut chans: Vec<Channel> = require_client(&state)?.channels(&guild_id).await?.into_iter().filter(|c| c.has_messages()).collect();
    chans.sort_by_key(|c| (c.position.unwrap_or(0), c.name.clone()));
    Ok(chans)
}

#[derive(Deserialize)]
pub struct WatchedChannel {
    id: String,
    name: String,
}

#[tauri::command]
pub async fn discord_save_settings(
    state: State<'_, AppState>,
    settings: DiscordSettings,
    channels: Vec<WatchedChannel>,
) -> CmdResult<()> {
    let guild = settings.guild_id.clone().unwrap_or_default();
    sync::save_settings(&state.lib, &settings)?;
    let list: Vec<(String, String)> = channels.into_iter().map(|c| (c.id, c.name)).collect();
    sync::set_watched(&state.lib, &guild, &list)?;
    if let (Some(client), false) = (state.discord.client(), guild.is_empty()) {
        let limit = sync::guild_upload_limit(&client, &guild).await;
        state.discord.upload_limit.store(limit, Ordering::Relaxed);
    }
    state.discord.wake.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn discord_sync_now(state: State<'_, AppState>) -> CmdResult<()> {
    require_client(&state)?;
    state.discord.wake.notify_one();
    Ok(())
}

/// Forget a channel's progress so its whole history is scanned again (already-downloaded files are skipped).
#[tauri::command]
pub async fn discord_rescan_channel(state: State<'_, AppState>, channel_id: String) -> CmdResult<()> {
    sync::reset_cursor(&state.lib, &channel_id)?;
    state.discord.wake.notify_one();
    Ok(())
}

#[derive(Serialize)]
pub struct CopyLinksResult {
    copied: usize,
    uploading: usize,
    missing: usize,
}

/// Copy working Discord links for the given memes (refreshing expired ones). Memes that aren't on
/// Discord yet get queued for upload when a vault channel is set.
#[tauri::command]
pub async fn copy_discord_links(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<CopyLinksResult> {
    let client = state.discord.client();
    let mut urls = Vec::new();
    let (mut uploading, mut missing) = (0, 0);
    let mut used = Vec::new();
    for (id, link) in ids.iter().zip(sync::fresh_links(&state.lib, client.as_ref(), &ids).await?) {
        match link {
            LinkResult::Ready { url } => {
                urls.push(url);
                used.push(*id);
            }
            LinkResult::Uploading => uploading += 1,
            LinkResult::NotOnDiscord => missing += 1,
        }
    }
    if uploading > 0 {
        state.jobs_notify.notify_waiters();
    }
    if !urls.is_empty() {
        crate::clipboard::set_text(&urls.join("\n"))?;
        let _ = state.lib.mark_used(&used);
    }
    Ok(CopyLinksResult { copied: urls.len(), uploading, missing })
}
