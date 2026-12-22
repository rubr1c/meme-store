//! App-side Discord glue: bot token storage, the background sync loop, and Tauri commands.

use crate::state::{AppState, CmdError, CmdResult};
use meme_discord::client::{upload_limit, Channel, Guild, User};
use meme_discord::backup::{self, BackupEntry, BackupStatus};
use meme_discord::bot::{self, BotInfo, BotSettings};
use meme_discord::gateway::{self, Event, Fatal};
use meme_discord::sync::{self, ChannelCursor, DiscordSettings, LinkResult};
use meme_discord::{ApiError, Client};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;

const KEYRING_SERVICE: &str = "meme-store";
const KEYRING_USER: &str = "discord-bot-token";
const POLL_EVERY: Duration = Duration::from_secs(120);
/// While a saved token can't connect (offline), try again this often.
const RECONNECT_EVERY: Duration = Duration::from_secs(30);

/// Bot permissions: View Channel, Send Messages, Attach Files, Read Message History, and
/// Add Reactions (the ✅ on memes taken from the inbox channel).
const INVITE_PERMISSIONS: u64 = 1024 | 2048 | 32768 | 65536 | 64;

#[derive(Default)]
pub struct DiscordState {
    pub client: RwLock<Option<Client>>,
    pub bot: RwLock<Option<User>>,
    pub status: Mutex<SyncStatus>,
    /// Max upload size for the configured server, in bytes.
    pub upload_limit: AtomicI64,
    /// Wakes the sync loop (e.g. after settings change or "Sync now").
    pub wake: Notify,
    /// The live connection that commands arrive on.
    pub commands: Mutex<CommandsStatus>,
    /// Restarts that connection (token or its on/off switch changed).
    pub commands_wake: Notify,
    /// Open `/meme` previews.
    pub sessions: bot::Sessions,
    /// One look at the inbox channel at a time.
    pub inbox: tokio::sync::Mutex<()>,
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

/// Whether `/meme` and "Save to Meme Store" work right now.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CommandsStatus {
    /// `off`, `connecting`, `listening` or `error`.
    pub state: String,
    pub error: Option<String>,
    /// The bot can be added to an account (commands in DMs and other servers).
    pub user_install: bool,
    /// Link that adds it to the user's account.
    pub install_url: Option<String>,
    /// Discord tells the bot about new posts, so the inbox is read at once (otherwise on
    /// the next sync, every 2 minutes).
    pub instant_inbox: bool,
}

fn keyring() -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
}

fn load_token() -> Option<String> {
    if crate::test_root().is_some() {
        return None;
    }
    keyring().ok()?.get_password().ok().filter(|t| !t.trim().is_empty())
}

/// Connect with the saved token at startup and start the sync loop.
pub fn start(app: AppHandle, state: &AppState) {
    let app2 = app.clone();
    let discord = state.discord.clone();
    let lib = state.lib.clone();
    let jobs = state.jobs_notify.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(token) = load_token() {
            if let Err(e) = connect(&discord, &lib, &token).await {
                tracing::warn!("Discord connect at startup failed: {e}");
                set_status(&app, &discord, |s| s.last_error = Some(e.to_string()));
            }
            discord.commands_wake.notify_one();
        }
        sync_loop(app, discord, lib, jobs).await;
    });
    let (discord, lib) = (state.discord.clone(), state.lib.clone());
    tauri::async_runtime::spawn(links_loop(discord, lib));
    tauri::async_runtime::spawn(commands_loop(app2, state.discord.clone(), state.lib.clone(), state.jobs_notify.clone()));
}

// ------------------------------------------------------------------ commands in Discord

fn set_commands(app: &AppHandle, discord: &DiscordState, f: impl FnOnce(&mut CommandsStatus)) {
    let snapshot = {
        let mut s = discord.commands.lock().unwrap();
        f(&mut s);
        s.clone()
    };
    let _ = app.emit("discord-commands", snapshot);
}

