//! A job is one piece of work a chat gave a coding session. The chat shows it as a card under
//! the reply that started it, drawn from the record kept here, so nothing depends on the chat's
//! model checking in. reactor's events say what happened; the session's own reports, through
//! the tools below, say what it means.

use crate::coding::{Begun, Ended, Outcome, BACKEND, CLAUDE_CODE};
use crate::store::Store;
use reagent::session_api::{HostTool, HostToolOutcome, RunRef, SessionRef};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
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
        state TEXT NOT NULL CHECK (state IN ('working','finished','failed','stopped','lost')),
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
        ended_at_ms INTEGER
    );
    CREATE INDEX IF NOT EXISTS jobs_by_chat ON jobs(chat_id);
    CREATE UNIQUE INDEX IF NOT EXISTS jobs_working ON jobs(chat_id, seat) WHERE state = 'working';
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
    );";

/// Job is one card. A job goes on over the turns its chat adds while it works; work asked for
/// after it ended is a new job, so an ended card stays a true record.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Job {
    pub id: String,
    pub chat_id: String,
    /// message_id is the reply that started the work, which the card sits under.
    pub message_id: Option<String>,
    pub session_id: String,
    pub backend: String,
    /// name is the session's, and its branch's.
    pub name: String,
    pub repo: String,
    /// title says what the user asked for.
    pub title: String,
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
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
}

const JOB: &str = "SELECT id, chat_id, message_id, session_id, backend, name, repo, title, state,
    doing, done, total, action, result, evidence, note, git, notice_id,
    EXISTS (SELECT 1 FROM coding_replies r WHERE r.notice_id = jobs.notice_id),
    started_at_ms, ended_at_ms FROM jobs";

fn job(row: &Row) -> rusqlite::Result<Job> {
    let git: Option<String> = row.get(16)?;
    Ok(Job {
        id: row.get(0)?,
        chat_id: row.get(1)?,
        message_id: row.get(2)?,
        session_id: row.get(3)?,
        backend: row.get(4)?,
        name: row.get(5)?,
        repo: row.get(6)?,
        title: row.get(7)?,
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
        started_at_ms: row.get(19)?,
        ended_at_ms: row.get(20)?,
    })
}

fn by_id(conn: &Connection, id: &str) -> rusqlite::Result<Option<Job>> {
    conn.query_row(&format!("{JOB} WHERE id = ?1"), [id], job)
        .optional()
}

/// Working is a turn of a job that has not ended.
pub(crate) struct Working {
    pub chat_id: String,
    pub begun: Begun,
}

impl Store {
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

    /// Begin_job records a turn a chat's tool call started: in the job that chat has working in
    /// the session, else in a new one. A turn already recorded changes nothing.
    pub fn begin_job(&mut self, chat_id: &str, begun: &Begun, now: i64) -> rusqlite::Result<Job> {
        let tx = self.conn.transaction()?;
        let session = &begun.run.session;
        let known: Option<String> = tx
            .query_row(
                "SELECT j.id FROM jobs j LEFT JOIN job_runs r ON r.job_id = j.id AND r.run_id = ?3
                 WHERE j.chat_id = ?1 AND j.seat = ?2 AND (j.state = 'working' OR r.run_id IS NOT NULL)
                 ORDER BY r.run_id IS NULL",
                params![chat_id, session.instance_id, begun.run.run_id],
                |row| row.get(0),
            )
            .optional()?;
        let id = match known {
            Some(id) => id,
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
                id
            }
        };
        let added = tx.execute(
            "INSERT OR IGNORE INTO job_runs (job_id, run_id) VALUES (?1, ?2)",
            params![id, begun.run.run_id],
        )?;
        if added > 0 {
            // What the session said it finished was the turn before this one.
            tx.execute(
                "UPDATE jobs SET result = NULL, evidence = NULL WHERE id = ?1",
                [&id],
            )?;
        }
        let job = by_id(&tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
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
        let job = by_id(&tx, &id)?;
        tx.commit()?;
        Ok(job)
    }

