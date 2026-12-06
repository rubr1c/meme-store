//! Backups of the library database (tags, folders, text, Discord links) to the vault channel,
//! and restoring from them. Meme files themselves are already on Discord; after a restore on a
//! new computer they are downloaded again from their Discord copies.

use crate::client::{snowflake_ms, ApiError, Client, Page};
use crate::sync::{fresh_link, load_settings, LinkResult};
use anyhow::{anyhow, bail, Context, Result};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use futures_util::StreamExt;
use meme_core::jobs::{self, Failure};
use meme_core::{now_ms, Library};
use serde::Serialize;
use std::io::Write;
use tokio::io::AsyncWriteExt;

pub const KEY_BACKUP_ENABLED: &str = "backup_enabled";
const KEY_BACKUP_INTERVAL: &str = "backup_interval_days";
const KEY_BACKUP_AT: &str = "backup_last_at";
const KEY_BACKUP_COUNTER: &str = "backup_last_counter";
const KEY_BACKUP_SIZE: &str = "backup_last_size";
const KEY_BACKUP_ERROR: &str = "backup_last_error";
const KEY_BACKUP_MESSAGES: &str = "backup_messages";

const PREFIX: &str = "meme-store-backup-";
/// Backups kept in the vault channel; older ones are deleted.
const KEEP: usize = 5;
const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;
/// Days between automatic backups unless the user picks another interval.
pub const DEFAULT_INTERVAL_DAYS: i64 = 7;

#[derive(Debug, Clone, Serialize, Default)]
pub struct BackupStatus {
    pub enabled: bool,
    /// Days between automatic backups.
    pub interval_days: i64,
    pub last_at: Option<i64>,
    pub last_size: i64,
    pub last_error: Option<String>,
    /// Changes since the last backup.
    pub pending_changes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupEntry {
    pub message_id: String,
    pub filename: String,
    pub size: i64,
    pub created_at: i64,
}

fn setting_i64(lib: &Library, key: &str) -> Option<i64> {
    lib.get_setting(key).ok().flatten().and_then(|s| s.parse().ok())
}

pub fn status(lib: &Library) -> Result<BackupStatus> {
    let counter = lib.change_counter()?;
    Ok(BackupStatus {
        enabled: lib.get_setting(KEY_BACKUP_ENABLED)?.as_deref() != Some("0"),
        interval_days: setting_i64(lib, KEY_BACKUP_INTERVAL).filter(|d| (1..=365).contains(d)).unwrap_or(DEFAULT_INTERVAL_DAYS),
        last_at: setting_i64(lib, KEY_BACKUP_AT),
        last_size: setting_i64(lib, KEY_BACKUP_SIZE).unwrap_or(0),
        last_error: lib.get_setting(KEY_BACKUP_ERROR)?.filter(|s| !s.is_empty()),
        pending_changes: counter - setting_i64(lib, KEY_BACKUP_COUNTER).unwrap_or(-1).max(-1),
    })
}

pub fn set_enabled(lib: &Library, on: bool) -> Result<()> {
    lib.set_setting(KEY_BACKUP_ENABLED, if on { "1" } else { "0" })
}

/// Set the days between automatic backups (1 to 365).
pub fn set_interval_days(lib: &Library, days: i64) -> Result<()> {
    if !(1..=365).contains(&days) {
        return Err(anyhow!("the backup interval must be between 1 and 365 days"));
    }
    lib.set_setting(KEY_BACKUP_INTERVAL, &days.to_string())
}

/// Is an automatic backup due now?
pub fn due(lib: &Library) -> Result<bool> {
    let s = status(lib)?;
    Ok(load_settings(lib)?.vault_channel_id.is_some() && is_due(&s, now_ms()))
}

/// One backup per interval, only if something changed since the last one.
fn is_due(s: &BackupStatus, now: i64) -> bool {
    if !s.enabled || s.pending_changes <= 0 {
        return false;
    }
    let age = s.last_at.map(|t| now - t).unwrap_or(i64::MAX);
    // After a failure, wait an hour before trying again.
    if s.last_error.is_some() {
        return age >= HOUR;
    }
    age >= s.interval_days * DAY
}

/// UTC timestamp like `2026-12-06_0415` for file names.
fn stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 → civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}_{:02}{:02}", rem / 3600, rem % 3600 / 60)
}

