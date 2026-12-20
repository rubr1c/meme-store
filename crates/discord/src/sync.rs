//! Discord ⇄ library sync: history import with resumable cursors, downloads with URL refresh,
//! background uploads to a vault channel, and fresh links for copying.

use crate::client::{is_discord_cdn, is_forum_kind, snowflake_ms, upload_limit, url_expiry_ms, ApiError, Channel, Client, Message, Page};
use anyhow::Result;
use futures_util::StreamExt;
use meme_core::jobs::{self, Failure};
use meme_core::library::AddOptions;
use meme_core::{now_ms, Library};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

pub const KEY_GUILD: &str = "discord_guild_id";
pub const KEY_GUILD_NAME: &str = "discord_guild_name";
pub const KEY_VAULT: &str = "discord_vault_channel";
pub const KEY_AUTO_UPLOAD: &str = "discord_auto_upload";
pub const KEY_FOLDER_ROOT: &str = "discord_folder_root";
pub const KEY_MAX_DOWNLOAD_MB: &str = "discord_max_download_mb";
pub const KEY_KEEP_WATCHING: &str = "discord_keep_watching";
pub const KEY_THREADS: &str = "discord_threads";
pub const KEY_SHRINK: &str = "discord_shrink_uploads";

/// Files bigger than this download in their own lane, one at a time, after the rest.
pub const BIG_FILE_BYTES: i64 = 25 * 1024 * 1024;
const MB: i64 = 1024 * 1024;

const MEDIA_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif", "mp4", "webm", "mov", "mkv", "m4v"];
/// Sounds (0.4.0). `.ogg` is here and not above: Discord's voice messages are `.ogg` too.
const SOUND_EXTS: &[&str] = &["mp3", "m4a", "ogg", "oga", "opus", "wav", "flac", "aac"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscordSettings {
    pub guild_id: Option<String>,
    pub guild_name: Option<String>,
    pub vault_channel_id: Option<String>,
    pub auto_upload: bool,
    pub folder_root: String,
    /// Skip downloading files bigger than this many MB (0 = download everything).
    #[serde(default)]
    pub max_download_mb: i64,
    /// After a channel's history is imported, keep checking it for new posts.
    #[serde(default)]
    pub keep_watching: bool,
    /// Import a channel's threads with it, and the posts of forum channels.
    #[serde(default = "yes")]
    pub threads: bool,
    /// A meme over the upload limit goes to the vault as a smaller copy that fits.
    #[serde(default = "yes")]
    pub shrink_big: bool,
}

fn yes() -> bool {
    true
}

impl Default for DiscordSettings {
    fn default() -> Self {
        Self {
            guild_id: None,
            guild_name: None,
            vault_channel_id: None,
            auto_upload: false,
            folder_root: String::new(),
            max_download_mb: 0,
            keep_watching: false,
            threads: true,
            shrink_big: true,
        }
    }
}

pub fn load_settings(lib: &Library) -> Result<DiscordSettings> {
    Ok(DiscordSettings {
        guild_id: lib.get_setting(KEY_GUILD)?.filter(|s| !s.is_empty()),
        guild_name: lib.get_setting(KEY_GUILD_NAME)?.filter(|s| !s.is_empty()),
        vault_channel_id: lib.get_setting(KEY_VAULT)?.filter(|s| !s.is_empty()),
        auto_upload: lib.get_setting(KEY_AUTO_UPLOAD)?.as_deref() == Some("1"),
        folder_root: lib.get_setting(KEY_FOLDER_ROOT)?.unwrap_or_else(|| "Discord".into()),
        max_download_mb: lib.get_setting(KEY_MAX_DOWNLOAD_MB)?.and_then(|s| s.parse().ok()).unwrap_or(0),
        keep_watching: lib.get_setting(KEY_KEEP_WATCHING)?.as_deref() == Some("1"),
        threads: lib.get_setting(KEY_THREADS)?.as_deref() != Some("0"),
        shrink_big: lib.get_setting(KEY_SHRINK)?.as_deref() != Some("0"),
    })
}

pub fn save_settings(lib: &Library, s: &DiscordSettings) -> Result<()> {
    lib.set_setting(KEY_GUILD, s.guild_id.as_deref().unwrap_or(""))?;
    lib.set_setting(KEY_GUILD_NAME, s.guild_name.as_deref().unwrap_or(""))?;
    lib.set_setting(KEY_VAULT, s.vault_channel_id.as_deref().unwrap_or(""))?;
    lib.set_setting(KEY_AUTO_UPLOAD, if s.auto_upload { "1" } else { "0" })?;
    lib.set_setting(KEY_FOLDER_ROOT, if s.folder_root.trim().is_empty() { "Discord" } else { s.folder_root.trim() })?;
    lib.set_setting(KEY_MAX_DOWNLOAD_MB, &s.max_download_mb.max(0).to_string())?;
    lib.set_setting(KEY_KEEP_WATCHING, if s.keep_watching { "1" } else { "0" })?;
    lib.set_setting(KEY_THREADS, if s.threads { "1" } else { "0" })?;
    lib.set_setting(KEY_SHRINK, if s.shrink_big { "1" } else { "0" })?;
    Ok(())
}

fn max_download_bytes(lib: &Library) -> i64 {
    lib.get_setting(KEY_MAX_DOWNLOAD_MB).ok().flatten().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0).max(0) * MB
}

/// Job kind for downloading a file of this size.
pub fn download_kind(size: i64) -> &'static str {
    if size > BIG_FILE_BYTES { jobs::DOWNLOAD_BIG } else { jobs::DOWNLOAD }
}