/// Append a line to `bot.log` next to the library (what the bot did in Discord and why it
/// isn't listening, if it isn't). Started over once it passes 300 KB.
fn bot_log(app: &AppHandle, line: &str) {
    use std::io::Write;
    tracing::info!("bot: {line}");
    let Ok(dir) = app.path().app_data_dir() else { return };
    let path = dir.join("bot.log");
    if std::fs::metadata(&path).map(|m| m.len() > 300 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", utc_stamp(meme_core::now_ms()));
    }
}

/// `2026-12-20 18:04:05Z` for a time in ms since 1970.
fn utc_stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970 to a calendar date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Read the inbox channel now (if one is set). Also the first look after it was chosen,
/// which only notes where the channel stands.
async fn check_inbox(app: &AppHandle, discord: &DiscordState, lib: &meme_core::Library, jobs: &Notify) {
    let Some(client) = discord.client() else { return };
    let _one_at_a_time = discord.inbox.lock().await;
    match bot::poll_inbox(lib, &client).await {
        Ok(0) => {}
        Ok(n) => {
            bot_log(app, &format!("inbox: {n} new"));
            jobs.notify_waiters();
        }
        Err(e) => bot_log(app, &format!("inbox: {e:#}")),
    }
}

/// Keep the bot listening for `/meme`, "Save to Meme Store" and inbox posts while it is
/// connected and switched on.
async fn commands_loop(app: AppHandle, discord: Arc<DiscordState>, lib: Arc<meme_core::Library>, jobs: Arc<Notify>) {
    let mut intents = gateway::INTENT_GUILD_MESSAGES | gateway::INTENT_MESSAGE_CONTENT;
    // Wait here before the next try, unless something changes first.
    let pause = |d: Duration| {
        let discord = discord.clone();
        async move {
            tokio::select! {
                _ = discord.commands_wake.notified() => {}
                _ = tokio::time::sleep(d) => {}
            }
        }
    };
    loop {
        let on = bot::load_bot_settings(&lib).on;
        let Some(client) = discord.client().filter(|_| on) else {
            set_commands(&app, &discord, |s| {
                s.state = "off".into();
                s.error = None;
            });
            pause(Duration::from_secs(15)).await;
            continue;
        };
        set_commands(&app, &discord, |s| s.state = "connecting".into());
        let ready = async {
            let info = bot::prepare(&lib, &client).await?;
            anyhow::Ok((info, client.gateway_url().await?))
        };
        let (info, url) = match ready.await {
            Ok(x) => x,
            Err(e) => {
                bot_log(&app, &format!("can't start: {e:#}"));
                set_commands(&app, &discord, |s| {
                    s.state = "error".into();
                    s.error = Some(format!("{e:#}"));
                });
                pause(Duration::from_secs(60)).await;
                continue;
            }
        };
        set_commands(&app, &discord, |s| {
            s.user_install = info.user_install;
            s.install_url = Some(info.install_url());
            s.instant_inbox = intents != 0;
        });
        let info = Arc::new(info);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (gw_client, gw_url) = (client.clone(), url.clone());
        let task = tauri::async_runtime::spawn(async move { gateway::run(&gw_client, &gw_url, intents, tx).await });
        let restart = loop {
            let event = tokio::select! {
                e = rx.recv() => e,
                _ = discord.commands_wake.notified() => break true,
            };
            let Some(event) = event else { break false };
            match event {
                Event::Ready => {
                    bot_log(&app, if info.user_install { "listening (server, DMs and other servers)" } else { "listening (the server only)" });
                    set_commands(&app, &discord, |s| {
                        s.state = "listening".into();
                        s.error = None;
                    });
                    // Catch up on what was sent in while the app was closed.
                    let (app, discord, lib, jobs) = (app.clone(), discord.clone(), lib.clone(), jobs.clone());
                    tauri::async_runtime::spawn(async move { check_inbox(&app, &discord, &lib, &jobs).await });
                }
                Event::Reconnecting(why) => {
                    bot_log(&app, &format!("reconnecting: {why}"));
                    set_commands(&app, &discord, |s| s.state = "connecting".into());
                }
                Event::Interaction(it) => {
                    let (app, discord, lib, jobs, client, info) = (app.clone(), discord.clone(), lib.clone(), jobs.clone(), client.clone(), info.clone());
                    tauri::async_runtime::spawn(async move {
                        let done = bot::handle(&lib, &client, &info, &discord.sessions, &it).await;
                        // Suggestions come with every key press: not worth a line each.
                        if it["type"].as_u64() != Some(4) {
                            bot_log(&app, &done.log);
                        }
                        if done.queued {
                            jobs.notify_waiters();
                        }
                    });
                }
                Event::Message { channel_id, from_bot } => {
                    if !from_bot && bot::load_bot_settings(&lib).inbox_channel_id.as_deref() == Some(channel_id.as_str()) {
                        let (app, discord, lib, jobs) = (app.clone(), discord.clone(), lib.clone(), jobs.clone());
                        tauri::async_runtime::spawn(async move { check_inbox(&app, &discord, &lib, &jobs).await });
                    }
                }
            }
        };
        if restart {
            task.abort();
            continue;
        }
        // The connection was given up.
        match task.await {
            // No leave to hear about new posts: commands still work, and the inbox is read
            // on every sync instead.
            Ok(Fatal::Intents) if intents != 0 => {
                bot_log(&app, "Discord won't send new posts (Message Content Intent is off); the inbox is checked every 2 minutes instead");
                intents = 0;
            }
            Ok(Fatal::Stopped) => {}
            // The connection's task died: don't spin, try again in a while.
            Err(e) => {
                bot_log(&app, &format!("stopped: {e}"));
                set_commands(&app, &discord, |s| s.state = "connecting".into());
                pause(Duration::from_secs(30)).await;
            }
            Ok(fatal) => {
                bot_log(&app, &format!("stopped: {fatal}"));
                set_commands(&app, &discord, |s| {
                    s.state = "error".into();
                    s.error = Some(fatal.to_string());
                });
                pause(Duration::from_secs(5 * 60)).await;
            }
        }
    }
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
                        discord.commands_wake.notify_one();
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
            // Also here, in case the live connection missed a post.
            check_inbox(&app, &discord, &lib, &jobs).await;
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
    set_status(app, discord, |s| {
        s.running = true;
        s.last_error = None;
        s.messages_scanned = 0;
        s.queued = 0;
    });
    let settings = sync::load_settings(lib).unwrap_or_default();
    let mut error: Option<String> = None;

    // Threads and forum posts get their own rows first, then are read like channels.
    let mut open_threads: Vec<String> = Vec::new();
    if settings.threads {
        set_status(app, discord, |s| {
            s.phase = "Looking for threads".into();
            s.channel = String::new();
        });
        match sync::discover_threads(lib, client).await {
            Ok(t) => {
                if t.new > 0 {
                    tracing::info!("found {} threads and forum posts to import", t.new);
                }
                open_threads = t.open;
            }
            Err(e) => {
                tracing::warn!("listing threads failed: {e}");
                error = Some(format!("threads: {e}"));
            }
        }
    }
    let all: Vec<ChannelCursor> = match sync::all_cursors(lib) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("listing channels: {e:#}");
            return;
        }
    };
    let name_of = |id: &str| all.iter().find(|c| c.channel_id == id).map(|c| c.name.clone()).unwrap_or_default();
    let cursors: Vec<ChannelCursor> = all.iter().filter(|c| c.watch && (settings.threads || c.parent_id.is_none())).cloned().collect();

    // History is imported once; new posts are only picked up if the user asked for that.
    let keep_watching = settings.keep_watching;
    'channels: for cur in cursors {
        let mut cur = cur;
        let label = match &cur.parent_id {
            Some(p) => format!("#{} › {}", name_of(p), cur.name),
            None => format!("#{}", cur.name),
        };
        // A closed thread gets no new posts: don't ask Discord about hundreds of them.
        if cur.backfill_done && cur.parent_id.is_some() && !open_threads.contains(&cur.channel_id) {
            continue;
        }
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
                        match sync::all_cursors(lib).ok().and_then(|v| v.into_iter().find(|c| c.channel_id == cur.channel_id)) {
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
    /// Using the bot from inside Discord.
    commands: CommandsView,
}