/// Make a backup now and upload it to the vault channel.
pub async fn backup_now(lib: &Library, client: &Client, limit_bytes: i64) -> Result<BackupStatus> {
    let res = backup_inner(lib, client, limit_bytes).await;
    if let Err(e) = &res {
        let _ = lib.set_setting(KEY_BACKUP_ERROR, &format!("{e:#}"));
        // Count the attempt so a broken setup isn't retried every two minutes.
        let _ = lib.set_setting(KEY_BACKUP_AT, &now_ms().to_string());
    }
    res?;
    status(lib)
}

async fn backup_inner(lib: &Library, client: &Client, limit_bytes: i64) -> Result<()> {
    let vault = load_settings(lib)?.vault_channel_id.ok_or_else(|| anyhow!("choose a vault channel first"))?;
    let counter = lib.change_counter()?;
    let now = now_ms();
    let db = lib.storage.tmp_path(&format!("backup-{now}.db"));
    let gz = lib.storage.tmp_path(&format!("backup-{now}.db.gz"));
    let result = async {
        lib.snapshot_db(&db).context("copying the database")?;
        {
            let mut enc = GzEncoder::new(std::fs::File::create(&gz)?, Compression::best());
            std::io::copy(&mut std::fs::File::open(&db)?, &mut enc)?;
            enc.finish()?.flush()?;
        }
        let size = std::fs::metadata(&gz)?.len() as i64;
        if size > limit_bytes {
            bail!("backup is {:.1} MB, over this server's {} MB upload limit", size as f64 / 1048576.0, limit_bytes / 1048576);
        }
        let name = format!("{PREFIX}{}.db.gz", stamp(now));
        let msg = client.upload(&vault, &gz, &name, "", &format!("bk{now}")).await?;
        Ok((msg.id, size))
    }
    .await;
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_file(&gz);
    let (message_id, size) = result?;

    lib.set_setting(KEY_BACKUP_AT, &now.to_string())?;
    lib.set_setting(KEY_BACKUP_COUNTER, &counter.to_string())?;
    lib.set_setting(KEY_BACKUP_SIZE, &size.to_string())?;
    lib.set_setting(KEY_BACKUP_ERROR, "")?;

    // Keep the newest few; delete older backup messages (best effort).
    let mut ids: Vec<String> = lib
        .get_setting(KEY_BACKUP_MESSAGES)?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    ids.push(message_id);
    while ids.len() > KEEP {
        let old = ids.remove(0);
        if let Err(e) = client.delete_message(&vault, &old).await {
            if !matches!(e, ApiError::NotFound) {
                tracing::warn!("deleting old backup {old}: {e}");
            }
        }
    }
    lib.set_setting(KEY_BACKUP_MESSAGES, &serde_json::to_string(&ids)?)?;
    Ok(())
}

/// Backups found in the vault channel, newest first.
pub async fn list(lib: &Library, client: &Client) -> Result<Vec<BackupEntry>> {
    let vault = load_settings(lib)?.vault_channel_id.ok_or_else(|| anyhow!("choose the vault channel first"))?;
    let mut found = Vec::new();
    let mut before: Option<String> = None;
    // The vault also holds every uploaded meme, so page back through it (up to 20k messages).
    for _ in 0..200 {
        let page = match &before {
            Some(id) => Page::Before(id),
            None => Page::Latest,
        };
        let msgs = client.messages(&vault, page).await?;
        for m in &msgs {
            for a in &m.attachments {
                if a.filename.starts_with(PREFIX) {
                    found.push(BackupEntry {
                        message_id: m.id.clone(),
                        filename: a.filename.clone(),
                        size: a.size,
                        created_at: snowflake_ms(&m.id).unwrap_or(0),
                    });
                }
            }
        }
        if msgs.len() < 100 || found.len() >= KEEP {
            break;
        }
        before = msgs.last().map(|m| m.id.clone());
    }
    Ok(found)
}

/// Replace the library with a backup from the vault channel, then queue downloads for every
/// meme whose file isn't on this computer. Returns how many files will be downloaded.
pub async fn restore(lib: &Library, client: &Client, message_id: &str) -> Result<usize> {
    let vault = load_settings(lib)?.vault_channel_id.ok_or_else(|| anyhow!("choose the vault channel first"))?;
    let msg = client.message(&vault, message_id).await?;
    let a = msg
        .attachments
        .iter()
        .find(|a| a.filename.starts_with(PREFIX))
        .ok_or_else(|| anyhow!("that message has no backup file"))?;
    let now = now_ms();
    let gz = lib.storage.tmp_path(&format!("restore-{now}.db.gz"));
    let db = lib.storage.tmp_path(&format!("restore-{now}.db"));
    let result = async {
        download_to(client, &a.url, &gz).await?;
        {
            let mut dec = GzDecoder::new(std::fs::File::open(&gz)?);
            let mut out = std::fs::File::create(&db)?;
            std::io::copy(&mut dec, &mut out).context("unpacking the backup")?;
        }
        // Keep this computer's Discord vault choice: the backup carries the same one anyway.
        lib.restore_db(&db).context("restoring the database")?;
        queue_missing_files(lib)
    }
    .await;
    for p in [&gz, &db] {
        let _ = std::fs::remove_file(p);
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
        }
    }
    result
}

