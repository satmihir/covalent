//! The pull request a job's work is in, as GitHub last described it. It outlives the turns.
use super::{by_id, json_column, Job};
use crate::store::Store;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

const DAY: i64 = 86_400_000;

/// CHECKS_WAIT is how long a pull request without checks may still get some: GitHub shows them
/// seconds after a push, and says until then that nothing keeps it from being merged.
const CHECKS_WAIT: i64 = 120_000;

/// Checks_wait is that time, or the seconds that COVALENT_CHECKS_WAIT gives.
fn checks_wait() -> i64 {
    static WAIT: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| {
        let set = std::env::var("COVALENT_CHECKS_WAIT").ok();
        let seconds = set.and_then(|text| text.trim().parse::<u32>().ok());
        seconds.map_or(CHECKS_WAIT, |seconds| i64::from(seconds) * 1000)
    })
}

/// Followed is a job whose pull request is to be read again.
pub(crate) struct Followed {
    pub id: String,
    /// seat finds the session's worktree.
    pub seat: String,
    /// url is that of the pull request known so far.
    pub url: Option<String>,
    /// working says that the session may move to another branch and pull request.
    pub working: bool,
    /// due_ms is when a pull request that has no checks counts as one without any.
    pub due_ms: Option<i64>,
}

/// Settle makes what GitHub just said of a pull request into what a card says of it, and tells
/// since when it has been as it is: opened, or last pushed to. `since` tells that of `old`, and
/// `changed_ms` when GitHub last saw a change to it.
fn settle(
    old: Option<&Value>,
    since: i64,
    mut pull: Value,
    changed_ms: Option<i64>,
    now: i64,
    wait: i64,
) -> (Value, i64) {
    let unsure = pull["unsure"] == true;
    if let Some(pull) = pull.as_object_mut() {
        pull.retain(|key, _| key != "unsure" && key != "changed_at");
    }
    let old = old.filter(|old| old["url"] == pull["url"]);
    // What git's own look at the branch found says less than what is known already.
    if let Some(old) = old.filter(|_| pull["head"].is_null() && pull["state"] == "OPEN") {
        return (old.clone(), since);
    }
    // A merge does not come undone; GitHub can take a while to say that it happened.
    if let Some(old) = old.filter(|old| old["state"] == "MERGED" && pull["state"] == "OPEN") {
        return (old.clone(), since);
    }
    let known = old.filter(|old| old["head"] == pull["head"]);
    let since = match (known, old) {
        (Some(_), _) => since,
        // First seen, it may have been open for long. GitHub's times are cut to the second.
        (None, None) => changed_ms.map_or(now, |at| now.min(at + 999)),
        // A new commit came since the last look, unless GitHub's time for it is not in yet.
        (None, Some(_)) => changed_ms
            .map(|at| at + 999)
            .filter(|at| (now - 60_000..=now).contains(at))
            .unwrap_or(now),
    };
    let counts = |pull: &Value| {
        (
            pull["passed"].clone(),
            pull["running"].clone(),
            pull["failing"].clone(),
        )
    };
    if unsure {
        // GitHub is working out whether it can be merged. Nothing else is new, so nothing changed.
        if let Some(old) = known.filter(|old| counts(old) == counts(&pull)) {
            pull["status"] = old["status"].clone();
        }
    }
    if pull["status"] == "ready" && !has_checks(&pull) && now < since + wait {
        pull["status"] = "open".into();
    }
    (pull, since)
}

fn has_checks(pull: &Value) -> bool {
    pull["passed"].as_i64().unwrap_or(0) > 0
        || pull["running"].as_i64().unwrap_or(0) > 0
        || pull["failing"].as_array().is_some_and(|f| !f.is_empty())
}

