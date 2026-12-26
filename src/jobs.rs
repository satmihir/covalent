//! A job is the work given to one coding session, through all its follow-ups, whichever chat asks
//! for them. The chat it began in shows it as one card, under the reply there that last gave it
//! something to do, drawn from the record kept here, so nothing depends on the chat's model
//! checking in. reactor's events say what happened; the session's own reports, through
//! the tools below, say what it means.

mod left;
mod lists;
pub(crate) mod outbox;
mod pointers;
mod pull;
mod steps;
mod timing;
pub(crate) use lists::ListedJob;
pub use pointers::Pointer;
pub(crate) use pull::Followed;
pub use steps::Step;
mod shown;

use crate::coding::{Begun, Ended, Outcome, BACKEND, CLAUDE_CODE};
use crate::store::Store;
use reagent::session_api::{HostTool, HostToolOutcome, RunRef, SessionRef};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// LINE bounds each line of text a card shows.
const LINE: usize = 300;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS jobs (
        id TEXT PRIMARY KEY NOT NULL,
        chat_id TEXT NOT NULL REFERENCES chats(id),
        message_id TEXT REFERENCES messages(id),
        seat TEXT NOT NULL,
        session_id TEXT NOT NULL,
        backend TEXT NOT NULL,
        name TEXT NOT NULL,
        repo TEXT NOT NULL,
        title TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('working','waiting','finished','failed','stopped','lost')),
        doing TEXT,
        done INTEGER,
        total INTEGER,
        action TEXT,
        result TEXT,
        evidence TEXT,
        note TEXT,
        git TEXT,
        notice_id TEXT REFERENCES messages(id),
        started_at_ms INTEGER NOT NULL,
        ended_at_ms INTEGER,
        question TEXT,
        time_left TEXT,
        time_track TEXT,
        charts TEXT NOT NULL DEFAULT '[]',
        items TEXT NOT NULL DEFAULT '[]',
        pull TEXT,
        closed_at_ms INTEGER,
        pull_since_ms INTEGER
    );
    CREATE INDEX IF NOT EXISTS jobs_by_chat ON jobs(chat_id);
    CREATE UNIQUE INDEX IF NOT EXISTS jobs_working ON jobs(chat_id, seat) WHERE state IN ('working','waiting');
    CREATE TABLE IF NOT EXISTS job_runs (
        job_id TEXT NOT NULL REFERENCES jobs(id),
        run_id TEXT NOT NULL,
        state TEXT NOT NULL DEFAULT 'working',
        PRIMARY KEY (job_id, run_id)
    );
    CREATE INDEX IF NOT EXISTS job_runs_working ON job_runs(run_id) WHERE state = 'working';
    CREATE TABLE IF NOT EXISTS job_events (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        cursor INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS job_history (
        job_id TEXT NOT NULL REFERENCES jobs(id),
        at_ms INTEGER NOT NULL,
        kind TEXT NOT NULL,
        text TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS job_history_by_job ON job_history(job_id);
    CREATE TABLE IF NOT EXISTS job_questions (
        job_id TEXT NOT NULL REFERENCES jobs(id),
        id TEXT NOT NULL,
        PRIMARY KEY (job_id, id)
    );
    CREATE TABLE IF NOT EXISTS job_outbox (
        request_id TEXT PRIMARY KEY, chat_id TEXT NOT NULL, job_id TEXT NOT NULL,
        text TEXT NOT NULL, state TEXT NOT NULL CHECK (state IN ('pending', 'sent')),
        at_ms INTEGER NOT NULL,
        steer_run TEXT,
        retry_key TEXT,
        stop_requested INTEGER NOT NULL DEFAULT 0,
        prior_runs TEXT NOT NULL DEFAULT '[]'
    );
    CREATE TABLE IF NOT EXISTS job_messages (
        request_id TEXT PRIMARY KEY, source_job TEXT NOT NULL, text TEXT NOT NULL,
        target_job TEXT
    );
    CREATE TABLE IF NOT EXISTS job_pointers (
        message_id TEXT NOT NULL REFERENCES messages(id),
        job_id TEXT NOT NULL REFERENCES jobs(id),
        PRIMARY KEY (message_id, job_id)
    );";

/// Upgrade old databases without changing the names referenced by job_runs.
pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'jobs'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let split = sql.as_deref().is_some_and(|s| !s.contains("closed_at_ms"));
    if sql.as_deref().is_some_and(|s| !s.contains("'waiting'")) {
        let foreign_keys: i64 = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
        conn.pragma_update(None, "foreign_keys", false)?;
        let result = (|| {
            let tx = conn.unchecked_transaction()?;
            let create = SCHEMA
                .split(';')
                .next()
                .unwrap()
                .replace("IF NOT EXISTS jobs (", "jobs_new (");
            tx.execute_batch(&create)?;
            let old_columns: Vec<String> = tx
                .prepare("SELECT name FROM pragma_table_info('jobs')")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let new_columns: Vec<String> = tx
                .prepare("SELECT name FROM pragma_table_info('jobs_new')")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let common = new_columns
                .iter()
                .filter(|c| old_columns.contains(c))
                .map(|c| format!("\"{}\"", c))
                .collect::<Vec<_>>()
                .join(",");
            tx.execute_batch(&format!("INSERT INTO jobs_new ({common}) SELECT {common} FROM jobs; DROP TABLE jobs; ALTER TABLE jobs_new RENAME TO jobs;"))?;
            tx.commit()
        })();
        conn.pragma_update(None, "foreign_keys", foreign_keys != 0)?;
        result?;
    }
    conn.execute_batch(SCHEMA)?;
    let has_track: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name = 'time_track')",
        [],
        |r| r.get(0),
    )?;
    if !has_track {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN time_track TEXT")?;
    }
    // A database just made has these columns and no jobs to join.
    let lasting = |name: &str| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name = ?1)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    if !lasting("pull")? {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN pull TEXT")?;
    }
    if !lasting("closed_at_ms")? {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN closed_at_ms INTEGER")?;
    }
    if !lasting("pull_since_ms")? {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN pull_since_ms INTEGER")?;
    }
    for (name, declaration) in [
        ("steer_run", "TEXT"),
        ("retry_key", "TEXT"),
        ("stop_requested", "INTEGER NOT NULL DEFAULT 0"),
        ("prior_runs", "TEXT NOT NULL DEFAULT '[]'"),
    ] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('job_outbox') WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )?;
        if !exists {
            conn.execute_batch(&format!(
                "ALTER TABLE job_outbox ADD COLUMN {name} {declaration}"
            ))?;
        }
    }
    // Existing installations may already have the old partial index.
    conn.execute_batch("DROP INDEX IF EXISTS jobs_working; CREATE UNIQUE INDEX jobs_working ON jobs(chat_id, seat) WHERE state IN ('working','waiting');")?;
    steps::join(conn, split)
}

fn json_column<T: serde::de::DeserializeOwned>(
    row: &Row,
    index: usize,
) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = row.get(index)?;
    text.map(|s| {
        serde_json::from_str(&s).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })
    })
    .transpose()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub at_ms: i64,
    pub kind: String,
    pub text: String,
}

/// The ending shown to the owner, not a result reported before a failed or lost turn.
fn ending_text(job: &Job) -> String {
    if !matches!(job.state.as_str(), "failed" | "lost") {
        if let Some(result) = &job.result {
            return result.clone();
        }
    }
    if let Some(note) = job.note.as_deref().filter(|note| !note.is_empty()) {
        let text = note
            .strip_prefix("ended with ")
            .and_then(|rest| rest.split_once(": "))
            .filter(|(code, _)| {
                !code.is_empty() && code.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
            })
            .map_or(note, |(_, text)| text);
        let mut chars = text.chars();
        return match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        };
    }
    match job.state.as_str() {
        "failed" => "Failed",
        "lost" => "Lost track of it",
        "stopped" => "Stopped",
        _ => "Finished",
    }
    .into()
}

/// Reopen and discard atomically. Only an explicitly uncertain pending delivery
/// may bypass the steer guard; a normal delivery failure must not do so.
fn reopen_question(
    conn: &Connection,
    job_id: &str,
    question_id: &str,
    uncertain: bool,
) -> rusqlite::Result<bool> {
    let changed = conn.execute("UPDATE jobs SET question = json_set(question, '$.state', CASE WHEN state IN ('working','waiting') THEN 'open' ELSE 'withdrawn' END, '$.answer', NULL, '$.answered_at_ms', NULL) WHERE id = ?1 AND json_extract(question, '$.id') = ?2 AND json_extract(question, '$.state') = 'answered' AND (?3 OR NOT EXISTS (SELECT 1 FROM job_outbox WHERE request_id = 'answer-' || ?2 AND steer_run IS NOT NULL))", params![job_id, question_id, uncertain])? != 0;
    conn.execute("DELETE FROM job_outbox WHERE request_id = 'answer-' || ?1 AND state = 'pending' AND (?2 OR steer_run IS NULL)", params![question_id, uncertain])?;
    if changed {
        conn.execute("DELETE FROM job_history WHERE rowid = (SELECT rowid FROM job_history WHERE job_id = ?1 AND kind = 'answered' ORDER BY rowid DESC LIMIT 1)", [job_id])?;
    }
    Ok(changed)
}

