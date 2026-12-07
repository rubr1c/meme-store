//! Persistent job queue with exponential backoff. Every background task (thumbnails, OCR,
//! Discord downloads/uploads) goes through here, so work survives crashes and restarts.

use crate::now_ms;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

pub const THUMB: &str = "thumb";
pub const OCR: &str = "ocr";
pub const DOWNLOAD: &str = "download";
/// Downloads of big files: their own single lane so they never hold up the small ones.
pub const DOWNLOAD_BIG: &str = "download_big";
/// Download a meme's file again from its Discord copy (e.g. after restoring a backup).
pub const REFETCH: &str = "refetch";
pub const UPLOAD: &str = "upload";
/// Download a meme from a link (X post, picture/video link, video site). Payload: `{url, folder_id, tags}`.
pub const FETCH: &str = "fetch";

const BASE_DELAY_MS: i64 = 2_000;
const MAX_DELAY_MS: i64 = 30 * 60 * 1000;
pub const DEFAULT_MAX_ATTEMPTS: i64 = 8;

#[derive(Debug, Clone)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    pub item_id: Option<i64>,
    pub payload: serde_json::Value,
    pub attempts: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct KindStats {
    pub kind: String,
    pub queued: i64,
    pub running: i64,
    pub failed: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FailedJob {
    pub id: i64,
    pub kind: String,
    pub item_id: Option<i64>,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub payload: serde_json::Value,
}

/// Queue a job. Jobs tied to an item are de-duplicated per (kind, item) while pending.
pub fn enqueue(conn: &Connection, kind: &str, item_id: Option<i64>, payload: serde_json::Value) -> Result<i64> {
    if let Some(item) = item_id {
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM jobs WHERE kind = ?1 AND item_id = ?2 AND status IN ('queued','running')",
                params![kind, item],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            return Ok(id);
        }
    }
    let now = now_ms();
    conn.execute(
        "INSERT INTO jobs(kind, item_id, payload, status, next_run_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'queued', ?4, ?4, ?4)",
        params![kind, item_id, payload.to_string(), now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Atomically take the next due job of the given kind.
/// True when a queued or running job of `kind` already has this `url` in its payload.
pub fn has_pending_url(conn: &Connection, kind: &str, url: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs WHERE kind = ?1 AND status IN ('queued', 'running')
                       AND json_extract(payload, '$.url') = ?2)",
        params![kind, url],
        |r| r.get(0),
    )?)
}

