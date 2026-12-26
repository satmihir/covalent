//! What a job was asked for over its life, and the joining of jobs older versions had apart.
use super::{ending_text, job, History, Job, JOB};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Earlier steps a card can unfold; the job's page has the whole history.
const EARLIER: usize = 20;

/// Step is one thing the owner asked of a job, and how that part of the work ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub ask: String,
    pub outcome: Option<String>,
    pub at_ms: i64,
}

/// Steps reads the asks out of a job's history. It returns those before the current one, the
/// current one when it is not what the job began with, and when this stretch of work began.
pub(super) fn steps(history: Vec<History>) -> (Vec<Step>, Option<String>, Option<i64>) {
    let mut steps: Vec<Step> = Vec::new();
    let mut since = None;
    for row in history {
        if row.kind == "ended" {
            if let Some(last) = steps.last_mut() {
                last.outcome = Some(row.text);
            }
            continue;
        }
        if steps.last().is_none_or(|last| last.outcome.is_some()) {
            since = Some(row.at_ms);
        }
        steps.push(Step {
            ask: row.text,
            outcome: None,
            at_ms: row.at_ms,
        });
    }
    let current = steps.pop();
    let step = current.filter(|_| !steps.is_empty()).map(|step| step.ask);
    let skip = steps.len().saturating_sub(EARLIER);
    (steps.split_off(skip), step, since)
}

/// Join makes one job of all the jobs a session has. Older versions began one in each chat that
/// gave it something to do and, before `split` databases were joined, one whenever it was given
/// more after its turn ended. A database with one job for each session is left as it is.
pub(super) fn join(conn: &Connection, split: bool) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    if split {
        tx.execute_batch(
            "UPDATE jobs SET pull = json_extract(git, '$.pull_request') WHERE json_extract(git, '$.pull_request') IS NOT NULL;",
        )?;
    }
    let sessions: Vec<String> = tx
        .prepare("SELECT session_id FROM jobs WHERE session_id != '' GROUP BY session_id HAVING count(*) > 1")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for session in sessions {
        join_session(&tx, &session)?;
    }
    if split {
        // Work that ended before cards stayed open is over, unless it has a pull request to follow.
        tx.execute_batch(
            "UPDATE jobs SET closed_at_ms = ended_at_ms WHERE (pull IS NULL OR json_extract(pull, '$.state') IN ('MERGED','CLOSED')) AND state NOT IN ('working','waiting');",
        )?;
    }
    tx.commit()
}

fn active(job: &Job) -> bool {
    matches!(job.state.as_str(), "working" | "waiting")
}

/// Over says whether a pull request needs no more following.
fn over(pull: &Value) -> bool {
    matches!(pull["state"].as_str(), Some("MERGED" | "CLOSED"))
}