#[derive(Serialize)]
pub struct CommandsView {
    #[serde(flatten)]
    status: CommandsStatus,
    settings: BotSettings,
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
        commands: CommandsView { status: d.commands.lock().unwrap().clone(), settings: bot::load_bot_settings(&state.lib) },
    })
}

/// Switch the bot's commands on or off, open `/meme` to the server, choose the inbox channel.
#[tauri::command]
pub async fn discord_set_commands(app: AppHandle, state: State<'_, AppState>, settings: BotSettings) -> CmdResult<()> {
    let before = bot::load_bot_settings(&state.lib);
    bot::save_bot_settings(&state.lib, &settings)?;
    if before.on != settings.on {
        state.discord.commands_wake.notify_one();
    }
    if before.inbox_channel_id != settings.inbox_channel_id {
        // Note where the channel stands now, so only posts from this moment on are added.
        check_inbox(&app, &state.discord, &state.lib, &state.jobs_notify).await;
    }
    Ok(())
}

/// Let the bot be added to the user's own account (so its commands work in DMs and other
/// servers) and return the link that adds it.
#[tauri::command]
pub async fn discord_user_install(app: AppHandle, state: State<'_, AppState>) -> CmdResult<String> {
    let client = require_client(&state)?;
    let info: BotInfo = bot::enable_user_install(&state.lib, &client).await?;
    let url = info.install_url();
    set_commands(&app, &state.discord, |s| {
        s.user_install = info.user_install;
        s.install_url = Some(url.clone());
    });
    // The running connection keeps the old application details: start it again.
    state.discord.commands_wake.notify_one();
    Ok(url)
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
    state.discord.commands_wake.notify_one();
    Ok(me)
}