async fn download_to(client: &Client, url: &str, dest: &std::path::Path) -> Result<()> {
    if let Some(p) = dest.parent() {
        tokio::fs::create_dir_all(p).await?;
    }
    let resp = client.http().get(url).send().await?.error_for_status()?;
    let expected = resp.content_length();
    let mut file = tokio::fs::File::create(dest).await?;
    let mut stream = resp.bytes_stream();
    let mut n = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        n += chunk.len() as u64;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    if expected.is_some_and(|e| n < e) || n == 0 {
        bail!("download incomplete ({n} bytes)");
    }
    Ok(())
}

/// Queue a download for every meme whose file is missing locally but has a Discord copy.
pub fn queue_missing_files(lib: &Library) -> Result<usize> {
    let missing = lib.items_missing_files()?;
    let conn = lib.conn();
    let mut n = 0;
    for id in missing {
        let on_discord: i64 = conn.query_row("SELECT COUNT(*) FROM discord_refs WHERE item_id = ?1", [id], |r| r.get(0))?;
        if on_discord > 0 {
            jobs::enqueue(&conn, jobs::REFETCH, Some(id), serde_json::Value::Null)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Download a meme's file again from its Discord copy (job handler for [`jobs::REFETCH`]).
pub async fn refetch_item(lib: &Library, client: &Client, item_id: i64) -> Result<(), Failure> {
    let retry = |e: anyhow::Error| Failure::Retry { error: format!("{e:#}"), after_ms: None };
    let Ok(item) = lib.get_item(item_id) else { return Ok(()) };
    let Some(path) = item.summary.media_path.clone().map(std::path::PathBuf::from) else { return Ok(()) };
    if path.exists() {
        return Ok(());
    }
    let url = match fresh_link(lib, Some(client), item_id).await.map_err(retry)? {
        LinkResult::Ready { url } => url,
        _ => return Err(Failure::Permanent { error: "this meme has no copy on Discord".into() }),
    };
    let tmp = lib.storage.tmp_path(&format!("refetch-{item_id}-{}", now_ms()));
    if let Err(e) = download_to(client, &url, &tmp).await {
        let _ = std::fs::remove_file(&tmp);
        return Err(retry(e));
    }
    // Stored under the library's original hash so the rest of the database still matches,
    // even if Discord's CDN served a re-encoded copy.
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| retry(e.into()))?;
    }
    std::fs::rename(&tmp, &path).map_err(|e| retry(e.into()))?;
    jobs::enqueue(&lib.conn(), jobs::THUMB, Some(item_id), serde_json::Value::Null).map_err(retry)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn waits_for_the_interval() {
        let now = 1_000 * super::DAY;
        let s = |last_days_ago: Option<i64>, interval: i64, pending: i64| super::BackupStatus {
            enabled: true,
            interval_days: interval,
            last_at: last_days_ago.map(|d| now - d * super::DAY),
            pending_changes: pending,
            ..Default::default()
        };
        assert!(super::is_due(&s(None, 7, 1), now), "never backed up");
        assert!(!super::is_due(&s(Some(3), 7, 5000), now), "many changes don't force an early backup");
        assert!(super::is_due(&s(Some(7), 7, 1), now));
        assert!(!super::is_due(&s(Some(30), 7, 0), now), "nothing changed");
        assert!(super::is_due(&s(Some(1), 1, 1), now));
        let mut failed = s(Some(3), 7, 1);
        failed.last_error = Some("offline".into());
        failed.last_at = Some(now - 2 * super::HOUR);
        assert!(super::is_due(&failed, now), "retry an hour after a failure");
    }

    #[test]
    fn stamps() {
        assert_eq!(super::stamp(0), "1970-01-01_0000");
        assert_eq!(super::stamp(1_796_529_508_943), "2026-12-06_0358");
        assert_eq!(super::stamp(951_782_400_000), "2000-02-29_0000");
    }
}
