//! Persist the counting observations and publish the one silence-driven transition.
use super::{add_history, by_id, json_column, left, Job, Left};
use crate::store::Store;
use rusqlite::params;

fn displayed(estimate: left::Estimate) -> Left {
    Left {
        low_ms: estimate.low_ms,
        high_ms: estimate.high_ms,
        at_ms: estimate.at_ms,
        slipped: estimate.slipped,
    }
}

impl Store {
    /// Record a report and its estimate atomically, for each working job in the session.
    pub(crate) fn count_jobs(
        &self,
        seat: &str,
        doing: &str,
        count: Option<(u32, u32)>,
        similar: bool,
        now: i64,
    ) -> rusqlite::Result<Vec<Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(String, Option<left::Track>)> = {
            let mut stmt = tx.prepare("SELECT id, time_track FROM jobs WHERE seat = ?1 AND state = 'working' ORDER BY rowid")?;
            let rows = stmt.query_map([seat], |r| Ok((r.get(0)?, json_column(r, 1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut jobs = Vec::new();
        for (id, track) in rows {
            let mut track = track.unwrap_or_default();
            track.count(count, similar, now);
            let left = track.left(now).map(displayed);
            let (done, total) = count.unzip();
            tx.execute(
                "UPDATE jobs SET doing = ?2, done = ?3, total = ?4, time_track = ?5, time_left = ?6 WHERE id = ?1",
                params![id, doing, done, total, serde_json::to_string(&track).expect("track is serializable"), left.as_ref().map(|l| serde_json::to_string(l).expect("estimate is serializable"))],
            )?;
            add_history(&tx, &id, "update", doing, now)?;
            if let Some(job) = by_id(&tx, &id)? {
                jobs.push(job);
            }
        }
        tx.commit()?;
        Ok(jobs)
    }

    /// Re-evaluate only jobs that have not already published a slip. The values
    /// otherwise stay anchored at the last report so the page can count them down.
    pub(crate) fn slipped_jobs(&self, now: i64) -> rusqlite::Result<Vec<Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(String, left::Track)> = {
            let mut stmt = tx.prepare("SELECT id, time_track FROM jobs WHERE state = 'working' AND time_track IS NOT NULL AND time_left IS NOT NULL AND json_extract(time_left, '$.slipped') = 0 ORDER BY rowid")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get(0)?, json_column::<left::Track>(r, 1)?)))?;
            rows.map(|row| {
                row.and_then(|(id, track)| {
                    track.map(|t| (id, t)).ok_or(rusqlite::Error::InvalidQuery)
                })
            })
            .collect::<rusqlite::Result<_>>()?
        };
        let mut changed = Vec::new();
        for (id, track) in rows {
            if track.slips_at().is_some_and(|at| now >= at) {
                if let Some(estimate) = track.left(now).filter(|e| e.slipped) {
                    let left = displayed(estimate);
                    tx.execute(
                        "UPDATE jobs SET time_left = ?2 WHERE id = ?1",
                        params![
                            id,
                            serde_json::to_string(&left).expect("estimate is serializable")
                        ],
                    )?;
                    if let Some(job) = by_id(&tx, &id)? {
                        changed.push(job);
                    }
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }
}