#[tauri::command]
pub async fn discord_disconnect(state: State<'_, AppState>) -> CmdResult<()> {
    if let Ok(e) = keyring() {
        let _ = e.delete_credential();
    }
    *state.discord.client.write().unwrap() = None;
    *state.discord.bot.write().unwrap() = None;
    state.discord.commands_wake.notify_one();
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
    let mut chans: Vec<Channel> = require_client(&state)?.channels(&guild_id).await?.into_iter().filter(|c| c.importable()).collect();
    chans.sort_by_key(|c| (c.position.unwrap_or(0), c.name.clone()));
    Ok(chans)
}

#[derive(Deserialize)]
pub struct WatchedChannel {
    id: String,
    name: String,
    /// Discord's channel type (so a forum is known as one).
    #[serde(default, rename = "type")]
    kind: i64,
}

#[tauri::command]
pub async fn discord_save_settings(
    state: State<'_, AppState>,
    settings: DiscordSettings,
    channels: Vec<WatchedChannel>,
) -> CmdResult<()> {
    let guild = settings.guild_id.clone().unwrap_or_default();
    sync::save_settings(&state.lib, &settings)?;
    let list: Vec<(String, String, i64)> = channels.into_iter().map(|c| (c.id, c.name, c.kind)).collect();
    sync::set_watched_kinds(&state.lib, &guild, &list)?;
    if let (Some(client), false) = (state.discord.client(), guild.is_empty()) {
        let limit = sync::guild_upload_limit(&client, &guild).await;
        state.discord.upload_limit.store(limit, Ordering::Relaxed);
    }
    state.discord.wake.notify_one();
    Ok(())
}

/// Send every meme that has no copy on Discord to the vault now, trying failed ones again.
/// Returns how many are waiting to upload.
#[tauri::command]
pub async fn discord_upload_missing(state: State<'_, AppState>) -> CmdResult<usize> {
    if sync::load_settings(&state.lib)?.vault_channel_id.is_none() {
        return Err(CmdError("pick a vault channel in the Discord settings first".into()));
    }
    meme_core::jobs::retry_failed(&state.lib.conn(), Some(meme_core::jobs::UPLOAD))?;
    sync::queue_uploads(&state.lib)?;
    let waiting: i64 = state.lib.conn().query_row(
        "SELECT COUNT(*) FROM jobs j JOIN items i ON i.id = j.item_id
         WHERE j.kind = 'upload' AND j.status IN ('queued', 'running') AND i.deleted_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    state.jobs_notify.notify_waiters();
    Ok(waiting as usize)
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