/// Files that were skipped for being over the size limit: (count, total bytes).
pub fn skipped_downloads(lib: &Library) -> Result<(i64, i64)> {
    Ok(lib.conn().query_row(
        "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM discord_refs d
         WHERE d.item_id IS NULL AND d.origin = 'imported'
           AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.kind IN ('download','download_big')
                           AND json_extract(j.payload, '$.ref_id') = d.id)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// Queue the skipped files anyway, ignoring the size limit.
pub fn queue_skipped(lib: &Library) -> Result<usize> {
    let conn = lib.conn();
    let rows: Vec<(i64, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT d.id, d.size FROM discord_refs d
             WHERE d.item_id IS NULL AND d.origin = 'imported'
               AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.kind IN ('download','download_big')
                               AND json_extract(j.payload, '$.ref_id') = d.id)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (id, size) in &rows {
        jobs::enqueue(&conn, download_kind(*size), None, serde_json::json!({ "ref_id": id, "force": true }))?;
    }
    Ok(rows.len())
}

/// What happened to a download job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Downloaded {
    Item(i64),
    /// Over the size limit; left on Discord until the user asks for it.
    Skipped,
}

impl Downloaded {
    pub fn item(self) -> Option<i64> {
        match self {
            Downloaded::Item(id) => Some(id),
            Downloaded::Skipped => None,
        }
    }
}

// ------------------------------------------------------------------ cursors

#[derive(Debug, Clone, Serialize)]
pub struct ChannelCursor {
    pub channel_id: String,
    pub guild_id: String,
    pub name: String,
    pub oldest_seen_id: Option<String>,
    pub newest_seen_id: Option<String>,
    pub backfill_done: bool,
    pub watch: bool,
    /// Media found in this channel so far.
    pub found: i64,
    /// Of those, already downloaded into the library.
    pub downloaded: i64,
    /// For a thread or forum post: the channel it belongs to.
    pub parent_id: Option<String>,
    /// Discord's channel type (15 and 16: forums, which only hold posts).
    pub kind: i64,
    /// This channel's old (closed) threads have all been listed.
    pub threads_done: bool,
}

fn cursor_from_row(r: &rusqlite::Row) -> rusqlite::Result<ChannelCursor> {
    Ok(ChannelCursor {
        channel_id: r.get(0)?,
        guild_id: r.get(1)?,
        name: r.get(2)?,
        oldest_seen_id: r.get(3)?,
        newest_seen_id: r.get(4)?,
        backfill_done: r.get(5)?,
        watch: r.get(6)?,
        found: r.get(7)?,
        downloaded: r.get(8)?,
        parent_id: r.get(9)?,
        kind: r.get(10)?,
        threads_done: r.get(11)?,
    })
}

/// The channels chosen for import, as the user sees them: a channel's threads and forum
/// posts count as part of it (its numbers, and whether its import is finished).
pub fn list_cursors(lib: &Library) -> Result<Vec<ChannelCursor>> {
    const OF_CHANNEL: &str = "d.origin = 'imported' AND (d.channel_id = c.channel_id
        OR d.channel_id IN (SELECT t.channel_id FROM import_cursors t WHERE t.parent_id = c.channel_id))";
    let conn = lib.conn();
    let mut stmt = conn.prepare(&format!(
        "SELECT c.channel_id, c.guild_id, c.name, c.oldest_seen_id, c.newest_seen_id,
                c.backfill_done AND NOT EXISTS (SELECT 1 FROM import_cursors t WHERE t.parent_id = c.channel_id AND t.backfill_done = 0),
                c.watch,
                (SELECT COUNT(*) FROM discord_refs d WHERE {OF_CHANNEL}),
                (SELECT COUNT(*) FROM discord_refs d WHERE {OF_CHANNEL} AND d.item_id IS NOT NULL),
                c.parent_id, c.kind, c.threads_done
         FROM import_cursors c WHERE c.parent_id IS NULL ORDER BY c.name"
    ))?;
    let rows = stmt.query_map([], cursor_from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Every row there is, threads and forum posts included, each with its own progress (what
/// the sync works through). Channels come before their threads.
pub fn all_cursors(lib: &Library) -> Result<Vec<ChannelCursor>> {
    let conn = lib.conn();
    let mut stmt = conn.prepare(
        "SELECT c.channel_id, c.guild_id, c.name, c.oldest_seen_id, c.newest_seen_id, c.backfill_done, c.watch,
                (SELECT COUNT(*) FROM discord_refs d WHERE d.channel_id = c.channel_id AND d.origin = 'imported'),
                (SELECT COUNT(*) FROM discord_refs d WHERE d.channel_id = c.channel_id AND d.origin = 'imported' AND d.item_id IS NOT NULL),
                c.parent_id, c.kind, c.threads_done
         FROM import_cursors c ORDER BY c.parent_id IS NOT NULL, c.name",
    )?;
    let rows = stmt.query_map([], cursor_from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Mark which channels to import/watch. Channels not listed stop being watched (their progress is kept).
pub fn set_watched(lib: &Library, guild_id: &str, channels: &[(String, String)]) -> Result<()> {
    let with_kind: Vec<(String, String, i64)> = channels.iter().map(|(id, name)| (id.clone(), name.clone(), 0)).collect();
    set_watched_kinds(lib, guild_id, &with_kind)
}

/// [`set_watched`] with each channel's Discord type (so forums are known as such). A
/// channel's threads follow it.
pub fn set_watched_kinds(lib: &Library, guild_id: &str, channels: &[(String, String, i64)]) -> Result<()> {
    let mut conn = lib.conn();
    let tx = conn.transaction()?;
    tx.execute("UPDATE import_cursors SET watch = 0", [])?;
    for (id, name, kind) in channels {
        tx.execute(
            "INSERT INTO import_cursors(channel_id, guild_id, name, watch, kind) VALUES (?1, ?2, ?3, 1, ?4)
             ON CONFLICT(channel_id) DO UPDATE SET watch = 1, name = excluded.name, guild_id = excluded.guild_id,
                 kind = CASE WHEN excluded.kind != 0 THEN excluded.kind ELSE kind END",
            params![id, guild_id, name, kind],
        )?;
    }
    tx.execute(
        "UPDATE import_cursors SET watch = COALESCE((SELECT p.watch FROM import_cursors p WHERE p.channel_id = import_cursors.parent_id), 0)
         WHERE parent_id IS NOT NULL",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

/// Forget a channel's progress (and its threads'), so everything is read again.
pub fn reset_cursor(lib: &Library, channel_id: &str) -> Result<()> {
    lib.conn().execute(
        "UPDATE import_cursors SET oldest_seen_id = NULL, newest_seen_id = NULL, backfill_done = 0, threads_done = 0
         WHERE channel_id = ?1 OR parent_id = ?1",
        [channel_id],
    )?;
    Ok(())
}

// ------------------------------------------------------------------ threads and forum posts

fn add_thread(lib: &Library, guild_id: &str, t: &Channel) -> Result<usize> {
    let Some(parent) = t.parent_id.as_deref() else { return Ok(0) };
    let name = t.name.clone().unwrap_or_default();
    let conn = lib.conn();
    let added = conn.execute(
        "INSERT OR IGNORE INTO import_cursors(channel_id, guild_id, name, parent_id, kind, watch) VALUES (?1, ?2, ?3, ?4, ?5, 1)",
        params![t.id, guild_id, name, parent, i64::from(t.kind)],
    )?;
    if added == 0 {
        conn.execute("UPDATE import_cursors SET name = ?2 WHERE channel_id = ?1 AND parent_id IS NOT NULL", params![t.id, name])?;
    }
    Ok(added)
}

/// What [`discover_threads`] saw.
#[derive(Debug, Default)]
pub struct Threads {
    /// Threads and forum posts not known before.
    pub new: usize,
    /// Ids of the open ones: only these can get new posts.
    pub open: Vec<String>,
}

/// Find the threads and forum posts of the watched channels and give each its own row, so
/// the import reads them like channels.
///
/// A channel's closed threads are listed once (all pages). Open ones come from one request
/// for the whole server, asked again on every pass while there is something to look for:
/// a channel not yet listed, or "keep checking for new posts".
pub async fn discover_threads(lib: &Library, client: &Client) -> Result<Threads, ApiError> {
    let db = |e: anyhow::Error| ApiError::Network(e.to_string());
    let cursors = all_cursors(lib).map_err(db)?;
    let parents: Vec<&ChannelCursor> = cursors.iter().filter(|c| c.watch && c.parent_id.is_none()).collect();
    let pending: Vec<&ChannelCursor> = parents.iter().copied().filter(|c| !c.threads_done).collect();
    let keep_watching = lib.get_setting(KEY_KEEP_WATCHING).ok().flatten().as_deref() == Some("1");
    let mut out = Threads::default();
    if parents.is_empty() || (pending.is_empty() && !keep_watching) {
        return Ok(out);
    }
    let mut guilds: Vec<&str> = parents.iter().map(|c| c.guild_id.as_str()).collect();
    guilds.sort_unstable();
    guilds.dedup();
    for guild in guilds {
        for t in client.active_threads(guild).await? {
            if t.parent_id.as_deref().is_some_and(|p| parents.iter().any(|c| c.channel_id == p)) {
                out.new += add_thread(lib, guild, &t).map_err(db)?;
                out.open.push(t.id.clone());
            }
        }
    }
    for p in pending {
        let mut before: Option<String> = None;
        loop {
            let (threads, more) = match client.archived_threads(&p.channel_id, before.as_deref()).await {
                Ok(page) => page,
                Err(e) if e.is_transient() || matches!(e, ApiError::Unauthorized) => return Err(e),
                // A voice channel, or one whose old threads the bot may not list: nothing there.
                Err(e) => {
                    tracing::debug!(channel = %p.name, "no threads listed: {e}");
                    break;
                }
            };
            for t in &threads {
                out.new += add_thread(lib, &p.guild_id, t).map_err(db)?;
            }
            before = threads.last().and_then(|t| t.thread_metadata.as_ref()).and_then(|m| m.archive_timestamp.clone());
            if !more || before.is_none() {
                break;
            }
        }
        lib.conn().execute("UPDATE import_cursors SET threads_done = 1 WHERE channel_id = ?1", [&p.channel_id]).map_err(|e| ApiError::Network(e.to_string()))?;
    }
    Ok(out)
}

// ------------------------------------------------------------------ importing history

#[derive(Debug, Clone, Default, Serialize)]
pub struct PageOutcome {
    pub messages: usize,
    pub queued: usize,
    pub done: bool,
}

pub(crate) struct Found {
    pub(crate) attachment_id: String,
    pub(crate) filename: String,
    pub(crate) size: i64,
    pub(crate) url: String,
    pub(crate) expires: Option<i64>,
    /// A voice message: somebody talking, not a meme. The import leaves these out; saving
    /// one on purpose (*Save to Meme Store*, the inbox channel) takes it.
    pub(crate) voice: bool,
}

pub(crate) fn media_in(msg: &Message) -> Vec<Found> {
    let mut out = Vec::new();
    for a in &msg.attachments {
        let ext = a.filename.rsplit('.').next().unwrap_or("").to_lowercase();
        let ct = a.content_type.as_deref().unwrap_or("");
        let sound = ct.starts_with("audio/") || SOUND_EXTS.contains(&ext.as_str());
        if ct.starts_with("image/") || ct.starts_with("video/") || MEDIA_EXTS.contains(&ext.as_str()) || sound {
            out.push(Found {
                attachment_id: a.id.clone(),
                filename: a.filename.clone(),
                size: a.size,
                url: a.url.clone(),
                expires: url_expiry_ms(&a.url),
                voice: sound && a.waveform.is_some(),
            });
        }
    }
    for (i, e) in msg.embeds.iter().enumerate() {
        let media = match e.kind.as_deref() {
            Some("gifv") => e.video.as_ref().and_then(|v| v.url.clone()).or_else(|| e.thumbnail.as_ref().and_then(|t| t.url.clone())),
            Some("image") => e.thumbnail.as_ref().and_then(|t| t.url.clone()).or_else(|| e.url.clone()),
            _ => None,
        };
        if let Some(url) = media {
            let name = url.split('?').next().unwrap_or(&url).rsplit('/').next().unwrap_or("embed").to_string();
            out.push(Found {
                attachment_id: format!("embed:{}:{i}", msg.id),
                filename: name,
                size: 0,
                expires: url_expiry_ms(&url),
                url,
                voice: false,
            });
        }
    }
    out
}

/// Save refs + download jobs for a page of messages. Returns how many new downloads were queued.
fn record(lib: &Library, guild_id: &str, msgs: &[Message]) -> Result<usize> {
    let mut conn = lib.conn();
    let tx = conn.transaction()?;
    let mut queued = 0;
    for m in msgs {
        let posted = snowflake_ms(&m.id).unwrap_or_else(now_ms);
        for f in media_in(m).into_iter().filter(|f| !f.voice) {
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO discord_refs(guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'imported', ?9)",
                params![guild_id, m.channel_id, m.id, f.attachment_id, f.filename, f.size, f.url, f.expires, posted],
            )?;
            if inserted == 1 {
                let ref_id = tx.last_insert_rowid();
                jobs::enqueue(&tx, download_kind(f.size), None, serde_json::json!({ "ref_id": ref_id }))?;
                queued += 1;
            }
        }
    }
    tx.commit()?;
    Ok(queued)
}

pub(crate) fn max_id<'a>(a: Option<&'a str>, b: &'a str) -> &'a str {
    match a {
        Some(a) if a.len() > b.len() || (a.len() == b.len() && a > b) => a,
        _ => b,
    }
}

/// Fetch one older page of a channel's history (resumes from the saved cursor).
pub async fn backfill_page(lib: &Library, client: &Client, cur: &ChannelCursor) -> Result<PageOutcome, ApiError> {
    if is_forum_kind(cur.kind) && cur.parent_id.is_none() {
        // A forum has no messages of its own: its posts are threads, each with its own row.
        lib.conn()
            .execute("UPDATE import_cursors SET backfill_done = 1 WHERE channel_id = ?1", [&cur.channel_id])
            .map_err(|e| ApiError::Network(e.to_string()))?;
        return Ok(PageOutcome { messages: 0, queued: 0, done: true });
    }
    let page = match &cur.oldest_seen_id {
        Some(id) => Page::Before(id),
        None => Page::Latest,
    };
    let msgs = client.messages(&cur.channel_id, page).await?;
    let queued = record(lib, &cur.guild_id, &msgs).map_err(|e| ApiError::Network(e.to_string()))?;
    let done = msgs.len() < 100;
    // Messages come newest first.
    let oldest = msgs.last().map(|m| m.id.clone()).or(cur.oldest_seen_id.clone());
    let newest = match (msgs.first(), &cur.newest_seen_id) {
        (Some(m), n) => Some(max_id(n.as_deref(), &m.id).to_string()),
        (None, n) => n.clone(),
    };
    lib.conn()
        .execute(
            "UPDATE import_cursors SET oldest_seen_id = ?2, newest_seen_id = ?3, backfill_done = ?4 WHERE channel_id = ?1",
            params![cur.channel_id, oldest, newest, done],
        )
        .map_err(|e| ApiError::Network(e.to_string()))?;
    Ok(PageOutcome { messages: msgs.len(), queued, done })
}

/// Pick up messages posted since the last sync.
pub async fn poll_new(lib: &Library, client: &Client, cur: &ChannelCursor) -> Result<usize, ApiError> {
    if is_forum_kind(cur.kind) && cur.parent_id.is_none() {
        return Ok(0);
    }
    // A channel that was empty when its history was read has no newest message yet: start
    // from the very first one.
    let mut after = cur.newest_seen_id.clone().unwrap_or_else(|| "0".into());
    let mut queued = 0;
    for _ in 0..50 {
        let msgs = client.messages(&cur.channel_id, Page::After(&after)).await?;
        if msgs.is_empty() {
            break;
        }
        queued += record(lib, &cur.guild_id, &msgs).map_err(|e| ApiError::Network(e.to_string()))?;
        for m in &msgs {
            after = max_id(Some(&after), &m.id).to_string();
        }
        lib.conn()
            .execute("UPDATE import_cursors SET newest_seen_id = ?2 WHERE channel_id = ?1", params![cur.channel_id, after])
            .map_err(|e| ApiError::Network(e.to_string()))?;
        if msgs.len() < 100 {
            break;
        }
    }
    Ok(queued)
}

// ------------------------------------------------------------------ downloads

#[derive(Debug, Clone)]
struct RefRow {
    item_id: Option<i64>,
    guild_id: String,
    channel_id: String,
    message_id: String,
    attachment_id: String,
    filename: String,
    size: i64,
    url: String,
    expires: Option<i64>,
    posted_at: i64,
}

fn load_ref(lib: &Library, ref_id: i64) -> Result<Option<RefRow>> {
    Ok(lib
        .conn()
        .query_row(
            "SELECT item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, posted_at
             FROM discord_refs WHERE id = ?1",
            [ref_id],
            |r| {
                Ok(RefRow {
                    item_id: r.get(0)?,
                    guild_id: r.get(1)?,
                    channel_id: r.get(2)?,
                    message_id: r.get(3)?,
                    attachment_id: r.get(4)?,
                    filename: r.get(5)?,
                    size: r.get(6)?,
                    url: r.get(7)?,
                    expires: r.get(8)?,
                    posted_at: r.get(9)?,
                })
            },
        )
        .optional()?)
}

fn set_ref_url(lib: &Library, ref_id: i64, url: &str) -> Result<()> {
    lib.conn().execute(
        "UPDATE discord_refs SET cdn_url = ?2, url_expires_at = ?3 WHERE id = ?1",
        params![ref_id, url, url_expiry_ms(url)],
    )?;
    Ok(())
}

fn retry(e: impl std::fmt::Display) -> Failure {
    Failure::Retry { error: e.to_string(), after_ms: None }
}

fn api_failure(e: ApiError) -> Failure {
    match e {
        ApiError::RateLimited(ms) => Failure::Retry { error: e.to_string(), after_ms: Some(ms) },
        e if e.is_transient() => retry(e),
        // Token/permission problems: retry slowly so things resume once the user fixes them.
        ApiError::Unauthorized | ApiError::Forbidden(_) => Failure::Retry { error: e.to_string(), after_ms: Some(10 * 60 * 1000) },
        e => Failure::Permanent { error: e.to_string() },
    }
}

/// Library folder for a channel, e.g. `Discord › #memes`. A thread's or forum post's memes
/// go into the folder of the channel it belongs to (one folder per thread would be hundreds).
fn channel_folder(lib: &Library, channel_id: &str) -> Result<Option<i64>> {
    let name: Option<String> = lib
        .conn()
        .query_row(
            "SELECT COALESCE((SELECT p.name FROM import_cursors p WHERE p.channel_id = c.parent_id), c.name)
             FROM import_cursors c WHERE c.channel_id = ?1",
            [channel_id],
            |r| r.get(0),
        )
        .optional()?;
    let root = lib.get_setting(KEY_FOLDER_ROOT)?.unwrap_or_else(|| "Discord".into());
    let channel = format!("#{}", name.filter(|n| !n.is_empty()).unwrap_or_else(|| channel_id.to_string()));
    lib.ensure_folder_path(&[root.as_str(), channel.as_str()])
}

/// Download one Discord attachment into the library, into its channel's folder.
/// `force` ignores the "skip files over N MB" setting.
pub async fn download_ref(lib: &Library, client: Option<&Client>, ref_id: i64, force: bool) -> Result<Downloaded, Failure> {
    download_ref_to(lib, client, ref_id, force, false).await
}

/// [`download_ref`]; with `unfiled` the meme goes into no folder (memes the bot was handed:
/// the inbox channel and "Save to Meme Store").
pub async fn download_ref_to(lib: &Library, client: Option<&Client>, ref_id: i64, force: bool, unfiled: bool) -> Result<Downloaded, Failure> {
    let r = load_ref(lib, ref_id).map_err(retry)?.ok_or(Failure::Permanent { error: "reference was removed".into() })?;
    if let Some(item) = r.item_id {
        return Ok(Downloaded::Item(item));
    }
    let limit = max_download_bytes(lib);
    if !force && limit > 0 && r.size > limit {
        return Ok(Downloaded::Skipped);
    }
    let is_embed = r.attachment_id.starts_with("embed:");
    let http = client.map(|c| c.http().clone()).unwrap_or_default();
    let resp = http.get(&r.url).send().await.map_err(retry)?;
    let status = resp.status();

    if matches!(status.as_u16(), 403 | 404 | 410) && !is_embed {
        let client = client.ok_or_else(|| retry("Discord link expired; connect the bot to refresh it"))?;
        let expired = r.expires.map(|e| e <= now_ms() + 60_000).unwrap_or(true);
        if expired {
            // Signed link ran out: ask Discord for a fresh one and try again right away.
            let fresh = client.refresh_urls(std::slice::from_ref(&r.url)).await.map_err(api_failure)?;
            if let Some(f) = fresh.into_iter().find(|f| f.refreshed != r.url) {
                set_ref_url(lib, ref_id, &f.refreshed).map_err(retry)?;
                return Err(Failure::RetryFree { error: "link expired, refreshed".into() });
            }
        }
        // Still failing with a valid link: re-read the message to see if the file still exists.
        return match client.message(&r.channel_id, &r.message_id).await {
            Ok(msg) => match msg.attachments.iter().find(|a| a.id == r.attachment_id) {
                Some(a) if a.url != r.url => {
                    set_ref_url(lib, ref_id, &a.url).map_err(retry)?;
                    Err(Failure::RetryFree { error: "link replaced from message".into() })
                }
                Some(_) => Err(retry(format!("CDN returned {status}"))),
                None => Err(Failure::Permanent { error: "file was removed from the Discord message".into() }),
            },
            Err(ApiError::NotFound) => Err(Failure::Permanent { error: "message was deleted on Discord".into() }),
            Err(e) => Err(api_failure(e)),
        };
    }
    if status.as_u16() == 429 {
        let after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<f64>().ok())
            .map(|s| (s * 1000.0) as i64);
        return Err(Failure::Retry { error: "CDN rate limit".into(), after_ms: after });
    }
    if status.is_server_error() {
        return Err(retry(format!("server error {status}")));
    }
    if !status.is_success() {
        return Err(Failure::Permanent { error: format!("download failed: HTTP {status}") });
    }

    // Discord's CDN re-encodes many images on the fly, so the file served can be bigger or
    // smaller than the size Discord reports. Check against what the server says it's sending.
    let expected = resp.content_length().map(|n| n as i64);
    let tmp = lib.storage.tmp_path(&format!("dl-{ref_id}-{}", now_ms()));
    let written = async {
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut stream = resp.bytes_stream();
        let mut n: i64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(std::io::Error::other)?;
            n += chunk.len() as i64;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        Ok::<i64, std::io::Error>(n)
    }
    .await;
    let n = match written {
        Ok(n) => n,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(retry(format!("download interrupted: {e}")));
        }
    };
    if expected.is_some_and(|e| n < e) || n == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(retry(format!("incomplete download ({n} of {} bytes)", expected.unwrap_or(r.size))));
    }

    let stored = match lib.storage.ingest_tmp(&tmp) {
        Ok(s) => s,
        Err(e) => return Err(Failure::Permanent { error: format!("{e:#}") }),
    };
    let folder = if unfiled { None } else { channel_folder(lib, &r.channel_id).map_err(retry)? };
    let out = lib
        .register_stored(
            &stored,
            &AddOptions { folder_id: folder, created_at: Some(r.posted_at), source_name: Some(r.filename.clone()), ..Default::default() },
        )
        .map_err(retry)?;
    lib.conn()
        .execute("UPDATE discord_refs SET item_id = ?2 WHERE id = ?1", params![ref_id, out.item_id])
        .map_err(retry)?;
    let _ = r.guild_id;
    Ok(Downloaded::Item(out.item_id))
}

// ------------------------------------------------------------------ uploads

/// Queue uploads for files that aren't on Discord yet (and haven't been tried).
pub fn queue_uploads(lib: &Library) -> Result<usize> {
    let conn = lib.conn();
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare(
            "SELECT i.id FROM items i
             WHERE i.kind != 'text' AND i.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM discord_refs d WHERE d.item_id = i.id)
               AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.kind = 'upload' AND j.item_id = i.id)
             ORDER BY i.added_at",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for id in &ids {
        jobs::enqueue(&conn, jobs::UPLOAD, Some(*id), serde_json::Value::Null)?;
    }
    Ok(ids.len())
}

/// Upload one item to the vault channel and remember where it went.
pub async fn upload_item(lib: &Library, client: &Client, item_id: i64, limit_bytes: i64) -> Result<(), Failure> {
    upload_item_with(lib, client, item_id, limit_bytes, None).await
}

/// [`upload_item`]; `copy` is a smaller version of the file to send in its place, for a meme
/// over the upload limit. The library keeps the full file; the Discord copy is marked `shrunk`.
pub async fn upload_item_with(lib: &Library, client: &Client, item_id: i64, limit_bytes: i64, copy: Option<&std::path::Path>) -> Result<(), Failure> {
    let settings = load_settings(lib).map_err(retry)?;
    let (Some(guild), Some(vault)) = (settings.guild_id, settings.vault_channel_id) else {
        return Err(Failure::Retry { error: "no vault channel chosen in Discord settings".into(), after_ms: Some(10 * 60 * 1000) });
    };
    let already: i64 = lib
        .conn()
        .query_row("SELECT COUNT(*) FROM discord_refs WHERE item_id = ?1", [item_id], |r| r.get(0))
        .map_err(retry)?;
    if already > 0 {
        return Ok(());
    }
    let item = match lib.get_item(item_id) {
        Ok(i) => i,
        Err(_) => return Ok(()),
    };
    let Some(original) = item.summary.media_path.clone() else { return Ok(()) };
    let mut name = if item.summary.source_name.is_empty() {
        format!("meme-{item_id}.{}", item.summary.ext)
    } else {
        item.summary.source_name.clone()
    };
    let (path, size) = match copy {
        Some(c) => {
            // Named like the original, with the copy's own ending (a shrunk .mov is an .mp4).
            if let Some(ext) = c.extension().and_then(|e| e.to_str()) {
                name = std::path::Path::new(&name).with_extension(ext).to_string_lossy().into_owned();
            }
            let size = std::fs::metadata(c).map(|m| m.len() as i64).map_err(|e| retry(format!("the smaller copy is gone: {e}")))?;
            (c.to_path_buf(), size)
        }
        None => (std::path::PathBuf::from(&original), item.size),
    };
    if size > limit_bytes {
        return Err(Failure::Permanent { error: too_big(size, limit_bytes) });
    }
    let tag = upload_tag(item_id, item.hash.as_deref());

    // A flaky connection can lose Discord's answer after the file already landed. Look for
    // that copy first so a retry never posts the meme twice.
    if let Some(msg) = find_uploaded(client, &vault, &tag, &name, size).await? {
        let a = matching_attachment(&msg, &tag, &name, size).ok_or_else(|| retry("Discord returned no attachment"))?;
        return record_upload(lib, item_id, &guild, &msg, a, a.size < item.size);
    }

    let content = format!("-# {tag}");
    let msg = client.upload(&vault, &path, &name, &content, &nonce_for(&tag)).await.map_err(api_failure)?;
    let a = msg.attachments.first().ok_or_else(|| retry("Discord returned no attachment"))?;
    record_upload(lib, item_id, &guild, &msg, a, copy.is_some())
}

/// The message for a file over the upload limit.
pub fn too_big(size: i64, limit_bytes: i64) -> String {
    format!("too big for Discord ({:.1} MB, the limit is {} MB)", size as f64 / 1048576.0, limit_bytes / 1048576)
}

/// Marker put in the vault message (as small grey text) so the app can recognise its own
/// upload of this meme later, e.g. `ms:1f3a…`.
fn upload_tag(item_id: i64, hash: Option<&str>) -> String {
    match hash {
        Some(h) if h.len() >= 16 => format!("ms:{}", &h[..16]),
        _ => format!("ms:item{item_id}"),
    }
}

/// Discord nonces are at most 25 characters.
fn nonce_for(tag: &str) -> String {
    tag.replace(':', "").chars().take(25).collect()
}

/// Discord tidies file names (spaces and odd characters become `_`); compare them that way.
fn same_file_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> String {
        s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect()
    };
    norm(a) == norm(b)
}