/// Join_session keeps the job its session worked on last, as that says how things stand. It goes
/// to the chat of the first one, under the first one's title, with the history of all.
fn join_session(tx: &Connection, session: &str) -> rusqlite::Result<()> {
    let jobs: Vec<Job> = tx
        .prepare(&format!(
            "{JOB} WHERE session_id = ?1 ORDER BY started_at_ms, rowid"
        ))?
        .query_map([session], job)?
        .collect::<rusqlite::Result<_>>()?;
    let first = jobs[0].clone();
    let mut histories = Vec::new();
    for job in &jobs {
        histories.push(history(tx, job)?);
    }
    let worked = |at: usize| {
        let job: &Job = &jobs[at];
        let last = histories[at].last().map_or(0, |row| row.at_ms);
        let last = last.max(job.ended_at_ms.unwrap_or(0));
        (job.state == "working", last.max(job.started_at_ms), at)
    };
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by_key(|at| std::cmp::Reverse(worked(*at)));
    let last = order[0];
    let kept = jobs[last].clone();
    let others: Vec<&Job> = order[1..].iter().map(|at| &jobs[*at]).collect();

    // Its card sits under the last reply in the first one's chat that gave it work.
    let under: Option<String> = tx
        .query_row(
            "SELECT m.id FROM jobs j JOIN messages m ON m.id = j.message_id
             WHERE j.session_id = ?1 AND j.chat_id = ?2 AND m.chat_id = ?2 ORDER BY m.rowid DESC LIMIT 1",
            [session, &first.chat_id],
            |r| r.get(0),
        )
        .optional()?;
    let shown = |column: &str, own: bool| -> rusqlite::Result<Option<String>> {
        if own {
            return Ok(None);
        }
        for job in &others {
            let text: String = tx.query_row(
                &format!("SELECT {column} FROM jobs WHERE id = ?1"),
                [&job.id],
                |r| r.get(0),
            )?;
            if text != "[]" {
                return Ok(Some(text));
            }
        }
        Ok(None)
    };
    let charts = shown("charts", !kept.charts.is_empty())?;
    let items = shown("items", !kept.items.is_empty())?;

    // Its pull request is followed on, or else the latest that another of them had.
    let (mut pull, mut closed) = (kept.pull.clone(), kept.closed_at_ms);
    if pull.is_none() {
        if let Some(other) = others.iter().find(|job| job.pull.is_some()) {
            pull = other.pull.clone();
            closed = if pull.as_ref().is_some_and(over) {
                closed.or(other.closed_at_ms).or(kept.ended_at_ms)
            } else {
                closed.and(other.closed_at_ms)
            };
        }
    }
    // A question that still waits for the owner keeps the work waiting, as it always did.
    let open = |job: &&&Job| job.question.as_ref().is_some_and(|q| q.state == "open");
    let asked = others.iter().find(|job| active(job) && open(job));
    let asked = asked.filter(|_| {
        matches!(kept.state.as_str(), "working" | "waiting" | "finished") && !open(&&&kept)
    });
    let waits = asked.is_some() && kept.state == "finished";
    if waits || active(&kept) {
        closed = None;
    }

    // The steps are in the order they were asked for, and the one worked on last comes last.
    let mut stretches: Vec<(bool, i64, Vec<History>)> = Vec::new();
    for (at, rows) in histories.into_iter().enumerate() {
        let parts = stretches_of(rows);
        let count = parts.len();
        for (n, part) in parts.into_iter().enumerate() {
            stretches.push((at == last && n + 1 == count, part[0].at_ms, part));
        }
    }
    stretches.sort_by_key(|(current, at, _)| (*current, *at));

    for other in &others {
        if let Some(message) = &other.message_id {
            tx.execute(
                "INSERT OR IGNORE INTO job_pointers (message_id, job_id)
                 SELECT id, ?2 FROM messages WHERE id = ?1 AND chat_id != ?3",
                [message, &kept.id, &first.chat_id],
            )?;
        }
    }
    if let Some(message) = &kept.message_id {
        tx.execute(
            "INSERT OR IGNORE INTO job_pointers (message_id, job_id)
             SELECT id, ?2 FROM messages WHERE id = ?1 AND chat_id != ?3",
            [message, &kept.id, &first.chat_id],
        )?;
    }
    for other in &others {
        tx.execute(
            "UPDATE OR IGNORE job_runs SET job_id = ?2, state = CASE state WHEN 'working' THEN state ELSE 'past' END WHERE job_id = ?1",
            [&other.id, &kept.id],
        )?;
        for table in ["job_questions", "job_pointers"] {
            tx.execute(
                &format!("UPDATE OR IGNORE {table} SET job_id = ?2 WHERE job_id = ?1"),
                [&other.id, &kept.id],
            )?;
        }
        for (table, column) in [
            ("job_outbox", "job_id"),
            ("job_messages", "source_job"),
            ("job_messages", "target_job"),
        ] {
            tx.execute(
                &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                [&other.id, &kept.id],
            )?;
        }
        for table in ["job_runs", "job_questions", "job_pointers", "job_history"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE job_id = ?1"),
                [&other.id],
            )?;
        }
        tx.execute("DELETE FROM jobs WHERE id = ?1", [&other.id])?;
    }
    tx.execute("DELETE FROM job_history WHERE job_id = ?1", [&kept.id])?;
    let mut begun = false;
    let mut at = 0;
    for row in stretches.into_iter().flat_map(|(_, _, rows)| rows) {
        let kind = match row.kind.as_str() {
            // Every step but the first was a follow-up.
            "started" | "step" if begun => "step",
            "started" | "step" => "started",
            kind => kind,
        };
        begun |= asks(&row.kind);
        at = at.max(row.at_ms);
        tx.execute(
            "INSERT INTO job_history (job_id, at_ms, kind, text) VALUES (?1, ?2, ?3, ?4)",
            params![kept.id, at, kind, row.text],
        )?;
    }
    if waits {
        // It has not ended after all.
        tx.execute(
            "DELETE FROM job_history WHERE kind = 'ended' AND rowid =
                (SELECT max(rowid) FROM job_history WHERE job_id = ?1)",
            [&kept.id],
        )?;
    }
    tx.execute(
        "UPDATE job_outbox SET chat_id = ?2 WHERE job_id = ?1",
        [&kept.id, &first.chat_id],
    )?;
    tx.execute(
        "UPDATE jobs SET chat_id = ?2, message_id = ?3, title = ?4, started_at_ms = ?5,
            charts = coalesce(?6, charts), items = coalesce(?7, items), pull = ?8, closed_at_ms = ?9
         WHERE id = ?1",
        params![
            kept.id,
            first.chat_id,
            under,
            first.title,
            first.started_at_ms,
            charts,
            items,
            pull.map(|pull| pull.to_string()),
            closed,
        ],
    )?;
    if let Some(question) = asked.and_then(|job| job.question.as_ref()) {
        tx.execute(
            "UPDATE jobs SET question = ?2, state = CASE WHEN ?3 THEN 'waiting' ELSE state END,
                ended_at_ms = CASE WHEN ?3 THEN NULL ELSE ended_at_ms END WHERE id = ?1",
            params![
                kept.id,
                serde_json::to_string(question).expect("question is serializable"),
                waits
            ],
        )?;
    }
    Ok(())
}