pub fn claim(conn: &Connection, kind: &str) -> Result<Option<Job>> {
    let now = now_ms();
    let job = conn
        .query_row(
            "UPDATE jobs SET status = 'running', attempts = attempts + 1, updated_at = ?2
             WHERE id = (SELECT id FROM jobs WHERE status = 'queued' AND kind = ?1 AND next_run_at <= ?2
                         ORDER BY attempts, next_run_at, id LIMIT 1)
             RETURNING id, kind, item_id, payload, attempts",
            params![kind, now],
            |r| {
                let payload: String = r.get(3)?;
                Ok(Job {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    item_id: r.get(2)?,
                    payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
                    attempts: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(job)
}

/// Milliseconds until the next queued job of this kind is due (None = nothing queued).
pub fn next_due_in(conn: &Connection, kind: &str) -> Result<Option<i64>> {
    let next: Option<i64> = conn.query_row(
        "SELECT MIN(next_run_at) FROM jobs WHERE status = 'queued' AND kind = ?1",
        [kind],
        |r| r.get(0),
    )?;
    Ok(next.map(|t| (t - now_ms()).max(0)))
}

pub fn complete(conn: &Connection, job_id: i64) -> Result<()> {
    conn.execute("DELETE FROM jobs WHERE id = ?1", [job_id])?;
    Ok(())
}

/// What to do with a job that did not succeed.
#[derive(Debug, Clone)]
pub enum Failure {
    /// Retry with exponential backoff (or after the given delay, e.g. a 429 `retry_after`).
    Retry { error: String, after_ms: Option<i64> },
    /// Retry soon without counting the attempt (e.g. an expired Discord URL was refreshed).
    RetryFree { error: String },
    /// Try again after `after_ms` without counting the attempt: the job never ran (e.g. the
    /// app is offline), so waiting must not use up its retries.
    Wait { error: String, after_ms: i64 },
    /// Give up now.
    Permanent { error: String },
}

pub fn fail(conn: &Connection, job: &Job, failure: Failure, max_attempts: i64) -> Result<()> {
    let now = now_ms();
    match failure {
        Failure::Permanent { error } => {
            conn.execute(
                "UPDATE jobs SET status = 'failed', last_error = ?2, updated_at = ?3 WHERE id = ?1",
                params![job.id, error, now],
            )?;
        }
        Failure::RetryFree { error } => {
            conn.execute(
                "UPDATE jobs SET status = 'queued', attempts = MAX(attempts - 1, 0), last_error = ?2,
                 next_run_at = ?3, updated_at = ?3 WHERE id = ?1",
                params![job.id, error, now],
            )?;
        }
        Failure::Wait { error, after_ms } => {
            conn.execute(
                "UPDATE jobs SET status = 'queued', attempts = MAX(attempts - 1, 0), last_error = ?2,
                 next_run_at = ?3, updated_at = ?4 WHERE id = ?1",
                params![job.id, error, now + after_ms, now],
            )?;
        }
        Failure::Retry { error, after_ms } => {
            if job.attempts >= max_attempts {
                conn.execute(
                    "UPDATE jobs SET status = 'failed', last_error = ?2, updated_at = ?3 WHERE id = ?1",
                    params![job.id, error, now],
                )?;
            } else {
                let delay = after_ms.unwrap_or_else(|| backoff_ms(job.attempts, job.id));
                conn.execute(
                    "UPDATE jobs SET status = 'queued', last_error = ?2, next_run_at = ?3, updated_at = ?4 WHERE id = ?1",
                    params![job.id, error, now + delay, now],
                )?;
            }
        }
    }
    Ok(())
}

/// 2s, 4s, 8s, ... capped at 30 min, with up to 25% jitter so retries don't stampede.
pub fn backoff_ms(attempts: i64, salt: i64) -> i64 {
    let exp = (attempts.max(1) - 1).min(20) as u32;
    let base = BASE_DELAY_MS.saturating_mul(1i64 << exp).min(MAX_DELAY_MS);
    let jitter_seed = (salt as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (now_ms() as u64);
    let jitter = (jitter_seed % 1000) as i64 * base / 4000;
    base + jitter
}

/// Jobs left 'running' by a crash or app exit go back to the queue.
pub fn reset_running(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE jobs SET status = 'queued', attempts = MAX(attempts - 1, 0), next_run_at = ?1 WHERE status = 'running'",
        [now_ms()],
    )?)
}

pub fn retry_failed(conn: &Connection, kind: Option<&str>) -> Result<usize> {
    let now = now_ms();
    Ok(match kind {
        Some(k) => conn.execute(
            "UPDATE jobs SET status = 'queued', attempts = 0, next_run_at = ?1 WHERE status = 'failed' AND kind = ?2",
            params![now, k],
        )?,
        None => conn.execute(
            "UPDATE jobs SET status = 'queued', attempts = 0, next_run_at = ?1 WHERE status = 'failed'",
            [now],
        )?,
    })
}

pub fn clear_failed(conn: &Connection, kind: Option<&str>) -> Result<usize> {
    Ok(match kind {
        Some(k) => conn.execute("DELETE FROM jobs WHERE status = 'failed' AND kind = ?1", [k])?,
        None => conn.execute("DELETE FROM jobs WHERE status = 'failed'", [])?,
    })
}

pub fn stats(conn: &Connection) -> Result<Vec<KindStats>> {
    let mut stmt = conn.prepare(
        "SELECT kind,
                SUM(status = 'queued'), SUM(status = 'running'), SUM(status = 'failed')
         FROM jobs GROUP BY kind ORDER BY kind",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(KindStats { kind: r.get(0)?, queued: r.get(1)?, running: r.get(2)?, failed: r.get(3)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn failed(conn: &Connection, limit: i64) -> Result<Vec<FailedJob>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, item_id, attempts, last_error, payload FROM jobs
         WHERE status = 'failed' ORDER BY updated_at DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |r| {
        let payload: String = r.get(5)?;
        Ok(FailedJob {
            id: r.get(0)?,
            kind: r.get(1)?,
            item_id: r.get(2)?,
            attempts: r.get(3)?,
            last_error: r.get(4)?,
            payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[test]
    fn backoff_grows_and_caps() {
        let d1 = backoff_ms(1, 1);
        let d2 = backoff_ms(2, 1);
        let d5 = backoff_ms(5, 1);
        assert!((2_000..2_500).contains(&d1), "{d1}");
        assert!((4_000..5_000).contains(&d2), "{d2}");
        assert!((32_000..40_000).contains(&d5), "{d5}");
        assert!(backoff_ms(50, 1) <= MAX_DELAY_MS + MAX_DELAY_MS / 4);
    }

    #[test]
    fn retry_then_fail_permanently() {
        let conn = db::open_in_memory().unwrap();
        enqueue(&conn, DOWNLOAD, None, serde_json::json!({"url": "x"})).unwrap();
        for attempt in 1..=3 {
            let job = claim(&conn, DOWNLOAD).unwrap().expect("job due");
            assert_eq!(job.attempts, attempt);
            fail(&conn, &job, Failure::Retry { error: "boom".into(), after_ms: Some(0) }, 3).unwrap();
        }
        assert!(claim(&conn, DOWNLOAD).unwrap().is_none());
        let s = stats(&conn).unwrap();
        assert_eq!(s[0].failed, 1);
        assert_eq!(retry_failed(&conn, None).unwrap(), 1);
        let job = claim(&conn, DOWNLOAD).unwrap().unwrap();
        assert_eq!(job.attempts, 1);
        complete(&conn, job.id).unwrap();
        assert!(stats(&conn).unwrap().is_empty());
    }

    #[test]
    fn waiting_while_offline_uses_no_attempts() {
        let conn = db::open_in_memory().unwrap();
        enqueue(&conn, UPLOAD, None, serde_json::Value::Null).unwrap();
        for _ in 0..20 {
            let job = claim(&conn, UPLOAD).unwrap().expect("job due");
            assert_eq!(job.attempts, 1, "waiting never counts as a try");
            fail(&conn, &job, Failure::Wait { error: "offline".into(), after_ms: 0 }, 3).unwrap();
        }
        let job = claim(&conn, UPLOAD).unwrap().unwrap();
        fail(&conn, &job, Failure::Wait { error: "offline".into(), after_ms: 60_000 }, 3).unwrap();
        assert!(claim(&conn, UPLOAD).unwrap().is_none(), "waits before the next try");
        assert!(stats(&conn).unwrap().iter().all(|s| s.failed == 0));
    }

    #[test]
    fn backoff_delays_claim_and_running_is_reset() {
        let conn = db::open_in_memory().unwrap();
        enqueue(&conn, THUMB, None, serde_json::Value::Null).unwrap();
        let job = claim(&conn, THUMB).unwrap().unwrap();
        fail(&conn, &job, Failure::Retry { error: "e".into(), after_ms: None }, 8).unwrap();
        assert!(claim(&conn, THUMB).unwrap().is_none(), "should wait for backoff");
        assert!(next_due_in(&conn, THUMB).unwrap().unwrap() > 1000);

        enqueue(&conn, OCR, None, serde_json::Value::Null).unwrap();
        let _running = claim(&conn, OCR).unwrap().unwrap();
        assert_eq!(reset_running(&conn).unwrap(), 1);
        assert!(claim(&conn, OCR).unwrap().is_some());
    }
}