fn matching_attachment<'m>(msg: &'m Message, tag: &str, name: &str, size: i64) -> Option<&'m crate::client::Attachment> {
    if msg.content.contains(tag) {
        return msg.attachments.first();
    }
    msg.attachments.iter().find(|a| a.size == size && same_file_name(&a.filename, name))
}

/// An earlier upload of this meme among the vault's latest messages: tagged with `tag`, or
/// (for uploads from before tags) the same file name and size. If a lost answer led to
/// several copies, the oldest is kept and the bot's extra copies are deleted.
async fn find_uploaded(client: &Client, vault: &str, tag: &str, name: &str, size: i64) -> Result<Option<Message>, Failure> {
    let recent = match client.messages(vault, Page::Latest).await {
        Ok(m) => m,
        Err(e) if e.is_transient() => return Err(api_failure(e)),
        // Can't read the vault (permissions): fall back to just uploading.
        Err(e) => {
            tracing::warn!("can't check the vault for earlier uploads: {e}");
            return Ok(None);
        }
    };
    // Newest first; the last match is the oldest copy.
    let mut found: Vec<Message> = recent.into_iter().filter(|m| matching_attachment(m, tag, name, size).is_some()).collect();
    let Some(keep) = found.pop() else { return Ok(None) };
    if !found.is_empty() {
        if let Ok(me) = client.me().await {
            for dup in found.iter().filter(|m| m.author.as_ref().is_some_and(|a| a.id == me.id)) {
                match client.delete_message(vault, &dup.id).await {
                    Ok(()) => tracing::info!("deleted duplicate upload {} of {name}", dup.id),
                    Err(e) => tracing::warn!("couldn't delete duplicate upload {}: {e}", dup.id),
                }
            }
        }
    }
    Ok(Some(keep))
}