/// Asks says whether a row of history begins a step.
fn asks(kind: &str) -> bool {
    matches!(kind, "started" | "step" | "message")
}

/// History reads what a job kept of its life. One from before there was a history has at least
/// what it was asked and how it ended.
fn history(tx: &Connection, job: &Job) -> rusqlite::Result<Vec<History>> {
    let mut rows: Vec<History> = tx
        .prepare("SELECT at_ms, kind, text FROM job_history WHERE job_id = ?1 ORDER BY rowid")?
        .query_map([&job.id], |r| {
            Ok(History {
                at_ms: r.get(0)?,
                kind: r.get(1)?,
                text: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let row = |at_ms: i64, kind: &str, text: String| History {
        at_ms,
        kind: kind.into(),
        text,
    };
    if !rows.iter().any(|row| asks(&row.kind)) {
        rows.insert(0, row(job.started_at_ms, "started", job.title.clone()));
    }
    let ended = rows
        .iter()
        .rposition(|row| asks(&row.kind))
        .is_some_and(|ask| rows[ask..].iter().any(|row| row.kind == "ended"));
    if let Some(at) = job.ended_at_ms.filter(|_| !ended) {
        rows.push(row(at, "ended", ending_text(job)));
    }
    Ok(rows)
}

/// Stretches_of parts a history where work was asked for after an ending.
fn stretches_of(rows: Vec<History>) -> Vec<Vec<History>> {
    let mut parts: Vec<Vec<History>> = Vec::new();
    let mut ended = true;
    for row in rows {
        if parts.is_empty() || (ended && asks(&row.kind)) {
            parts.push(Vec::new());
            ended = false;
        }
        ended |= row.kind == "ended";
        parts.last_mut().expect("there is one").push(row);
    }
    parts
}
