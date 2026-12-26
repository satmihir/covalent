//! What a job was asked for over its life, and the joining of jobs older versions split.
use super::History;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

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

/// Join makes one job of each session's jobs in a chat. Older versions began a new one whenever
/// a session was given more after its turn ended. The latest is kept, as it says how things
/// stand, under the first one's title. It runs once, when the columns it fills are added.
pub(super) fn join(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let split: Vec<(String, String)> = tx
        .prepare(
            "SELECT chat_id, session_id FROM jobs GROUP BY chat_id, session_id HAVING count(*) > 1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (chat, session) in split {
        let mut ids: Vec<String> = tx
            .prepare("SELECT id FROM jobs WHERE chat_id = ?1 AND session_id = ?2 ORDER BY state IN ('working','waiting'), rowid")?
            .query_map([&chat, &session], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let kept = ids.pop().expect("a split session has jobs");
        let (title, started): (String, i64) = tx.query_row(
            "SELECT title, started_at_ms FROM jobs WHERE id = ?1",
            [&ids[0]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // Every job but the first began with a follow-up.
        for id in ids[1..].iter().chain([&kept]) {
            tx.execute(
                "UPDATE job_history SET kind = 'step' WHERE job_id = ?1 AND kind = 'started'",
                [id],
            )?;
        }
        for column in ["charts", "items"] {
            let shown: Option<String> = tx
                .query_row(
                    &format!("SELECT {column} FROM jobs WHERE chat_id = ?1 AND session_id = ?2 AND {column} != '[]' ORDER BY rowid DESC LIMIT 1"),
                    [&chat, &session],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(shown) = shown {
                tx.execute(
                    &format!("UPDATE jobs SET {column} = ?2 WHERE id = ?1"),
                    [&kept, &shown],
                )?;
            }
        }
        for id in &ids {
            tx.execute(
                "UPDATE OR IGNORE job_runs SET job_id = ?2, state = CASE state WHEN 'working' THEN state ELSE 'past' END WHERE job_id = ?1",
                [id, &kept],
            )?;
            tx.execute("DELETE FROM job_runs WHERE job_id = ?1", [id])?;
            tx.execute(
                "UPDATE OR IGNORE job_questions SET job_id = ?2 WHERE job_id = ?1",
                [id, &kept],
            )?;
            tx.execute("DELETE FROM job_questions WHERE job_id = ?1", [id])?;
            for (table, column) in [
                ("job_history", "job_id"),
                ("job_outbox", "job_id"),
                ("job_messages", "source_job"),
                ("job_messages", "target_job"),
            ] {
                tx.execute(
                    &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                    [id, &kept],
                )?;
            }
            tx.execute("DELETE FROM jobs WHERE id = ?1", [id])?;
        }
        tx.execute(
            "UPDATE jobs SET title = ?2, started_at_ms = ?3 WHERE id = ?1",
            params![kept, title, started],
        )?;
    }
    // Work that ended before cards stayed open is over, unless it has a pull request to follow.
    tx.execute_batch(
        "UPDATE jobs SET pull = json_extract(git, '$.pull_request') WHERE json_extract(git, '$.pull_request') IS NOT NULL;
         UPDATE jobs SET closed_at_ms = ended_at_ms WHERE (pull IS NULL OR json_extract(pull, '$.state') IN ('MERGED','CLOSED')) AND state NOT IN ('working','waiting');",
    )?;
    tx.commit()
}