fn record_upload(lib: &Library, item_id: i64, guild: &str, msg: &Message, a: &crate::client::Attachment, shrunk: bool) -> Result<(), Failure> {
    lib.conn()
        .execute(
            "INSERT OR IGNORE INTO discord_refs(item_id, guild_id, channel_id, message_id, attachment_id, filename, size, cdn_url, url_expires_at, origin, posted_at, shrunk)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'uploaded', ?10, ?11)",
            params![item_id, guild, msg.channel_id, msg.id, a.id, a.filename, a.size, a.url, url_expiry_ms(&a.url), now_ms(), shrunk],
        )
        .map_err(retry)?;
    Ok(())
}

pub async fn guild_upload_limit(client: &Client, guild_id: &str) -> i64 {
    match client.guild(guild_id).await {
        Ok(g) => upload_limit(g.premium_tier),
        Err(_) => upload_limit(None),
    }
}

// ------------------------------------------------------------------ links

/// Outcome of asking for a Discord link to an item.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LinkResult {
    Ready { url: String },
    /// Not on Discord yet; an upload was queued.
    Uploading,
    NotOnDiscord,
}

/// A working (non-expired) Discord link for an item, refreshing it if needed.
pub async fn fresh_link(lib: &Library, client: Option<&Client>, item_id: i64) -> Result<LinkResult> {
    let refs = {
        let conn = lib.conn();
        meme_core::library::discord_refs_for(&conn, item_id)?
    };
    let Some(r) = refs.into_iter().next() else {
        let s = load_settings(lib)?;
        if s.vault_channel_id.is_some() {
            jobs::enqueue(&lib.conn(), jobs::UPLOAD, Some(item_id), serde_json::Value::Null)?;
            return Ok(LinkResult::Uploading);
        }
        return Ok(LinkResult::NotOnDiscord);
    };
    // Links are kept fresh by the daily refresh (`refresh_links_pass`), so a saved link that
    // still works for a few minutes is copied at once, without asking Discord.
    let expired = is_discord_cdn(&r.cdn_url) && r.url_expires_at.map(|e| e < now_ms() + 5 * 60 * 1000).unwrap_or(false);
    if !expired {
        return Ok(LinkResult::Ready { url: r.cdn_url });
    }
    let still_valid = r.url_expires_at.map(|e| e > now_ms() + 60 * 1000).unwrap_or(false);
    let Some(client) = client else {
        if still_valid {
            return Ok(LinkResult::Ready { url: r.cdn_url });
        }
        anyhow::bail!("connect the Discord bot in Settings to refresh links");
    };
    let refresh = async {
        let fresh = client.refresh_urls(std::slice::from_ref(&r.cdn_url)).await?;
        anyhow::Ok(match fresh.into_iter().next() {
            Some(f) => f.refreshed,
            None => {
                // Fall back to re-reading the message.
                let msg = client.message(&r.channel_id, &r.message_id).await?;
                msg.attachments
                    .into_iter()
                    .find(|a| a.id == r.attachment_id)
                    .map(|a| a.url)
                    .ok_or_else(|| anyhow::anyhow!("the file is no longer on Discord"))?
            }
        })
    };
    let wait = if still_valid { std::time::Duration::from_secs(4) } else { std::time::Duration::from_secs(20) };
    match tokio::time::timeout(wait, refresh).await {
        Ok(Ok(url)) => {
            set_ref_url(lib, r.id, &url)?;
            Ok(LinkResult::Ready { url })
        }
        Ok(Err(_)) | Err(_) if still_valid => Ok(LinkResult::Ready { url: r.cdn_url }),
        Ok(Err(e)) => Err(e),
        Err(_) => anyhow::bail!("Discord didn't answer in time, check your connection and try again"),
    }
}