/// Move_to_reply puts a job's card under the reply being written, which gave it more to do.
/// Words from the job's own page have no reply and leave it where it is.
fn move_to_reply(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE jobs SET message_id = coalesce((SELECT m.id FROM messages m WHERE m.chat_id = jobs.chat_id
            AND m.role = 'assistant' AND m.status = 'pending' ORDER BY m.rowid LIMIT 1), message_id) WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

fn add_history(
    conn: &Connection,
    job_id: &str,
    kind: &str,
    text: &str,
    at_ms: i64,
) -> rusqlite::Result<()> {
    conn.execute("INSERT INTO job_history (job_id, at_ms, kind, text)
        SELECT ?1, max(?4, coalesce((SELECT at_ms FROM job_history WHERE job_id = ?1 ORDER BY rowid DESC LIMIT 1), ?4)), ?2, ?3
        WHERE NOT EXISTS (SELECT 1 FROM job_history WHERE rowid = (SELECT rowid FROM job_history WHERE job_id = ?1 ORDER BY rowid DESC LIMIT 1) AND kind = ?2 AND text = ?3)", params![job_id, kind, text, at_ms])?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub text: String,
    pub options: Vec<Choice>,
    pub state: String,
    pub answer: Option<String>,
    pub asked_at_ms: i64,
    pub answered_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub cost: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Left {
    pub low_ms: i64,
    pub high_ms: i64,
    pub at_ms: i64,
    pub slipped: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    pub title: String,
    pub kind: String,
    pub unit: Option<String>,
    pub goal: Option<f64>,
    pub points: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub label: String,
    pub value: f64,
    pub outcome: Option<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Items {
    pub title: String,
    pub rows: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub text: String,
    pub state: String,
    pub detail: Option<String>,
}

/// Job is one card. It lasts as long as its session's work does: a follow-up after it ended, such
/// as opening a pull request, is its next step, whichever chat asked for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// chat_id is the chat it began in, which has its card.
    pub chat_id: String,
    /// message_id is the reply there that last gave it work, which the card sits under.
    pub message_id: Option<String>,
    pub session_id: String,
    pub backend: String,
    /// name is the session's, and its branch's.
    pub name: String,
    pub repo: String,
    /// title says what the user first asked for; step is what they asked for last, if more.
    pub title: String,
    pub step: Option<String>,
    /// earlier lists what was asked before that and how it ended, oldest first.
    #[serde(default)]
    pub earlier: Vec<Step>,
    /// state is `working`, `finished`, `failed`, `stopped`, or `lost` when the session went away
    /// and nobody can tell what it did.
    pub state: String,
    /// doing, done and total are the session's own words and count.
    pub doing: Option<String>,
    pub done: Option<u32>,
    pub total: Option<u32>,
    /// action is the latest tool call seen, in words.
    pub action: Option<String>,
    /// result and evidence are the session's own two lines about how it ended.
    pub result: Option<String>,
    pub evidence: Option<String>,
    /// note says how it ended when the session did not: a failure, or its reply's first words.
    pub note: Option<String>,
    /// git is what Covalent read in the worktree itself once the work ended.
    pub git: Option<Value>,
    /// notice_id finds the full reply, when has_reply says there is one.
    pub notice_id: Option<String>,
    pub has_reply: bool,
    /// notice_ids are the endings the chat was told of, one for each turn.
    #[serde(default)]
    pub notice_ids: Vec<String>,
    pub started_at_ms: i64,
    /// since_ms is when this stretch of work began, after the last ending.
    #[serde(default)]
    pub since_ms: i64,
    pub ended_at_ms: Option<i64>,
    /// pull is the work's pull request as GitHub last described it.
    pub pull: Option<Value>,
    /// closed_at_ms is when there was nothing more to follow: its pull request was merged or
    /// closed, or the user put the card away.
    pub closed_at_ms: Option<i64>,
    pub question: Option<Question>,
    pub left: Option<Left>,
    pub charts: Vec<Chart>,
    pub items: Vec<Items>,
}

const JOB: &str = "SELECT id, chat_id, message_id, session_id, backend, name, repo, title, state,
    doing, done, total, action, result, evidence, note, git, notice_id,
    EXISTS (SELECT 1 FROM coding_replies r WHERE r.notice_id = jobs.notice_id),
    started_at_ms, ended_at_ms, question, time_left, charts, items, pull, closed_at_ms,
    (SELECT json_group_array(n.notice_id) FROM job_runs r JOIN coding_notices n ON n.run_id = r.run_id
        JOIN messages m ON m.id = n.notice_id WHERE r.job_id = jobs.id AND m.chat_id = jobs.chat_id),
    (SELECT json_group_array(json_object('at_ms', at_ms, 'kind', kind, 'text', text)) FROM
        (SELECT at_ms, kind, text FROM job_history h WHERE h.job_id = jobs.id
         AND kind IN ('started','step','message','ended') ORDER BY h.rowid))
    FROM jobs";

fn job(row: &Row) -> rusqlite::Result<Job> {
    let git: Option<String> = row.get(16)?;
    let started_at_ms = row.get(19)?;
    let (earlier, step, since) = steps::steps(json_column(row, 28)?.unwrap_or_default());
    Ok(Job {
        id: row.get(0)?,
        chat_id: row.get(1)?,
        message_id: row.get(2)?,
        session_id: row.get(3)?,
        backend: row.get(4)?,
        name: row.get(5)?,
        repo: row.get(6)?,
        title: row.get(7)?,
        step,
        earlier,
        state: row.get(8)?,
        doing: row.get(9)?,
        done: row.get(10)?,
        total: row.get(11)?,
        action: row.get(12)?,
        result: row.get(13)?,
        evidence: row.get(14)?,
        note: row.get(15)?,
        git: git.and_then(|text| serde_json::from_str(&text).ok()),
        notice_id: row.get(17)?,
        has_reply: row.get(18)?,
        notice_ids: json_column(row, 27)?.unwrap_or_default(),
        started_at_ms,
        since_ms: since.unwrap_or(started_at_ms),
        ended_at_ms: row.get(20)?,
        question: json_column(row, 21)?,
        left: json_column(row, 22)?,
        charts: json_column(row, 23)?.unwrap_or_default(),
        items: json_column(row, 24)?.unwrap_or_default(),
        pull: json_column(row, 25)?,
        closed_at_ms: row.get(26)?,
    })
}

fn by_id(conn: &Connection, id: &str) -> rusqlite::Result<Option<Job>> {
    conn.query_row(&format!("{JOB} WHERE id = ?1"), [id], job)
        .optional()
}

/// Known is the job that a session has already.
struct Known {
    id: String,
    chat_id: String,
    title: String,
    active: bool,
}

/// Known_job finds the one job of a turn's session. A session that has not said its ID yet is
/// told by its seat.
fn known_job(conn: &Connection, run: &RunRef) -> rusqlite::Result<Option<Known>> {
    conn.query_row(
        "SELECT j.id, j.chat_id, j.title, j.state IN ('working','waiting')
         FROM jobs j LEFT JOIN job_runs r ON r.job_id = j.id AND r.run_id = ?1
         WHERE r.run_id IS NOT NULL OR (j.session_id = ?2 AND (?2 != '' OR j.seat = ?3))
         ORDER BY r.run_id IS NULL, j.rowid DESC LIMIT 1",
        params![run.run_id, run.session.session_id, run.session.instance_id],
        |row| {
            Ok(Known {
                id: row.get(0)?,
                chat_id: row.get(1)?,
                title: row.get(2)?,
                active: row.get(3)?,
            })
        },
    )
    .optional()
}

/// Working is a turn of a job that has not ended.
pub(crate) struct Working {
    pub chat_id: String,
    pub begun: Begun,
}

impl Store {
    pub fn add_history(
        &self,
        job_id: &str,
        kind: &str,
        text: &str,
        at_ms: i64,
    ) -> rusqlite::Result<()> {
        add_history(&self.conn, job_id, kind, text, at_ms)
    }

    pub fn history(&self, job_id: &str) -> rusqlite::Result<Vec<History>> {
        let mut stmt = self.conn.prepare(
            "SELECT at_ms, kind, text FROM job_history WHERE job_id = ?1 ORDER BY rowid",
        )?;
        let rows = stmt.query_map([job_id], |r| {
            Ok(History {
                at_ms: r.get(0)?,
                kind: r.get(1)?,
                text: r.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Whether this job previously had this question, including replaced questions.
    pub fn knows_job_question(&self, job_id: &str, question_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM job_questions WHERE job_id = ?1 AND id = ?2)",
            params![job_id, question_id],
            |row| row.get(0),
        )
    }

    /// Atomically claim the open question. The caller delivers the answer only on true.
    pub fn answer_question(
        &self,
        job_id: &str,
        question_id: &str,
        answer: &str,
        now: i64,
    ) -> rusqlite::Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute("UPDATE jobs SET question = json_set(question, '$.state', 'answered', '$.answer', ?3, '$.answered_at_ms', ?4) WHERE id = ?1 AND json_extract(question, '$.id') = ?2 AND json_extract(question, '$.state') = 'open'", params![job_id, question_id, answer, now])? != 0;
        if changed {
            add_history(&tx, job_id, "answered", &line(answer), now)?;
            tx.execute("INSERT INTO job_outbox (request_id, chat_id, job_id, text, state, at_ms, prior_runs)
                SELECT 'answer-' || ?2, chat_id, id, '[Question reference: answer-' || ?2 || ']' || char(10) || char(10) || 'The user answered your question.' || char(10) || 'Question: ' || json_extract(question, '$.text') || char(10) || 'Answer: ' || ?3, 'pending', ?4, (SELECT json_group_array(r.run_id) FROM job_runs r JOIN jobs prior ON prior.id = r.job_id WHERE prior.seat = jobs.seat AND prior.session_id = jobs.session_id AND r.state != 'working') FROM jobs WHERE id = ?1",
                params![job_id, question_id, answer, now])?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn reopen_question(&self, job_id: &str, question_id: &str) -> rusqlite::Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = reopen_question(&tx, job_id, question_id, false)?;
        tx.commit()?;
        Ok(changed)
    }

    /// Stop a job with no active turn, if it is still waiting.
    pub fn stop_waiting_job(&self, id: &str, now: i64) -> rusqlite::Result<Option<Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute("UPDATE jobs SET state = 'stopped', ended_at_ms = ?2, time_left = NULL, question = CASE WHEN json_extract(question, '$.state') = 'open' OR EXISTS (SELECT 1 FROM job_outbox WHERE job_id = ?1 AND request_id = 'answer-' || json_extract(question, '$.id') AND state = 'pending') THEN json_set(question, '$.state', 'withdrawn', '$.answer', NULL, '$.answered_at_ms', NULL) ELSE question END WHERE id = ?1 AND state = 'waiting'", params![id, now])?;
        if changed != 0 {
            tx.execute(
                "DELETE FROM job_outbox WHERE job_id = ?1 AND state = 'pending' AND NOT EXISTS (SELECT 1 FROM job_messages m WHERE m.request_id = job_outbox.request_id)",
                [id],
            )?;
        }
        let job = if changed != 0 { by_id(&tx, id)? } else { None };
        if let Some(job) = &job {
            add_history(&tx, id, "ended", &ending_text(job), now)?;
        }
        tx.commit()?;
        Ok(job)
    }

    /// Jobs lists a chat's jobs, oldest first.
    pub fn jobs(&self, chat_id: &str) -> rusqlite::Result<Vec<Job>> {
        let mut rows = self
            .conn
            .prepare(&format!("{JOB} WHERE chat_id = ?1 ORDER BY rowid"))?;
        let jobs = rows.query_map([chat_id], job)?;
        jobs.collect()
    }

    pub fn job(&self, id: &str) -> rusqlite::Result<Option<Job>> {
        by_id(&self.conn, id)
    }

    /// Job_home is the chat that has the card of a turn's session, if there is one.
    pub(crate) fn job_home(&self, run: &RunRef) -> rusqlite::Result<Option<String>> {
        Ok(known_job(&self.conn, run)?.map(|known| known.chat_id))
    }

    /// Begin_job records a turn a chat's tool call started, in the one job its session has,
    /// which stays in the chat it began in. Only a session without one gets a new job, in this
    /// chat. A turn already recorded changes nothing.
    pub fn begin_job(&mut self, chat_id: &str, begun: &Begun, now: i64) -> rusqlite::Result<Job> {
        let tx = self.conn.transaction()?;
        let session = &begun.run.session;
        let known = known_job(&tx, &begun.run)?;
        let id = match &known {
            Some(known) => known.id.clone(),
            None => {
                let id = reagent::types::new_id();
                tx.execute(
                    "INSERT INTO jobs (id, chat_id, message_id, seat, session_id, backend, name, repo, title, state, started_at_ms)
                     VALUES (?1, ?2, (SELECT id FROM messages WHERE chat_id = ?2 AND role = 'assistant'
                        AND status = 'pending' ORDER BY rowid LIMIT 1), ?3, ?4, ?5, ?6, ?7, ?8, 'working', ?9)",
                    params![
                        id,
                        chat_id,
                        session.instance_id,
                        session.session_id,
                        begun.backend,
                        begun.name,
                        begun.repo,
                        line(&begun.title),
                        now
                    ],
                )?;
                add_history(&tx, &id, "started", &line(&begun.title), now)?;
                id
            }
        };
        let added = tx.execute(
            "INSERT OR IGNORE INTO job_runs (job_id, run_id) VALUES (?1, ?2)",
            params![id, begun.run.run_id],
        )?;
        if added > 0 {
            if let Some(known) = &known {
                let ask = line(&begun.title);
                if !known.active || ask != known.title {
                    add_history(&tx, &id, "step", &ask, now)?;
                }
                if !known.active {
                    // This stretch of work ends as its own turns do, and reports for itself.
                    tx.execute(
                        "UPDATE job_runs SET state = 'past' WHERE job_id = ?1 AND state != 'working'",
                        [&id],
                    )?;
                    tx.execute(
                        "UPDATE jobs SET doing = NULL, done = NULL, total = NULL, action = NULL, note = NULL,
                            notice_id = NULL, question = NULL, time_track = NULL, time_left = NULL WHERE id = ?1",
                        [&id],
                    )?;
                }
                if known.chat_id == chat_id {
                    move_to_reply(&tx, &id)?;
                }
                tx.execute(
                    "UPDATE jobs SET seat = ?2, closed_at_ms = NULL WHERE id = ?1",
                    [&id, &session.instance_id],
                )?;
            }
            // What the session said it finished was the turn before this one.
            tx.execute(
                "UPDATE jobs SET result = NULL, evidence = NULL, time_track = CASE WHEN state = 'waiting' THEN NULL ELSE time_track END, time_left = CASE WHEN state = 'waiting' THEN NULL ELSE time_left END, state = 'working', ended_at_ms = NULL, git = NULL WHERE id = ?1",
                [&id],
            )?;
        }
        let job = by_id(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        tx.commit()?;
        Ok(job)
    }

    /// Job_asked records what a chat asks of a working job in the turn it is in.
    pub(crate) fn job_asked(
        &self,
        chat_id: &str,
        run_id: &str,
        ask: &str,
        now: i64,
    ) -> rusqlite::Result<Option<Job>> {
        let tx = self.conn.unchecked_transaction()?;
        let job: Option<(String, bool)> = tx
            .query_row(
                "SELECT j.id, j.chat_id = ?1 FROM jobs j JOIN job_runs r ON r.job_id = j.id WHERE r.run_id = ?2",
                [chat_id, run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((id, own)) = job else {
            return Ok(None);
        };
        add_history(&tx, &id, "step", &line(ask), now)?;
        if own {
            move_to_reply(&tx, &id)?;
        }
        let job = by_id(&tx, &id)?;
        tx.commit()?;
        Ok(job)
    }

    /// End_job_run records how a turn ended, None for one that was stopped. The job ends with
    /// its last turn. It returns the job unless the turn had ended already.
    pub fn end_job_run(
        &mut self,
        chat_id: &str,
        run: &RunRef,
        ended: Option<&Ended>,
        now: i64,
    ) -> rusqlite::Result<Option<Job>> {
        let state = match ended.map(|e| e.outcome) {
            None => "stopped",
            Some(Outcome::Completed) => "finished",
            Some(Outcome::Failed) => "failed",
            Some(Outcome::Unknown) => "lost",
        };
        let tx = self.conn.transaction()?;
        let id: Option<String> = tx
            .query_row(
                "SELECT j.id FROM jobs j JOIN job_runs r ON r.job_id = j.id
                 WHERE j.chat_id = ?1 AND r.run_id = ?2 AND r.state = 'working'",
                [chat_id, &run.run_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id else {
            return Ok(None);
        };
        tx.execute(
            "UPDATE job_runs SET state = ?3 WHERE job_id = ?1 AND run_id = ?2",
            params![id, run.run_id, state],
        )?;
        let note = ended.map(|e| line(e.brief()));
        tx.execute(
            "UPDATE jobs SET note = coalesce(?2, note), notice_id = coalesce(
                (SELECT n.notice_id FROM coding_notices n JOIN messages m ON m.id = n.notice_id
                 WHERE n.run_id = ?3 AND m.chat_id = ?4 ORDER BY m.rowid DESC LIMIT 1), notice_id)
             WHERE id = ?1",
            params![id, note, run.run_id, chat_id],
        )?;
        // When a process dies, the turn it was in is lost and those behind it never started.
        tx.execute(
            "UPDATE jobs SET ended_at_ms = ?2, state = CASE
                WHEN EXISTS (SELECT 1 FROM job_runs WHERE job_id = ?1 AND state = 'lost') THEN 'lost'
                ELSE (SELECT state FROM job_runs WHERE job_id = ?1 ORDER BY rowid DESC LIMIT 1) END
             WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM job_runs WHERE job_id = ?1 AND state = 'working')",
            params![id, now],
        )?;
        let mut job = by_id(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        if job.state != "working" {
            tx.execute("UPDATE jobs SET time_left = NULL WHERE id = ?1", [&id])?;
            let pending: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM job_outbox o WHERE job_id = ?1 AND state = 'pending' AND NOT EXISTS (SELECT 1 FROM job_messages m WHERE m.request_id = o.request_id))",
                [&id],
                |r| r.get(0),
            )?;
            if job.state == "finished"
                && (pending || job.question.as_ref().is_some_and(|q| q.state == "open"))
            {
                tx.execute(
                    "UPDATE jobs SET state = 'waiting', ended_at_ms = NULL WHERE id = ?1",
                    [&id],
                )?;
            } else {
                if job.state != "finished" {
                    tx.execute("UPDATE jobs SET question = json_set(question, '$.state', 'withdrawn', '$.answer', NULL, '$.answered_at_ms', NULL) WHERE id = ?1 AND (json_extract(question, '$.state') = 'open' OR EXISTS (SELECT 1 FROM job_outbox WHERE job_id = ?1 AND request_id = 'answer-' || json_extract(question, '$.id') AND state = 'pending'))", [&id])?;
                    tx.execute(
                        "DELETE FROM job_outbox WHERE job_id = ?1 AND state = 'pending' AND NOT EXISTS (SELECT 1 FROM job_messages m WHERE m.request_id = job_outbox.request_id)",
                        [&id],
                    )?;
                }
                add_history(&tx, &id, "ended", &ending_text(&job), now)?;
            }
            job = by_id(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        }
        tx.commit()?;
        Ok(Some(job))
    }

    /// Set_job_git keeps what git said about an ended job's worktree.
    pub fn set_job_git(&self, id: &str, git: &Value) -> rusqlite::Result<Option<Job>> {
        self.conn.execute(
            "UPDATE jobs SET git = ?2 WHERE id = ?1 AND state NOT IN ('working','waiting')",
            params![id, git.to_string()],
        )?;
        by_id(&self.conn, id)
    }

    /// Unchecked_jobs are those whose branch was not read when they ended, because Covalent
    /// went away first, as `(id, session_id)`. Only a session's latest job can still be read:
    /// its branch may have moved on from the others.
    pub(crate) fn unchecked_jobs(&self) -> rusqlite::Result<Vec<(String, String)>> {
        let mut rows = self.conn.prepare(
            "SELECT id, session_id FROM jobs j WHERE git IS NULL AND state NOT IN ('working','waiting')
             AND NOT EXISTS (SELECT 1 FROM jobs l WHERE l.session_id = j.session_id AND l.rowid > j.rowid)",
        )?;
        let unchecked = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        unchecked.collect()
    }

    /// Working_job_runs lists the turns no end is recorded for, in the order they were given.
    pub(crate) fn working_job_runs(&self) -> rusqlite::Result<Vec<Working>> {
        let mut rows = self.conn.prepare(
            "SELECT j.chat_id, j.name, j.backend, j.repo, j.title, j.session_id, j.seat, r.run_id
             FROM job_runs r JOIN jobs j ON j.id = r.job_id WHERE r.state = 'working' ORDER BY r.rowid",
        )?;
        let working = rows.query_map([], |row| {
            let backend: String = row.get(2)?;
            Ok(Working {
                chat_id: row.get(0)?,
                begun: Begun {
                    name: row.get(1)?,
                    backend: if backend == CLAUDE_CODE {
                        CLAUDE_CODE
                    } else {
                        BACKEND
                    },
                    repo: row.get(3)?,
                    title: row.get(4)?,
                    run: RunRef {
                        session: SessionRef {
                            session_id: row.get(5)?,
                            instance_id: row.get(6)?,
                        },
                        run_id: row.get(7)?,
                    },
                },
            })
        })?;
        working.collect()
    }

    /// Set_job_action shows a tool call of a job's turn as what the job is doing now.
    pub fn set_job_action(&self, run_id: &str, action: &str) -> rusqlite::Result<Vec<Job>> {
        self.update_jobs(
            "UPDATE jobs SET action = ?2 WHERE state = 'working' AND action IS NOT ?2
             AND id IN (SELECT job_id FROM job_runs WHERE run_id = ?1 AND state = 'working')
             RETURNING id",
            params![run_id, line(action)],
        )
    }

    /// Job_report keeps what a session said of its own work through one of its tools.
    pub fn job_report(&self, seat: &str, report: &Report) -> Result<Vec<Job>, JobReportError> {
        match report {
            Report::Update {
                doing,
                count,
                similar,
            } => Ok(self.count_jobs(seat, doing, *count, *similar, crate::chats::now_ms())?),
            Report::Ask { question, options } => {
                let now = crate::chats::now_ms();
                let q = Question {
                    id: reagent::types::new_id(),
                    text: question.clone(),
                    options: options.clone(),
                    state: "open".into(),
                    answer: None,
                    asked_at_ms: now,
                    answered_at_ms: None,
                };
                let tx = self.conn.unchecked_transaction()?;
                let id: Option<String> = tx.query_row("SELECT j.id FROM job_runs r JOIN jobs j ON j.id = r.job_id WHERE j.seat = ?1 AND j.state = 'working' AND r.state = 'working' ORDER BY r.rowid LIMIT 1", [seat], |r| r.get(0)).optional()?;
                let mut jobs = Vec::new();
                if let Some(id) = id {
                    // A question persisted before this table existed must also remain known
                    // when it is replaced for the first time after upgrading.
                    if let Some(previous) = by_id(&tx, &id)?.and_then(|job| job.question) {
                        tx.execute(
                            "INSERT OR IGNORE INTO job_questions (job_id, id) VALUES (?1, ?2)",
                            params![id, previous.id],
                        )?;
                    }
                    tx.execute(
                        "INSERT INTO job_questions (job_id, id) VALUES (?1, ?2)",
                        params![id, q.id],
                    )?;
                    tx.execute(
                        "UPDATE jobs SET question = ?2 WHERE id = ?1",
                        params![
                            id,
                            serde_json::to_string(&q).expect("question is serializable")
                        ],
                    )?;
                    add_history(&tx, &id, "asked", question, now)?;
                    if let Some(job) = by_id(&tx, &id)? {
                        jobs.push(job);
                    }
                }
                tx.commit()?;
                Ok(jobs)
            }
            Report::Finish { result, evidence } => Ok(self.update_jobs(
                "UPDATE jobs SET result = ?2, evidence = ?3
                 WHERE seat = ?1 AND state = 'working' RETURNING id",
                params![seat, result, evidence],
            )?),
            Report::Chart(_) | Report::Items(_) => shown::save(&self.conn, seat, report),
        }
    }

    fn update_jobs(&self, sql: &str, args: impl rusqlite::Params) -> rusqlite::Result<Vec<Job>> {
        let ids: Vec<String> = self
            .conn
            .prepare(sql)?
            .query_map(args, |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.iter()
            .filter_map(|id| by_id(&self.conn, id).transpose())
            .collect()
    }

    /// Job_cursor is how far reactor's events have been read.
    pub fn job_cursor(&self) -> rusqlite::Result<u64> {
        let cursor = self
            .conn
            .query_row("SELECT cursor FROM job_events", [], |row| row.get(0))
            .optional()?;
        Ok(cursor.unwrap_or(0))
    }

    pub fn set_job_cursor(&self, cursor: u64) -> rusqlite::Result<()> {
        self.conn
            .execute(
                "INSERT INTO job_events (id, cursor) VALUES (1, ?1)
                 ON CONFLICT (id) DO UPDATE SET cursor = excluded.cursor",
                [cursor],
            )
            .map(drop)
    }
}

/// A report may be refused by validation or fail while saving.
#[derive(Debug)]
pub enum JobReportError {
    Refused(String),
    Database(rusqlite::Error),
}

impl From<rusqlite::Error> for JobReportError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

/// Report is what a session says of its own work.
#[derive(Debug, PartialEq)]
pub enum Report {
    Update {
        doing: String,
        /// count is how many of how many are done.
        count: Option<(u32, u32)>,
        similar: bool,
    },
    Finish {
        result: String,
        evidence: Option<String>,
    },
    Ask {
        question: String,
        options: Vec<Choice>,
    },
    Chart(Chart),
    Items(Items),
}

const UPDATE: &str = "job_update";
const FINISH: &str = "job_finish";
const ASK: &str = "job_ask";
const CHART: &str = "job_chart";
const ITEMS: &str = "job_items";

/// Tools are what every coding session is given to report with. A session started before them
/// has none, and its card shows only what reactor saw.
pub(crate) fn tools() -> Vec<HostTool> {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| HostTool {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
        read_only: true,
    };
    vec![
        HostTool { name: CHART.into(), description: shown::CHART_DESCRIPTION.into(), input_schema: shown::chart_schema(), read_only: true },
        HostTool { name: ITEMS.into(), description: shown::ITEMS_DESCRIPTION.into(), input_schema: shown::items_schema(), read_only: true },
        tool(ASK, "Ask only when a choice belongs to the owner and a wrong guess would waste real work. Continue work independent of the answer, or end your turn; this does not block you. The question may be at most 2000 characters; each option label and cost may be at most 300 characters.",
            json!({"question":{"type":"string"}, "options":{"type":"array","minItems":2,"maxItems":4,"items":{"type":"object","properties":{"label":{"type":"string"},"cost":{"type":"string"}},"required":["label"],"additionalProperties":false}}}), &["question", "options"]),
        tool(
            UPDATE,
            "Update the card the user is watching. Call it as you start, and when you move to a different step; not on a timer or for every command. When you repeat something a known number of times, such as test runs, call it with done and total after each one. Set similar to true only when the counted steps take about equally long.",
            json!({
                "doing":{"type":"string","description":"What you are doing now, in one short plain line for someone not reading the code, such as: Measuring how long a cold start takes."},
                "done":{"type":"integer","minimum":0,"description":"How many steps or repeats are done, when you know how many there are. Give it with total."},
                "total":{"type":"integer","minimum":1,"description":"How many there are in all."},
                "similar":{"type":"boolean","description":"True only when the counted steps take about equally long."}
            }),
            &["doing"],
        ),
        tool(
            FINISH,
            "Put the ending on the card, once, just before your final reply. If you could not do what was asked, say that as the result.",
            json!({
                "result":{"type":"string","description":"What the user got, in one plain line."},
                "evidence":{"type":"string","description":"One line on how you know: a check you ran and what it showed, or a figure before and after. Leave it out if you checked nothing."}
            }),
            &["result"],
        ),
    ]
}

/// Report reads one call of a session's own tools.
pub(crate) fn report(name: &str, args: &Value) -> Result<Report, String> {
    let said = |key: &str| {
        let text = args[key].as_str().unwrap_or("").trim();
        (!text.is_empty()).then(|| line(text))
    };
    let count = |key: &str| args[key].as_u64().and_then(|n| u32::try_from(n).ok());
    match name {
        CHART => shown::chart(args).map(Report::Chart),
        ITEMS => shown::items(args).map(Report::Items),
        ASK => {
            if args
                .as_object()
                .is_none_or(|o| o.keys().any(|k| k != "question" && k != "options"))
            {
                return Err("provide only question and options".into());
            }
            let question = args
                .get("question")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("question must be nonempty text")?;
            if question.chars().count() > 2000 {
                return Err("question must be at most 2000 characters".into());
            }
            let choices = args
                .get("options")
                .and_then(Value::as_array)
                .filter(|v| (2..=4).contains(&v.len()))
                .ok_or("options must contain two to four choices")?;
            let mut options: Vec<Choice> = Vec::new();
            for choice in choices {
                if choice
                    .as_object()
                    .is_none_or(|o| o.keys().any(|k| k != "label" && k != "cost"))
                {
                    return Err("each option may have only a label and optional cost".into());
                }
                let label = choice
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("each option needs a nonempty label")?;
                if label.chars().count() > 300 {
                    return Err("option label must be at most 300 characters".into());
                }
                if options
                    .iter()
                    .any(|c| c.label.to_lowercase() == label.to_lowercase())
                {
                    return Err("option labels must be different, ignoring case".into());
                }
                let cost = match choice.get("cost") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => {
                        let cost = s.trim();
                        if cost.chars().count() > 300 {
                            return Err("option cost must be at most 300 characters".into());
                        }
                        (!cost.is_empty()).then(|| cost.to_owned())
                    }
                    _ => return Err("option cost must be text".into()),
                };
                options.push(Choice {
                    label: label.to_owned(),
                    cost,
                });
            }
            Ok(Report::Ask {
                question: question.to_owned(),
                options,
            })
        }
        UPDATE => Ok(Report::Update {
            doing: said("doing").ok_or("doing is empty")?,
            // Half a count, or one past its end, says nothing worth showing.
            count: count("done")
                .zip(count("total"))
                .filter(|(done, total)| *total > 0 && done <= total),
            similar: match args.get("similar") {
                None => false,
                Some(Value::Bool(v)) => *v,
                _ => return Err("similar must be true or false".into()),
            },
        }),
        FINISH => Ok(Report::Finish {
            result: said("result").ok_or("result is empty")?,
            evidence: said("evidence"),
        }),
        _ => Err(format!("Covalent has no tool named {name}")),
    }
}

pub(crate) fn answer(result: Result<(), String>) -> HostToolOutcome {
    HostToolOutcome {
        ok: result.is_ok(),
        message: result.err().unwrap_or_default(),
        data: json!({}),
    }
}

/// Action says in words what a tool call reactor saw is doing, for either agent's tools. The
/// arguments are cut short in long calls, which then name no file or command.
pub(crate) fn action(name: &str, arguments: &str) -> Option<String> {
    let args: Value = serde_json::from_str(arguments).unwrap_or_default();
    let text = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| args[*key].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let file = || {
        text(&["path", "file_path", "notebook_path"])
            .and_then(|path| path.rsplit('/').next())
            .map(str::to_owned)
    };
    let on = |verb: &str, file: Option<String>, else_: &str| match file {
        Some(file) => format!("{verb} {file}"),
        None => format!("{verb} {else_}"),
    };
    Some(match name.to_ascii_lowercase().as_str() {
        "exec" | "bash" | "run_command" | "shell" => match text(&["description"]) {
            Some(said) => said.to_owned(),
            None => match command(&args) {
                Some(command) => format!("Running {command}"),
                None => "Running a command".into(),
            },
        },
        "write_file" | "write" => on("Writing", file(), "a file"),
        "edit_file" | "edit" | "multiedit" | "notebookedit" => on("Editing", file(), "files"),
        "delete_file" => on("Deleting", file(), "a file"),
        "read_file" | "read" | "view_image" => on("Reading", file(), "files"),
        "search_text" | "list_files" | "grep" | "glob" | "ls" => "Looking through the code".into(),
        "web_search" | "websearch" | "webfetch" => "Looking something up online".into(),
        "spawn" | "task" | "agent" => "Handing part of the work to a helper".into(),
        // Its own reports are on the card already, and other calls are bookkeeping.
        _ => return None,
    })
}

/// Command is the first line of the command a call runs: re:agent's is a list of arguments,
/// often a shell and its script, and Claude Code's is text.
fn command(args: &Value) -> Option<String> {
    let argv: Vec<&str> = args["argv"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let command = match argv.as_slice() {
        [] => args["command"].as_str()?.to_owned(),
        argv => {
            // Settings given ahead of the command say nothing about what it does.
            let set = |arg: &&&str| **arg == "env" || is_setting(arg);
            let argv = &argv[argv.iter().take_while(set).count()..];
            let script = argv.iter().position(|arg| is_script_flag(arg));
            match (argv.first(), script.and_then(|at| argv.get(at + 1))) {
                (Some(shell), Some(script)) if shell.ends_with("sh") => (*script).to_owned(),
                _ => argv.join(" "),
            }
        }
    };
    let first = command.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(first.to_owned())
}

/// Is_script_flag reports whether a shell takes its next argument as the script: -c, -lc, -euc.
fn is_script_flag(arg: &str) -> bool {
    arg.starts_with('-') && !arg.starts_with("--") && arg.ends_with('c')
}

/// Is_setting reports whether an argument sets an environment variable, as in `NAME=value`.
fn is_setting(arg: &str) -> bool {
    arg.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase() || c == '_')
    })
}

/// Line makes text fit one line of a card.
fn line(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::coding::clip(&text, LINE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        for chat in ["a", "b"] {
            store.create_chat(chat, "m", "low", None, 1).unwrap();
        }
        (dir, store)
    }

    fn begun(run: &str) -> Begun {
        Begun {
            name: "faster-start".into(),
            backend: BACKEND,
            repo: "me/proj".into(),
            title: "Make a cold start\nfaster".into(),
            run: RunRef {
                session: SessionRef {
                    session_id: "s".into(),
                    instance_id: "seat".into(),
                },
                run_id: run.into(),
            },
        }
    }

    fn ended(outcome: Outcome) -> Ended {
        Ended {
            outcome,
            text: "re:agent session faster-start reports: Half the time.".into(),
            reply: None,
        }
    }

    #[test]
    fn a_deleted_chat_takes_everything_its_jobs_kept_and_no_other_chats() {
        let (_dir, mut store) = store();
        let reply = |id: &str, chat: &str| {
            format!("INSERT INTO messages (id, chat_id, role, text, status, created_at_ms) VALUES ('{id}', '{chat}', 'assistant', '', 'pending', 1)")
        };
        for (chat, run) in [("a", "1"), ("b", "2")] {
            store
                .conn
                .execute_batch(&reply(&format!("reply-{chat}"), chat))
                .unwrap();
            let mut begun = begun(run);
            begun.run.session.session_id = format!("session-{chat}");
            let job = store.begin_job(chat, &begun, 1).unwrap();
            for sql in [
                "INSERT INTO job_history (job_id, at_ms, kind, text) VALUES (?1, 1, 'update', 'secret')",
                "INSERT INTO job_questions (job_id, id) VALUES (?1, 'q')",
                "INSERT INTO job_outbox (request_id, chat_id, job_id, text, state, at_ms)
                 SELECT 'sent-' || id, chat_id, id, 'secret', 'sent', 1 FROM jobs WHERE id = ?1",
                "INSERT INTO job_messages (request_id, source_job, text) VALUES ('said-' || ?1, ?1, 'secret')",
            ] {
                store.conn.execute(sql, [&job.id]).unwrap();
            }
        }
        // Each chat also passed something on to the other's job.
        for (chat, other) in [("a", "b"), ("b", "a")] {
            let job = store.jobs(other).unwrap().remove(0);
            store.point_to_job(chat, &job).unwrap().unwrap();
        }
        let count = |store: &Store, table: &str| -> i64 {
            let sql = format!("SELECT count(*) FROM {table}");
            store.conn.query_row(&sql, [], |r| r.get(0)).unwrap()
        };
        let tables = [
            "jobs",
            "job_runs",
            "job_history",
            "job_questions",
            "job_outbox",
            "job_messages",
            "messages",
        ];
        let before = tables.map(|table| count(&store, table));
        store.delete_chat("a").unwrap();
        let after = tables.map(|table| count(&store, table));
        assert_eq!(after.map(|left| left * 2), before);
        assert_eq!(
            count(&store, "job_pointers"),
            0,
            "both named the deleted chat"
        );
        store.delete_chat("b").unwrap();
        assert_eq!(tables.map(|table| count(&store, table)), [0; 7]);
    }

    #[test]
    fn timing_tracks_counts_reopens_slips_and_clears_on_wait_and_end() {
        let (dir, mut store) = store();
        let job = store.begin_job("a", &begun("1"), 1_000).unwrap();
        for (i, now) in [1_000, 1_500, 2_000].into_iter().enumerate() {
            let result = store
                .count_jobs("seat", "counting", Some((i as u32, 8)), false, now)
                .unwrap();
            assert!(result[0].left.is_none());
        }
        let result = store
            .count_jobs("seat", "counting", Some((2, 8)), true, 2_000)
            .unwrap();
        assert!(!result[0].left.as_ref().unwrap().slipped);
        let track: left::Track = store
            .conn
            .query_row(
                "SELECT time_track FROM jobs WHERE id = ?1",
                [&job.id],
                |r| json_column(r, 0).map(Option::unwrap),
            )
            .unwrap();
        let at = track.slips_at().unwrap();
        assert!(store.slipped_jobs(at - 1).unwrap().is_empty());
        drop(store);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        let changed = store.slipped_jobs(at).unwrap();
        assert_eq!(changed.len(), 1);
        assert!(changed[0].left.as_ref().unwrap().slipped);
        assert!(store.slipped_jobs(at + 1).unwrap().is_empty());
        drop(store);
        let mut store = Store::open(&dir.path().join("covalent.db")).unwrap();
        assert!(store.job(&job.id).unwrap().unwrap().left.unwrap().slipped);
        let ask = report(
            "job_ask",
            &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        store.job_report("seat", &ask).unwrap();
        let waiting = store
            .end_job_run(
                "a",
                &begun("1").run,
                Some(&ended(Outcome::Completed)),
                at + 10,
            )
            .unwrap()
            .unwrap();
        assert_eq!(waiting.state, "waiting");
        assert!(waiting.left.is_none());
        let resumed = store.begin_job("a", &begun("2"), at + 20).unwrap();
        assert!(resumed.left.is_none());
        let result = store
            .count_jobs("seat", "new count", Some((3, 8)), true, at + 30)
            .unwrap();
        assert!(result[0].left.is_none());
        store
            .count_jobs("seat", "new count", Some((5, 8)), true, at + 1_030)
            .unwrap();
        let stopped = store
            .end_job_run("a", &begun("2").run, None, at + 1_040)
            .unwrap()
            .unwrap();
        assert_eq!(stopped.state, "stopped");
        assert!(stopped.left.is_none());
    }

    #[test]
    fn outbox_prior_runs_migrate_existing_database_once() {
        let (dir, mut store) = store();
        let job = store.begin_job("a", &begun("old-run"), 1).unwrap();
        store
            .queue_message("message-old", "a", &job.id, "old pending", 2)
            .unwrap();
        assert!(store
            .pending_delivery("message-old")
            .unwrap()
            .unwrap()
            .prior_runs
            .is_empty());
        store
            .end_job_run(
                "a",
                &begun("old-run").run,
                Some(&ended(Outcome::Completed)),
                3,
            )
            .unwrap();
        store
            .conn
            .execute_batch("ALTER TABLE job_outbox DROP COLUMN prior_runs")
            .unwrap();
        drop(store);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        migrate(&store.conn).unwrap();
        assert!(store
            .pending_delivery("message-old")
            .unwrap()
            .unwrap()
            .prior_runs
            .is_empty());
        store
            .queue_message("message-new", "a", &job.id, "new pending", 4)
            .unwrap();
        assert_eq!(
            store
                .pending_delivery("message-new")
                .unwrap()
                .unwrap()
                .prior_runs,
            vec!["old-run"]
        );
    }

    #[test]
    fn timing_migration_adds_column_to_waiting_schema_once() {
        let (dir, store) = store();
        store
            .conn
            .execute_batch("ALTER TABLE jobs DROP COLUMN time_track")
            .unwrap();
        drop(store);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        migrate(&store.conn).unwrap();
        let columns: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('jobs') WHERE name = 'time_track'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(columns, 1);
    }

    #[test]
    fn shown_reports_replace_persist_and_refuse_atomically() {
        let (dir, mut store) = store();
        let first = store.begin_job("a", &begun("1"), 1).unwrap();
        let make_chart = |title: &str, value: i64| {
            report(
                "job_chart",
                &json!({
                    "title": title, "kind": "attempts", "unit": "ms", "goal": 200,
                    "points": [{"label": "start", "value": value, "outcome": "kept"}]
                }),
            )
            .unwrap()
        };
        let make_items = |title: &str, state: &str| {
            report(
                "job_items",
                &json!({
                    "title": title, "rows": [{"text": "item", "state": state}]
                }),
            )
            .unwrap()
        };
        let chart = make_chart("one", 420);
        assert_eq!(store.job_report("seat", &chart).unwrap().len(), 1);
        assert!(store.job_report("seat", &chart).unwrap().is_empty());
        for title in ["two", "three", "four"] {
            store.job_report("seat", &make_chart(title, 1)).unwrap();
        }
        let changed = store.job_report("seat", &make_chart("two", 100)).unwrap();
        assert_eq!(
            changed[0]
                .charts
                .iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>(),
            ["one", "two", "three", "four"]
        );
        assert_eq!(changed[0].charts[1].points[0].value, 100.0);
        let before = store.job(&first.id).unwrap().unwrap();
        let refused = store
            .job_report("seat", &make_chart("five", 1))
            .unwrap_err();
        assert!(
            matches!(refused, JobReportError::Refused(ref message) if message.contains("4 charts"))
        );
        assert_eq!(before, store.job(&first.id).unwrap().unwrap());
        assert!(report(
            "job_chart",
            &json!({"title":"bad", "kind":"attempts", "points":[{"label":"a", "value":1}]})
        )
        .is_err());
        assert!(report(
            "job_items",
            &json!({"title":"bad", "rows":[{"text":"a", "state":"maybe"}]})
        )
        .is_err());
        assert_eq!(before, store.job(&first.id).unwrap().unwrap());
        for title in ["one", "two", "three", "four"] {
            store
                .job_report("seat", &make_items(title, "doing"))
                .unwrap();
        }
        store
            .job_report("seat", &make_items("two", "done"))
            .unwrap();
        let before = store.job(&first.id).unwrap().unwrap();
        assert_eq!(before.items[1].rows[0].state, "done");
        assert!(matches!(
            store.job_report("seat", &make_items("five", "todo")),
            Err(JobReportError::Refused(_))
        ));
        assert_eq!(before, store.job(&first.id).unwrap().unwrap());
        // A refusal by the second working job must not partially update the first. A session has
        // only one job, so the second one is another session's that names the same seat.
        let mut another = begun("2");
        another.run.session.session_id = "another".into();
        let second = store.begin_job("b", &another, 2).unwrap();
        assert_ne!(second.id, first.id);
        let charts = serde_json::to_string(&before.charts).unwrap();
        store
            .conn
            .execute(
                "UPDATE jobs SET charts = ?2 WHERE id = ?1",
                params![second.id, charts],
            )
            .unwrap();
        store
            .conn
            .execute("UPDATE jobs SET charts = '[]' WHERE id = ?1", [&first.id])
            .unwrap();
        assert!(matches!(
            store.job_report("seat", &make_chart("five", 1)),
            Err(JobReportError::Refused(_))
        ));
        assert!(store.job(&first.id).unwrap().unwrap().charts.is_empty());
        drop(store);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        assert_eq!(
            store.job(&second.id).unwrap().unwrap().charts,
            before.charts
        );
        assert_eq!(store.job(&first.id).unwrap().unwrap().items, before.items);
    }

    #[test]
    fn old_schema_is_migrated_without_losing_runs_or_foreign_keys() {
        let (dir, store) = store();
        store
            .conn
            .pragma_update(None, "foreign_keys", false)
            .unwrap();
        store.conn.execute_batch("DROP TABLE job_history; DROP TABLE job_runs; DROP TABLE job_events; DROP TABLE jobs;
            CREATE TABLE jobs (id TEXT PRIMARY KEY NOT NULL, chat_id TEXT NOT NULL REFERENCES chats(id), message_id TEXT REFERENCES messages(id), seat TEXT NOT NULL, session_id TEXT NOT NULL, backend TEXT NOT NULL, name TEXT NOT NULL, repo TEXT NOT NULL, title TEXT NOT NULL, state TEXT NOT NULL CHECK (state IN ('working','finished','failed','stopped','lost')), doing TEXT, done INTEGER, total INTEGER, action TEXT, result TEXT, evidence TEXT, note TEXT, git TEXT, notice_id TEXT REFERENCES messages(id), started_at_ms INTEGER NOT NULL, ended_at_ms INTEGER);
            CREATE INDEX jobs_by_chat ON jobs(chat_id);
            CREATE UNIQUE INDEX jobs_working ON jobs(chat_id, seat) WHERE state = 'working';
            CREATE TABLE job_runs (job_id TEXT NOT NULL REFERENCES jobs(id), run_id TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'working', PRIMARY KEY(job_id, run_id));
            INSERT INTO jobs (id,chat_id,seat,session_id,backend,name,repo,title,state,started_at_ms) VALUES ('old','a','seat','s','re:agent','name','repo','title','working',1);
            INSERT INTO job_runs (job_id,run_id) VALUES ('old','run');").unwrap();
        drop(store);
        let mut store = Store::open(&dir.path().join("covalent.db")).unwrap();
        assert_eq!(store.job("old").unwrap().unwrap().title, "title");
        assert_eq!(store.working_job_runs().unwrap().len(), 1);
        let run = begun("run").run;
        assert_eq!(
            store
                .end_job_run("a", &run, Some(&ended(Outcome::Completed)), 4)
                .unwrap()
                .unwrap()
                .state,
            "finished"
        );
        let problems: i64 = store
            .conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(problems, 0);
        migrate(&store.conn).unwrap();
        assert_eq!(store.job("old").unwrap().unwrap().state, "finished");
    }

    #[test]
    fn ask_preserves_unicode_and_refuses_overlong_fields_without_changing_the_job() {
        let (_dir, mut store) = store();
        let job = store.begin_job("a", &begun("long-ask"), 1).unwrap();
        let question = "界".repeat(2000);
        let prefix = "é".repeat(299);
        let a = format!("{prefix}A");
        let b = format!("{prefix}B");
        let cost = "🌱".repeat(300);
        let args = json!({"question":format!(" {question} "), "options":[
            {"label":format!(" {a} "), "cost":format!(" {cost} ")},
            {"label":b, "cost":" \t "}
        ]});
        let ask = report(ASK, &args).unwrap();
        let saved = store.job_report("seat", &ask).unwrap().remove(0);
        let q = saved.question.as_ref().unwrap();
        assert_eq!(q.text, question);
        assert_eq!(q.options[0].label, a);
        assert_eq!(q.options[1].label, b);
        assert_eq!(q.options[0].cost.as_deref(), Some(cost.as_str()));
        assert_eq!(q.options[1].cost, None);
        let bad = [
            (
                json!({"question":"界".repeat(2001), "options":[{"label":"A"},{"label":"B"}]}),
                "question",
                "2000",
            ),
            (
                json!({"question":"?", "options":[{"label":"é".repeat(301)},{"label":"B"}]}),
                "label",
                "300",
            ),
            (
                json!({"question":"?", "options":[{"label":"A", "cost":"🌱".repeat(301)},{"label":"B"}]}),
                "cost",
                "300",
            ),
        ];
        for (args, field, limit) in bad {
            let error = report(ASK, &args).unwrap_err();
            assert!(error.contains(field) && error.contains(limit), "{error}");
            assert_eq!(store.job(&job.id).unwrap().unwrap(), saved);
        }
        let duplicate =
            json!({"question":"?", "options":[{"label":" ÉCLAIR "},{"label":"éclair"}]});
        assert!(report(ASK, &duplicate).unwrap_err().contains("different"));

        // The original question and selected label reach the session together, uncut.
        assert!(store.answer_question(&job.id, &q.id, &a, 2).unwrap());
        let pending = store
            .pending_delivery(&format!("answer-{}", q.id))
            .unwrap()
            .unwrap();
        assert_eq!(
            pending.text,
            format!("[Question reference: answer-{}]\n\nThe user answered your question.\nQuestion: {question}\nAnswer: {a}", q.id)
        );
    }

    #[test]
    fn ended_history_uses_owner_facing_note_not_a_failed_result() {
        for (outcome, state, note, expected) in [
            (
                Outcome::Failed,
                "failed",
                "ended with provider_error: provider returned HTTP 400: invalid request",
                "Provider returned HTTP 400: invalid request",
            ),
            (
                Outcome::Unknown,
                "lost",
                "ended with session_lost: connection disappeared",
                "Connection disappeared",
            ),
            (
                Outcome::Completed,
                "finished",
                "ended with done: all checks passed",
                "All checks passed",
            ),
        ] {
            let (_dir, mut store) = store();
            store.begin_job("a", &begun("1"), 1).unwrap();
            if state != "finished" {
                let finish =
                    report("job_finish", &json!({"result":"An unverified success"})).unwrap();
                store.job_report("seat", &finish).unwrap();
            }
            let ended = Ended {
                outcome,
                text: format!("re:agent session faster-start {note}"),
                reply: None,
            };
            let job = store
                .end_job_run("a", &begun("1").run, Some(&ended), 2)
                .unwrap()
                .unwrap();
            assert_eq!(job.state, state);
            assert_eq!(job.note.as_deref(), Some(note));
            let history = store.history(&job.id).unwrap();
            assert_eq!(
                (
                    history.last().unwrap().kind.as_str(),
                    history.last().unwrap().text.as_str()
                ),
                ("ended", expected)
            );
            let mut no_note = job.clone();
            no_note.note = None;
            let fallback = match state {
                "failed" => "Failed",
                "lost" => "Lost track of it",
                _ => "Finished",
            };
            assert_eq!(ending_text(&no_note), fallback);
            no_note.state = "stopped".into();
            no_note.result = None;
            assert_eq!(ending_text(&no_note), "Stopped");
        }
    }

    #[test]
    fn pending_answer_keeps_completed_job_and_is_removed_on_stop() {
        let (_dir, mut store) = store();
        let job = store.begin_job("a", &begun("pending"), 10).unwrap();
        let ask = report(
            "job_ask",
            &json!({"question":"Choose?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        let q = store
            .job_report("seat", &ask)
            .unwrap()
            .remove(0)
            .question
            .unwrap();
        assert!(store.answer_question(&job.id, &q.id, "A", 11).unwrap());
        let pending = store
            .pending_delivery(&format!("answer-{}", q.id))
            .unwrap()
            .unwrap();
        assert_eq!(
            pending.text,
            format!("[Question reference: answer-{}]\n\nThe user answered your question.\nQuestion: Choose?\nAnswer: A", q.id)
        );
        let job = store
            .end_job_run(
                "a",
                &begun("pending").run,
                Some(&ended(Outcome::Completed)),
                12,
            )
            .unwrap()
            .unwrap();
        assert_eq!(job.state, "waiting");
        assert_eq!(job.ended_at_ms, None);
        let job = store.stop_waiting_job(&job.id, 13).unwrap().unwrap();
        assert_eq!(job.question.unwrap().state, "withdrawn");
        assert!(store.pending_deliveries().unwrap().is_empty());
    }

    #[test]
    fn questions_wait_replace_withdraw_answer_and_history() {
        let (dir, mut store) = store();
        let job = store.begin_job("a", &begun("1"), 10).unwrap();
        // More asked from another chat is the same job's, which asks its question once.
        let also = store.begin_job("b", &begun("2"), 11).unwrap();
        assert_eq!((&also.id, also.chat_id.as_str()), (&job.id, "a"));
        for bad in [
            json!({}),
            json!({"question":"?", "options":[{"label":"a"}]}),
            json!({"question":"?", "options":[{"label":"a"},{"label":"A"}]}),
            json!({"question":" ", "options":[{"label":"a"},{"label":"b"}]}),
            json!({"question":"?", "options":[{"label":"a","cost":3},{"label":"b"}]}),
        ] {
            assert!(report("job_ask", &bad).is_err());
        }
        let ask = report(
            "job_ask",
            &json!({"question":"Which?", "options":[{"label":"A", "cost":"more"},{"label":"B"}]}),
        )
        .unwrap();
        let first = store.job_report("seat", &ask).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, job.id);
        assert!(store.jobs("b").unwrap().is_empty());
        let q1 = first[0].question.as_ref().unwrap();
        let q2 = store
            .job_report("seat", &ask)
            .unwrap()
            .remove(0)
            .question
            .unwrap();
        assert_ne!(q1.id, q2.id);
        assert!(!store.answer_question(&job.id, &q1.id, "A", 12).unwrap());
        let done = ended(Outcome::Completed);
        let working = store
            .end_job_run("a", &begun("1").run, Some(&done), 19)
            .unwrap()
            .unwrap();
        assert_eq!(working.state, "working");
        let waiting = store
            .end_job_run("a", &begun("2").run, Some(&done), 20)
            .unwrap()
            .unwrap();
        assert_eq!(
            (waiting.state.as_str(), waiting.ended_at_ms),
            ("waiting", None)
        );
        assert_eq!(store.unchecked_jobs().unwrap().len(), 0);
        assert!(store.answer_question(&job.id, &q2.id, "A", 21).unwrap());
        assert!(!store.answer_question(&job.id, &q2.id, "B", 22).unwrap());
        assert!(store.reopen_question(&job.id, &q2.id).unwrap());
        assert!(store.answer_question(&job.id, &q2.id, "B", 23).unwrap());
        let resumed = store.begin_job("a", &begun("3"), 24).unwrap();
        assert_eq!(resumed.id, job.id);
        assert_eq!(resumed.state, "working");
        assert_eq!(resumed.question.unwrap().answer.as_deref(), Some("B"));
        store
            .delivery_sent(&format!("answer-{}", q2.id), None, 24)
            .unwrap();
        let ended = store
            .end_job_run("a", &begun("3").run, Some(&done), 25)
            .unwrap()
            .unwrap();
        assert_eq!(ended.state, "finished");
        store.add_history(&job.id, "ended", "duplicate", 1).unwrap();
        store.add_history(&job.id, "ended", "duplicate", 1).unwrap();
        let history = store.history(&job.id).unwrap();
        assert_eq!(history.iter().filter(|h| h.text == "duplicate").count(), 1);
        assert!(history.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
        drop(store);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        assert_eq!(history, store.history(&job.id).unwrap());
    }

    #[test]
    fn open_question_is_withdrawn_when_waiting_is_stopped_or_turn_fails() {
        for mode in ["stop", "fail", "lost"] {
            let (_dir, mut store) = store();
            let job = store.begin_job("a", &begun("1"), 1).unwrap();
            let ask = report(
                "job_ask",
                &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
            )
            .unwrap();
            store.job_report("seat", &ask).unwrap();
            let end = match mode {
                "fail" => ended(Outcome::Failed),
                "lost" => ended(Outcome::Unknown),
                _ => ended(Outcome::Completed),
            };
            let mut result = store
                .end_job_run("a", &begun("1").run, Some(&end), 2)
                .unwrap()
                .unwrap();
            if mode == "stop" {
                assert_eq!(result.state, "waiting");
                result = store.stop_waiting_job(&job.id, 3).unwrap().unwrap();
            }
            assert_eq!(result.question.unwrap().state, "withdrawn");
            assert!(result.ended_at_ms.is_some());
            assert_eq!(
                store.history(&job.id).unwrap().last().unwrap().kind,
                "ended"
            );
        }
    }

    #[test]
    fn pending_steering_does_not_keep_a_finished_job_open() {
        let (_dir, mut store) = store();
        let first = store.begin_job("a", &begun("1"), 10).unwrap();
        store
            .queue_message("message-one", "a", &first.id, "please check", 11)
            .unwrap();
        let done = ended(Outcome::Completed);
        let finished = store
            .end_job_run("a", &begun("1").run, Some(&done), 12)
            .unwrap()
            .unwrap();
        assert_eq!(finished.state, "finished");
        let next = store.begin_job("a", &begun("2"), 13).unwrap();
        assert_eq!(first.id, next.id);
        store
            .delivery_sent("message-one", Some(&next.id), 14)
            .unwrap();
        assert_eq!(
            store
                .history(&next.id)
                .unwrap()
                .iter()
                .filter(|h| h.kind == "message" && h.text == "please check")
                .count(),
            1
        );
    }

    #[test]
    fn a_job_spans_all_the_turns_its_session_gets_from_the_chat() {
        let (_dir, mut store) = store();
        let first = store.begin_job("a", &begun("1"), 10).unwrap();
        assert_eq!(first.title, "Make a cold start faster");
        assert_eq!(store.begin_job("a", &begun("1"), 11).unwrap(), first);
        assert_eq!(store.begin_job("a", &begun("2"), 12).unwrap().id, first.id);
        // Another chat's message to the same session goes on in the same job, in the chat it
        // began in. Another session's work is a job of its own.
        let same = store.begin_job("b", &begun("5"), 13).unwrap();
        assert_eq!((&same.id, same.chat_id.as_str()), (&first.id, "a"));
        assert!(store.jobs("b").unwrap().is_empty());
        let mut elsewhere = begun("3");
        elsewhere.run.session.session_id = "other".into();
        let other = store.begin_job("b", &elsewhere, 13).unwrap();
        assert_ne!(other.id, first.id);

        let run = |id: &str| begun(id).run;
        let done = ended(Outcome::Completed);
        for turn in ["1", "5"] {
            let job = store.end_job_run("a", &run(turn), Some(&done), 20).unwrap();
            assert_eq!(job.unwrap().state, "working");
        }
        let job = store.end_job_run("a", &run("2"), Some(&done), 21).unwrap();
        let job = job.unwrap();
        assert_eq!(
            (job.state.as_str(), job.ended_at_ms),
            ("finished", Some(21))
        );
        assert_eq!(job.note.as_deref(), Some("Half the time."));
        assert_eq!(store.end_job_run("a", &run("2"), None, 22).unwrap(), None);
        // A turn heard of again after its job ended does not start another.
        assert_eq!(store.begin_job("a", &begun("2"), 23).unwrap(), job);

        // Work asked for after it ended is its next step: the same card, under the same title.
        let mut more = begun("4");
        more.title = "Open a pull request".into();
        let next = store.begin_job("a", &more, 30).unwrap();
        assert_eq!((&next.id, &next.title), (&first.id, &first.title));
        assert_eq!(
            (next.state.as_str(), next.started_at_ms, next.since_ms),
            ("working", 10, 30)
        );
        assert_eq!(next.step.as_deref(), Some("Open a pull request"));
        assert_eq!(next.earlier.len(), 1);
        assert_eq!(next.earlier[0].ask, first.title);
        assert_eq!(next.earlier[0].outcome.as_deref(), Some("Half the time."));
        assert_eq!((next.note.as_ref(), next.ended_at_ms), (None, None));
        assert_eq!(store.jobs("a").unwrap(), [next]);
        let left: Vec<_> = store.working_job_runs().unwrap();
        assert_eq!(
            left.iter().map(|w| &w.begun.run.run_id).collect::<Vec<_>>(),
            ["3", "4"]
        );
    }

    #[test]
    fn a_turn_lost_in_an_earlier_step_does_not_color_later_ones() {
        let (_dir, mut store) = store();
        for (run, outcome, state) in [
            ("1", Outcome::Unknown, "lost"),
            ("2", Outcome::Completed, "finished"),
        ] {
            store.begin_job("a", &begun(run), 1).unwrap();
            let job = store.end_job_run("a", &begun(run).run, Some(&ended(outcome)), 2);
            assert_eq!(job.unwrap().unwrap().state, state);
        }
    }

    #[test]
    fn a_card_closes_with_its_pull_request_or_when_dismissed_and_more_work_reopens_it() {
        let (_dir, mut store) = store();
        let id = store.begin_job("a", &begun("1"), 1).unwrap().id;
        let pull = |number: i64, state: &str| json!({"url": format!("u{number}"), "number": number, "state": state, "status": "x", "running": 0});
        // Merged while the session still works: the card stays until the work ends.
        let job = store.set_job_pull(&id, &pull(1, "OPEN"), None, 2).unwrap();
        assert_eq!(job.unwrap().closed_at_ms, None);
        assert!(store
            .dismiss_job(&id, 3)
            .unwrap()
            .unwrap()
            .closed_at_ms
            .is_none());
        let job = store.set_job_pull(&id, &pull(1, "MERGED"), Some("u1"), 3);
        assert_eq!(job.unwrap().unwrap().closed_at_ms, None);
        let done = ended(Outcome::Completed);
        store
            .end_job_run("a", &begun("1").run, Some(&done), 4)
            .unwrap();
        let job = store
            .set_job_pull(&id, &pull(1, "MERGED"), None, 5)
            .unwrap();
        assert_eq!(job.unwrap().closed_at_ms, Some(5));
        assert!(store
            .set_job_pull(&id, &pull(1, "MERGED"), None, 6)
            .unwrap()
            .is_none());

        let job = store.begin_job("a", &begun("2"), 7).unwrap();
        assert_eq!(
            (job.closed_at_ms, job.pull),
            (None, Some(pull(1, "MERGED")))
        );
        store
            .end_job_run("a", &begun("2").run, Some(&done), 8)
            .unwrap();
        store.set_job_pull(&id, &pull(2, "OPEN"), None, 9).unwrap();
        // A late answer about the first pull request does not replace the second.
        assert!(store
            .set_job_pull(&id, &pull(1, "OPEN"), Some("u1"), 9)
            .unwrap()
            .is_none());
        let followed = store.followed_pulls(10).unwrap();
        assert_eq!(followed.len(), 1);
        assert_eq!(
            (followed[0].url.as_deref(), followed[0].working),
            (Some("u2"), false)
        );
        assert_eq!(
            store.dismiss_job(&id, 11).unwrap().unwrap().closed_at_ms,
            Some(11)
        );
    }

    #[test]
    fn jobs_an_older_version_split_become_one_card() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        for chat in ["a", "b"] {
            store.create_chat(chat, "m", "low", None, 1).unwrap();
        }
        let done = ended(Outcome::Completed);
        // Put them in chats of their own sessions, then make them one session's as they were.
        let mut ids = Vec::new();
        for (n, title) in ["Check the token", "Open a PR", "Watch the PR"]
            .iter()
            .enumerate()
        {
            let mut turn = begun(&n.to_string());
            turn.title = (*title).into();
            turn.run.session.session_id = format!("s{n}");
            let at = n as i64 * 10;
            ids.push(store.begin_job("a", &turn, at + 1).unwrap().id);
            store
                .end_job_run("a", &turn.run, Some(&done), at + 2)
                .unwrap();
        }
        let mut other = begun("other");
        other.run.session.session_id = "alone".into();
        store.begin_job("b", &other, 5).unwrap();
        store.end_job_run("b", &other.run, Some(&done), 6).unwrap();
        store
            .conn
            .execute_batch(
                "UPDATE jobs SET session_id = 's' WHERE chat_id = 'a';
                 UPDATE jobs SET charts = '[{\"title\":\"T\",\"kind\":\"compare\",\"unit\":null,\"goal\":null,\"points\":[]}]' WHERE title = 'Check the token';
                 UPDATE jobs SET git = '{\"pull_request\":{\"url\":\"u\",\"number\":355,\"state\":\"OPEN\"}}' WHERE title = 'Watch the PR';
                 ALTER TABLE jobs DROP COLUMN pull; ALTER TABLE jobs DROP COLUMN closed_at_ms;",
            )
            .unwrap();
        drop(store);
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let jobs = store.jobs("a").unwrap();
            assert_eq!(jobs.len(), 1);
            let job = &jobs[0];
            assert_eq!((&job.id, job.title.as_str()), (&ids[2], "Check the token"));
            assert_eq!(job.step.as_deref(), Some("Watch the PR"));
            let earlier: Vec<_> = job.earlier.iter().map(|s| s.ask.as_str()).collect();
            assert_eq!(earlier, ["Check the token", "Open a PR"]);
            assert_eq!((job.started_at_ms, job.since_ms), (1, 21));
            assert_eq!(job.charts.len(), 1);
            assert_eq!(job.pull.as_ref().unwrap()["number"], 355);
            assert_eq!(job.closed_at_ms, None);
            assert_eq!(store.jobs("b").unwrap()[0].closed_at_ms, Some(6));
        }
    }

    /// Reply stores a finished reply of a chat, or one still being written.
    fn reply(store: &Store, id: &str, chat: &str, status: &str) {
        store
            .conn
            .execute(
                "INSERT INTO messages (id, chat_id, role, text, status, created_at_ms) VALUES (?1, ?2, 'assistant', '', ?3, 1)",
                [id, chat, status],
            )
            .unwrap();
    }

    #[test]
    fn a_reply_points_once_to_what_it_passed_on_to_another_chats_job() {
        let (_dir, mut store) = store();
        reply(&store, "first", "a", "pending");
        let job = store.begin_job("a", &begun("1"), 1).unwrap();
        assert_eq!(job.message_id.as_deref(), Some("first"));
        assert!(store.point_to_job("a", &job).unwrap().is_none(), "its own");
        assert!(store.point_to_job("b", &job).unwrap().is_none(), "no reply");

        reply(&store, "other", "b", "pending");
        let job = store.begin_job("b", &begun("2"), 2).unwrap();
        // The card stays where it was.
        assert_eq!(job.message_id.as_deref(), Some("first"));
        let pointer = store.point_to_job("b", &job).unwrap().unwrap();
        store.point_to_job("b", &job).unwrap();
        let expected = Pointer {
            message_id: "other".into(),
            job_id: job.id.clone(),
            title: job.title.clone(),
        };
        assert_eq!(pointer, expected);
        assert_eq!(store.pointers("b").unwrap(), [expected]);
        assert!(store.pointers("a").unwrap().is_empty());
        assert_eq!(store.reached_jobs("b").unwrap()[0].id, job.id);

        // Words in the turn it is in are a step too, whoever says them.
        let asked = store.job_asked("b", "2", "Say why", 3).unwrap().unwrap();
        assert_eq!(asked.step.as_deref(), Some("Say why"));
        assert_eq!((asked.id, asked.chat_id.as_str()), (job.id, "a"));

        // An archived chat's card stays in the overview for the chat that gave it more to do.
        let archive = |chat: &str| {
            let sql = "UPDATE chats SET archived_at_ms = 5 WHERE id = ?1";
            store.conn.execute(sql, [chat]).unwrap();
            store.all_jobs().unwrap().len()
        };
        assert_eq!(archive("a"), 1);
        assert_eq!(archive("b"), 0);
    }

    #[test]
    fn cards_a_session_had_in_several_chats_become_one_in_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        for chat in ["a", "b", "c"] {
            store.create_chat(chat, "m", "low", None, 1).unwrap();
            reply(&store, &format!("reply-{chat}"), chat, "pending");
        }
        let done = ended(Outcome::Completed);
        let pull = json!({"url": "u", "number": 7, "state": "OPEN", "status": "running"});
        let mut ids = Vec::new();
        for (n, (chat, title)) in [("a", "Fix it"), ("b", "Open a PR"), ("c", "Say why")]
            .into_iter()
            .enumerate()
        {
            let mut turn = begun(&n.to_string());
            turn.title = title.into();
            turn.run.session.session_id = format!("s{n}");
            let at = n as i64 * 10;
            ids.push(store.begin_job(chat, &turn, at + 1).unwrap().id);
            store
                .end_job_run(chat, &turn.run, Some(&done), at + 2)
                .unwrap();
        }
        store.set_job_pull(&ids[1], &pull, None, 13).unwrap();
        // The first was worked on last, and its turn is still going.
        let mut turn = begun("9");
        turn.title = "Fix the lint".into();
        turn.run.session.session_id = "s0".into();
        store.begin_job("a", &turn, 30).unwrap();
        store
            .conn
            .execute_batch("UPDATE jobs SET session_id = 's'")
            .unwrap();
        drop(store);

        let mut before = None;
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let [job] = &store.jobs("a").unwrap()[..] else {
                panic!("expected one card");
            };
            assert!(store.jobs("b").unwrap().is_empty() && store.jobs("c").unwrap().is_empty());
            assert_eq!((&job.id, job.title.as_str()), (&ids[0], "Fix it"));
            assert_eq!(
                (job.state.as_str(), job.step.as_deref()),
                ("working", Some("Fix the lint"))
            );
            let earlier: Vec<_> = job.earlier.iter().map(|s| s.ask.as_str()).collect();
            assert_eq!(earlier, ["Fix it", "Open a PR", "Say why"]);
            assert!(job.earlier.iter().all(|step| step.outcome.is_some()));
            assert_eq!(job.message_id.as_deref(), Some("reply-a"));
            assert_eq!(job.pull.as_ref(), Some(&pull));
            // The replies that had a card of their own lead to the one there is.
            for chat in ["b", "c"] {
                let [pointer] = &store.pointers(chat).unwrap()[..] else {
                    panic!("expected one pointer");
                };
                assert_eq!(pointer.message_id, format!("reply-{chat}"));
                assert_eq!(pointer.job_id, job.id);
            }
            let (_, _, history) = store.job_detail(&job.id).unwrap().unwrap();
            let history: Vec<_> = history
                .iter()
                .map(|row| (row.at_ms, row.kind.clone(), row.text.clone()))
                .collect();
            assert_eq!(history.iter().filter(|row| row.1 == "started").count(), 1);
            assert_eq!(*before.get_or_insert(history.clone()), history);
        }

        // The turn it is in ends the one card.
        let mut store = Store::open(&path).unwrap();
        turn.run.session.session_id = "s".into();
        let job = store.end_job_run("a", &turn.run, Some(&done), 40).unwrap();
        assert_eq!(job.unwrap().state, "finished");
    }

    #[test]
    fn a_question_still_open_in_another_chats_card_keeps_the_one_card_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        let done = ended(Outcome::Completed);
        let mut ids = Vec::new();
        for (n, chat) in ["a", "b"].into_iter().enumerate() {
            store.create_chat(chat, "m", "low", None, 1).unwrap();
            let mut turn = begun(&n.to_string());
            turn.run.session.session_id = format!("s{n}");
            turn.run.session.instance_id = format!("seat{n}");
            ids.push(store.begin_job(chat, &turn, n as i64 * 10 + 1).unwrap().id);
            if n == 0 {
                let ask = json!({"question":"Which?","options":[{"label":"One"},{"label":"Two"}]});
                let ask = report("job_ask", &ask).unwrap();
                store.job_report("seat0", &ask).unwrap();
            }
            store
                .end_job_run(chat, &turn.run, Some(&done), n as i64 * 10 + 3)
                .unwrap();
        }
        store
            .conn
            .execute_batch("UPDATE jobs SET session_id = 's', seat = 'seat'")
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let jobs = store.jobs("a").unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(
            (jobs[0].state.as_str(), jobs[0].ended_at_ms),
            ("waiting", None)
        );
        assert_eq!(jobs[0].question.as_ref().unwrap().state, "open");
    }

    #[test]
    fn a_job_ends_as_its_last_turn_did_unless_its_session_was_lost() {
        for (ends, state) in [
            (
                vec![Some(Outcome::Failed), Some(Outcome::Completed)],
                "finished",
            ),
            (
                vec![Some(Outcome::Completed), Some(Outcome::Failed)],
                "failed",
            ),
            (vec![None, None], "stopped"),
            (vec![Some(Outcome::Unknown), None], "lost"),
        ] {
            let (_dir, mut store) = store();
            for (n, _) in ends.iter().enumerate() {
                store.begin_job("a", &begun(&n.to_string()), 1).unwrap();
            }
            for (n, outcome) in ends.into_iter().enumerate() {
                let run = begun(&n.to_string()).run;
                store
                    .end_job_run("a", &run, outcome.map(ended).as_ref(), 2)
                    .unwrap();
            }
            assert_eq!(store.jobs("a").unwrap()[0].state, state);
        }
    }

    #[test]
    fn reports_and_actions_reach_only_working_jobs() {
        let (_dir, mut store) = store();
        store.begin_job("a", &begun("1"), 1).unwrap();
        let update = report(
            "job_update",
            &json!({"doing":" Timing\nstarts ","done":2,"total":5}),
        );
        let jobs = store.job_report("seat", &update.unwrap()).unwrap();
        assert_eq!(jobs[0].doing.as_deref(), Some("Timing starts"));
        assert_eq!((jobs[0].done, jobs[0].total), (Some(2), Some(5)));
        assert_eq!(store.set_job_action("1", "Editing a.rs").unwrap().len(), 1);
        assert!(store
            .set_job_action("1", "Editing a.rs")
            .unwrap()
            .is_empty());
        let finish = report("job_finish", &json!({"result":"Twice as fast"})).unwrap();
        assert_eq!(
            store.job_report("seat", &finish).unwrap()[0]
                .result
                .as_deref(),
            Some("Twice as fast")
        );
        // More work asked for meanwhile takes back what it said it finished.
        assert_eq!(store.begin_job("a", &begun("2"), 2).unwrap().result, None);
        for run in ["1", "2"] {
            store.end_job_run("a", &begun(run).run, None, 3).unwrap();
        }
        assert!(store.job_report("seat", &finish).unwrap().is_empty());
        assert!(store
            .set_job_action("1", "Reading b.rs")
            .unwrap()
            .is_empty());

        for (name, args) in [
            ("job_update", json!({"doing":" "})),
            ("job_finish", json!({})),
            ("other", json!({})),
        ] {
            assert!(report(name, &args).is_err());
        }
        for count in [
            json!({"doing":"x","done":3}),
            json!({"doing":"x","done":3,"total":2}),
        ] {
            let Report::Update { count, .. } = report("job_update", &count).unwrap() else {
                panic!("not an update");
            };
            assert_eq!(count, None);
        }
    }

    #[test]
    fn actions_are_said_in_words_for_both_agents() {
        for (name, args, said) in [
            (
                "exec",
                r#"{"argv":["/bin/sh","-c","cargo test\necho x"]}"#,
                "Running cargo test",
            ),
            ("exec", r#"{"argv":["git","status"]}"#, "Running git status"),
            (
                "exec",
                r#"{"argv":["sh","-eu","-c","python3 bench.py"]}"#,
                "Running python3 bench.py",
            ),
            (
                "exec",
                r#"{"argv":["env","SEED=1","python3","-c","print(1)"]}"#,
                "Running python3 -c print(1)",
            ),
            ("Bash", r#"{"command":"ls\nls"}"#, "Running ls"),
            (
                "Bash",
                r#"{"command":"x","description":"Run the tests"}"#,
                "Run the tests",
            ),
            (
                "Edit",
                r#"{"file_path":"/a/b/store.rs"}"#,
                "Editing store.rs",
            ),
            ("read_file", r#"{"path":"src/ma"#, "Reading files"),
            ("Grep", "{}", "Looking through the code"),
        ] {
            assert_eq!(action(name, args).as_deref(), Some(said));
        }
        assert_eq!(action("job_update", "{}"), None);
        assert_eq!(action("mcp__reactor__job_finish", "{}"), None);
    }
}
