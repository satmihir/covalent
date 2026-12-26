//! The pull request a job's work is in, as GitHub last described it. It outlives the turns.
use super::{by_id, Job};
use crate::store::Store;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

const DAY: i64 = 86_400_000;

/// Followed is a job whose pull request is to be read again.
pub(crate) struct Followed {
    pub id: String,
    pub session_id: String,
    /// url is that of the pull request known so far.
    pub url: Option<String>,
    pub working: bool,
    pub every_ms: i64,
}

impl Store {
    /// Followed_pulls lists the jobs that may have news on GitHub: those at work, which may open
    /// a pull request at any time, and those whose pull request is neither merged nor closed.
    pub(crate) fn followed_pulls(&self, now: i64) -> rusqlite::Result<Vec<Followed>> {
        let mut rows = self.conn.prepare(
            "SELECT id, session_id, json_extract(pull, '$.url'), state = 'working', ended_at_ms,
                    coalesce(json_extract(pull, '$.running'), 0)
             FROM jobs WHERE state = 'working'
                OR (pull IS NOT NULL AND coalesce(json_extract(pull, '$.state'), '') NOT IN ('MERGED','CLOSED')
                    AND coalesce(ended_at_ms, ?1) > ?1 - ?2)",
        )?;
        let followed = rows.query_map([now, 30 * DAY], |r| {
            let ended: Option<i64> = r.get(4)?;
            let running: i64 = r.get(5)?;
            Ok(Followed {
                id: r.get(0)?,
                session_id: r.get(1)?,
                url: r.get(2)?,
                working: r.get(3)?,
                every_ms: if running > 0 {
                    30_000
                } else if ended.is_none_or(|at| at > now - DAY) {
                    60_000
                } else {
                    600_000
                },
            })
        })?;
        followed.collect()
    }

    /// Set_job_pull keeps what GitHub says and closes a job that is over once its pull request
    /// is. It returns the job if anything changed. An answer about `asked` is dropped if the job
    /// has another pull request by now.
    pub(crate) fn set_job_pull(
        &self,
        id: &str,
        pull: &Value,
        asked: Option<&str>,
        now: i64,
    ) -> rusqlite::Result<Option<Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let old: Option<Option<String>> = tx
            .query_row("SELECT pull FROM jobs WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        let Some(old) = old else { return Ok(None) };
        let old: Option<Value> = old.and_then(|text| serde_json::from_str(&text).ok());
        if let (Some(asked), Some(old)) = (asked, &old) {
            if old["url"].as_str() != Some(asked) {
                return Ok(None);
            }
        }
        let mut changed = old.as_ref() != Some(pull);
        if changed {
            tx.execute(
                "UPDATE jobs SET pull = ?2 WHERE id = ?1",
                params![id, pull.to_string()],
            )?;
        }
        changed |= tx.execute(
            "UPDATE jobs SET closed_at_ms = ?2 WHERE id = ?1 AND closed_at_ms IS NULL
             AND state NOT IN ('working','waiting') AND json_extract(pull, '$.state') IN ('MERGED','CLOSED')",
            params![id, now],
        )? > 0;
        let job = if changed { by_id(&tx, id)? } else { None };
        tx.commit()?;
        Ok(job)
    }

    /// Dismiss_job puts an ended job away. More work in its session brings it back.
    pub(crate) fn dismiss_job(&self, id: &str, now: i64) -> rusqlite::Result<Option<Job>> {
        self.conn.execute(
            "UPDATE jobs SET closed_at_ms = ?2 WHERE id = ?1 AND closed_at_ms IS NULL AND state NOT IN ('working','waiting')",
            params![id, now],
        )?;
        by_id(&self.conn, id)
    }
}