pub const KEY_LINKS_REFRESHED_AT: &str = "discord_links_refreshed_at";
/// How often all saved links are renewed. Discord links last about 24 h, so a little less
/// than a day keeps every one of them working.
pub const LINK_REFRESH_EVERY_MS: i64 = 22 * 60 * 60 * 1000;
/// Discord renews at most 50 links per request.
pub const LINK_REFRESH_BATCH: usize = 50;

/// True when the daily link refresh should run.
pub fn link_refresh_due(lib: &Library) -> bool {
    let last = lib.get_setting(KEY_LINKS_REFRESHED_AT).ok().flatten().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    now_ms() - last >= LINK_REFRESH_EVERY_MS
}

/// Saved links of memes that won't last until the next daily pass, soonest first.
pub fn links_needing_refresh(lib: &Library) -> Result<Vec<(i64, String)>> {
    let until = now_ms() + LINK_REFRESH_EVERY_MS + 60 * 60 * 1000;
    let conn = lib.conn();
    let mut st = conn.prepare(
        "SELECT id, cdn_url FROM discord_refs
         WHERE item_id IS NOT NULL AND (url_expires_at IS NULL OR url_expires_at < ?1)
         ORDER BY url_expires_at",
    )?;
    let rows = st.query_map([until], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (id, url) = r?;
        if is_discord_cdn(&url) {
            out.push((id, url));
        }
    }
    Ok(out)
}