    /// Set_job_git keeps what git said about an ended job's worktree.
    pub fn set_job_git(&self, id: &str, git: &Value) -> rusqlite::Result<Option<Job>> {
        self.conn.execute(
            "UPDATE jobs SET git = ?2 WHERE id = ?1 AND state != 'working'",
            params![id, git.to_string()],
        )?;
        by_id(&self.conn, id)
    }

    /// Working_job_runs lists the turns no end is recorded for, in the order they were given.
    /// Unchecked_jobs are those whose branch was not read when they ended, because Covalent
    /// went away first, as `(id, session_id)`. Only a session's latest job can still be read:
    /// its branch may have moved on from the others.
    pub(crate) fn unchecked_jobs(&self) -> rusqlite::Result<Vec<(String, String)>> {
        let mut rows = self.conn.prepare(
            "SELECT id, session_id FROM jobs j WHERE git IS NULL AND state != 'working'
             AND NOT EXISTS (SELECT 1 FROM jobs l WHERE l.session_id = j.session_id AND l.rowid > j.rowid)",
        )?;
        let unchecked = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        unchecked.collect()
    }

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
    pub fn job_report(&self, seat: &str, report: &Report) -> rusqlite::Result<Vec<Job>> {
        match report {
            Report::Update { doing, count } => {
                let (done, total) = count.unzip();
                self.update_jobs(
                    "UPDATE jobs SET doing = ?2, done = ?3, total = ?4
                     WHERE seat = ?1 AND state = 'working' RETURNING id",
                    params![seat, doing, done, total],
                )
            }
            Report::Finish { result, evidence } => self.update_jobs(
                "UPDATE jobs SET result = ?2, evidence = ?3
                 WHERE seat = ?1 AND state = 'working' RETURNING id",
                params![seat, result, evidence],
            ),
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

/// Report is what a session says of its own work.
#[derive(Debug, PartialEq)]
pub enum Report {
    Update {
        doing: String,
        /// count is how many of how many are done.
        count: Option<(u32, u32)>,
    },
    Finish {
        result: String,
        evidence: Option<String>,
    },
}

const UPDATE: &str = "job_update";
const FINISH: &str = "job_finish";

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
        tool(
            UPDATE,
            "Update the card the user is watching. Call it as you start, and when you move to a different step; not on a timer or for every command. When you repeat something a known number of times, such as test runs, call it with done and total after each one.",
            json!({
                "doing":{"type":"string","description":"What you are doing now, in one short plain line for someone not reading the code, such as: Measuring how long a cold start takes."},
                "done":{"type":"integer","minimum":0,"description":"How many steps or repeats are done, when you know how many there are. Give it with total."},
                "total":{"type":"integer","minimum":1,"description":"How many there are in all."}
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
        UPDATE => Ok(Report::Update {
            doing: said("doing").ok_or("doing is empty")?,
            // Half a count, or one past its end, says nothing worth showing.
            count: count("done")
                .zip(count("total"))
                .filter(|(done, total)| *total > 0 && done <= total),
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
    fn a_job_spans_the_turns_added_while_it_works_and_later_work_is_a_new_one() {
        let (_dir, mut store) = store();
        let first = store.begin_job("a", &begun("1"), 10).unwrap();
        assert_eq!(first.title, "Make a cold start faster");
        assert_eq!(store.begin_job("a", &begun("1"), 11).unwrap(), first);
        assert_eq!(store.begin_job("a", &begun("2"), 12).unwrap().id, first.id);
        // Another chat's message to the same session is that chat's own job.
        let other = store.begin_job("b", &begun("3"), 13).unwrap();
        assert_ne!(other.id, first.id);

        let run = |id: &str| begun(id).run;
        let done = ended(Outcome::Completed);
        let job = store.end_job_run("a", &run("1"), Some(&done), 20).unwrap();
        assert_eq!(job.unwrap().state, "working");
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

        let next = store.begin_job("a", &begun("4"), 30).unwrap();
        assert_ne!(next.id, first.id);
        assert_eq!(store.jobs("a").unwrap(), [job, next]);
        let left: Vec<_> = store.working_job_runs().unwrap();
        assert_eq!(
            left.iter().map(|w| &w.begun.run.run_id).collect::<Vec<_>>(),
            ["3", "4"]
        );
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