impl Store {
    /// Followed_pulls lists the jobs that may have news on GitHub: those at work, which may open
    /// a pull request at any time, and those whose pull request is neither merged nor closed.
    pub(crate) fn followed_pulls(&self, now: i64) -> rusqlite::Result<Vec<Followed>> {
        let mut rows = self.conn.prepare(
            "SELECT id, seat, state IN ('working','waiting'), pull, coalesce(pull_since_ms, 0)
             FROM jobs WHERE state IN ('working','waiting')
                OR (pull IS NOT NULL AND coalesce(json_extract(pull, '$.state'), '') NOT IN ('MERGED','CLOSED')
                    AND coalesce(ended_at_ms, ?1) > ?1 - ?2)",
        )?;
        let followed = rows.query_map([now, 30 * DAY], |r| {
            let pull: Option<Value> = json_column(r, 3)?;
            let since: i64 = r.get(4)?;
            Ok(Followed {
                id: r.get(0)?,
                seat: r.get(1)?,
                working: r.get(2)?,
                url: pull
                    .as_ref()
                    .and_then(|pull| Some(pull["url"].as_str()?.to_owned())),
                due_ms: pull
                    .filter(|pull| pull["status"] == "open" && !has_checks(pull))
                    .map(|_| since + checks_wait()),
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
        said: &Value,
        asked: Option<&str>,
        now: i64,
    ) -> rusqlite::Result<Option<Job>> {
        let changed_ms = match said["changed_at"].as_str() {
            Some(at) => self
                .conn
                .query_row("SELECT unixepoch(?1) * 1000", [at], |r| {
                    r.get::<_, Option<i64>>(0)
                })?,
            None => None,
        };
        let tx = self.conn.unchecked_transaction()?;
        let old: Option<(Option<String>, i64)> = tx
            .query_row(
                "SELECT pull, coalesce(pull_since_ms, 0) FROM jobs WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((old, since)) = old else {
            return Ok(None);
        };
        let old: Option<Value> = old.and_then(|text| serde_json::from_str(&text).ok());
        if let (Some(asked), Some(old)) = (asked, &old) {
            if old["url"].as_str() != Some(asked) {
                return Ok(None);
            }
        }
        let (pull, now_since) = settle(
            old.as_ref(),
            since,
            said.clone(),
            changed_ms,
            now,
            checks_wait(),
        );
        let mut changed = old.as_ref() != Some(&pull);
        if changed || now_since != since {
            tx.execute(
                "UPDATE jobs SET pull = ?2, pull_since_ms = ?3 WHERE id = ?1",
                params![id, pull.to_string(), now_since],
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WAIT: i64 = 120_000;

    fn pull(head: &str, status: &str, passed: i64) -> Value {
        json!({"url": "u", "state": "OPEN", "head": head, "status": status,
            "passed": passed, "running": 0, "failing": []})
    }

    #[test]
    fn a_pull_request_is_ready_without_checks_only_once_none_can_be_expected() {
        let told = pull("one", "ready", 0);
        let (first, since) = settle(None, 0, told.clone(), None, 1_000, WAIT);
        assert_eq!((&first["status"], since), (&json!("open"), 1_000));
        // Its checks came after all.
        let mut running = pull("one", "running", 0);
        running["running"] = 1.into();
        let (seen, since) = settle(Some(&first), since, running, None, 9_000, WAIT);
        assert_eq!((&seen["status"], since), (&json!("running"), 1_000));
        let (ready, since) = settle(
            Some(&seen),
            since,
            pull("one", "ready", 1),
            None,
            20_000,
            WAIT,
        );
        assert_eq!(ready["status"], "ready");
        // A new commit begins the wait anew.
        let (pushed, since) = settle(
            Some(&ready),
            since,
            pull("two", "ready", 0),
            None,
            500_000,
            WAIT,
        );
        assert_eq!((&pushed["status"], since), (&json!("open"), 500_000));
        let again = |now| {
            settle(
                Some(&pushed),
                since,
                pull("two", "ready", 0),
                None,
                now,
                WAIT,
            )
            .0
        };
        assert_eq!(again(since + WAIT - 1)["status"], "open");
        assert_eq!(again(since + WAIT)["status"], "ready");
    }

    #[test]
    fn one_first_seen_long_after_it_was_opened_does_not_wait_again() {
        let told = pull("one", "ready", 0);
        let (seen, _) = settle(None, 0, told, Some(1_000), 1_000_000, WAIT);
        assert_eq!(seen["status"], "ready");
    }

    #[test]
    fn a_merge_stays_and_github_working_something_out_is_no_news() {
        let mut merged = pull("one", "merged", 1);
        merged["state"] = "MERGED".into();
        let (still, _) = settle(Some(&merged), 5, pull("one", "ready", 1), None, 9, WAIT);
        assert_eq!(still, merged);

        let conflicts = pull("one", "conflicts", 1);
        let mut unsure = pull("one", "ready", 1);
        unsure["unsure"] = true.into();
        unsure["changed_at"] = "2026-01-01T00:00:00Z".into();
        let (still, _) = settle(Some(&conflicts), 5, unsure, None, 9, WAIT);
        assert_eq!(still, conflicts);
    }
}