/// Renew one batch of saved links with a single request. Returns how many were renewed.
pub async fn refresh_link_batch(lib: &Library, client: &Client, batch: &[(i64, String)]) -> Result<usize> {
    let urls: Vec<String> = batch.iter().map(|(_, u)| u.clone()).collect();
    let fresh = client.refresh_urls(&urls).await?;
    let mut done = 0;
    for f in fresh {
        // Match on the path: Discord may hand back the original with its query reordered.
        let key = |u: &str| u.split('?').next().unwrap_or(u).to_string();
        if let Some((id, _)) = batch.iter().find(|(_, u)| *u == f.original || key(u) == key(&f.original)) {
            set_ref_url(lib, *id, &f.refreshed)?;
            done += 1;
        }
    }
    Ok(done)
}

/// The daily pass: renew every link that would expire before the next one, in batches of 50
/// spaced `gap` apart so the connection is never busy for long. Stops at the first error
/// (the next try picks up where it left off, as renewed links no longer need it).
pub async fn refresh_links_pass(lib: &Library, client: &Client, gap: std::time::Duration) -> Result<usize> {
    let todo = links_needing_refresh(lib)?;
    let mut done = 0;
    for (i, batch) in todo.chunks(LINK_REFRESH_BATCH).enumerate() {
        if i > 0 {
            tokio::time::sleep(gap).await;
        }
        done += refresh_link_batch(lib, client, batch).await?;
    }
    lib.set_setting(KEY_LINKS_REFRESHED_AT, &now_ms().to_string())?;
    Ok(done)
}

/// [`fresh_link`] for many items at once, in parallel, in the same order.
pub async fn fresh_links(lib: &Library, client: Option<&Client>, ids: &[i64]) -> Result<Vec<LinkResult>> {
    let all = futures_util::future::join_all(ids.iter().map(|id| fresh_link(lib, client, *id))).await;
    all.into_iter().collect()
}

#[cfg(test)]
mod sound_tests {
    use super::*;

    /// Sound files in a message are memes; a voice message is only taken when saved on purpose.
    #[test]
    fn sounds_are_found_and_voice_messages_marked() {
        let msg: Message = serde_json::from_value(serde_json::json!({
            "id": "10", "channel_id": "c1",
            "attachments": [
                { "id": "a1", "filename": "vine-boom.mp3", "size": 40000, "url": "https://cdn.discordapp.com/attachments/1/2/vine-boom.mp3", "content_type": "audio/mpeg" },
                { "id": "a2", "filename": "bruh.OGG", "size": 9000, "url": "https://cdn.discordapp.com/attachments/1/2/bruh.OGG" },
                { "id": "a3", "filename": "voice-message.ogg", "size": 12000, "url": "https://cdn.discordapp.com/attachments/1/2/voice-message.ogg", "content_type": "audio/ogg", "waveform": "AAAA", "duration_secs": 3.2 },
                { "id": "a4", "filename": "notes.pdf", "size": 100, "url": "https://cdn.discordapp.com/attachments/1/2/notes.pdf", "content_type": "application/pdf" },
                { "id": "a5", "filename": "cat.png", "size": 100, "url": "https://cdn.discordapp.com/attachments/1/2/cat.png", "content_type": "image/png" }
            ]
        }))
        .unwrap();
        let found = media_in(&msg);
        let names: Vec<(&str, bool)> = found.iter().map(|f| (f.filename.as_str(), f.voice)).collect();
        assert_eq!(names, vec![("vine-boom.mp3", false), ("bruh.OGG", false), ("voice-message.ogg", true), ("cat.png", false)]);

        // The import of a channel's history leaves the voice message out.
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open(dir.path().join("lib")).unwrap();
        assert_eq!(record(&lib, "g", &[msg]).unwrap(), 3);
        let conn = lib.conn();
        let mut st = conn.prepare("SELECT filename FROM discord_refs ORDER BY id").unwrap();
        let kept: Vec<String> = st.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(kept, vec!["vine-boom.mp3", "bruh.OGG", "cat.png"]);
    }
}
