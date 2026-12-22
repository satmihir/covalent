//! Covalent ownership and launch admission. The CLI inventory is evidence, not a session store.
use crate::coding::{Begun, Ended, Outcome, NOTE, READ, REPLY};
use crate::native_cli::{
    safe_effort, safe_model, Cli, Inventory, InventoryRow, LaunchError, StopError, STOP_CANCELLED,
};
use crate::native_transcript::{self as transcript, clip, Item, Transcript};
use crate::repos;
use crate::store::{NativePhase as Phase, NativeSession, NativeStore};
use reagent::session_api::{RunRef, SessionRef};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BACKEND: &str = "claude-code";

/// MODELS says what a Claude Code session can be started on, for the chat's model.
pub const MODELS: &str =
    "claude-opus-5-6 or claude-sonnet-5-6 (both support low, medium, high, xhigh and max); \
    also fable, opus, sonnet or haiku (each the newest of its family), or another full Claude \
    model ID with an effort it supports";

/// A dispatched turn has this long to show up in the session's transcript before the state
/// the CLI reports is taken to be about it rather than the turn before.
const SETTLE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Native {
    data: PathBuf,
    cli: Result<Cli, String>,
    /// poll is how often a turn being watched is looked at.
    poll: Duration,
}

impl Native {
    pub fn new(data: PathBuf) -> Self {
        Self {
            data,
            cli: Cli::configured(),
            poll: Duration::from_secs(3),
        }
    }

    fn cli(&self) -> Result<&Cli, String> {
        self.cli.as_ref().map_err(Clone::clone)
    }

    fn db(&self) -> Result<NativeStore, String> {
        NativeStore::open(&self.data.join("covalent.db")).map_err(db_error)
    }

    pub fn find(&self, which: &str) -> Result<Vec<NativeSession>, String> {
        if !self.data.join("covalent.db").exists() {
            return Ok(Vec::new());
        }
        self.db()?.find(which).map_err(db_error)
    }

    pub fn list(&self, limit: usize) -> Result<(Vec<Value>, usize), String> {
        if !self.data.join("covalent.db").exists() {
            return Ok((Vec::new(), 0));
        }
        let db = self.db()?;
        let (sessions, count) = db.list(limit).map_err(db_error)?;
        // One read of the CLI's inventory gives every row its state.
        let inventory = sessions
            .iter()
            .any(|s| matches!(s.phase, Phase::Launching | Phase::Bound | Phase::Stopping))
            .then(|| self.cli().and_then(Cli::inventory).ok())
            .flatten();
        let rows = sessions
            .iter()
            .map(|session| {
                let mut row = summary(session);
                row["state"] = json!(match &inventory {
                    Some(inventory) => self
                        .observe(&db, session, inventory)
                        .map_or("unknown", |(state, _)| state),
                    None => session.phase.as_str(),
                });
                row
            })
            .collect();
        Ok((rows, count))
    }

    /// The row for this exact ID, as it is now.
    fn current(&self, db: &NativeStore, id: &str) -> Result<NativeSession, String> {
        db.find(id)
            .map_err(db_error)?
            .into_iter()
            .find(|session| session.id == id)
            .ok_or_else(|| "Claude Code reservation missing".into())
    }

    /// What Claude Code has recorded for a session since byte `from` of its transcript.
    fn transcript(&self, session: &NativeSession, from: u64) -> Option<Transcript> {
        let path = transcript::find(self.cli().ok()?.home(), session.cli_id.as_deref()?)?;
        Some(transcript::read(&path, from))
    }

    pub fn start(
        &self,
        repo: &str,
        branch: &str,
        task: &str,
        model: &str,
        effort: &str,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        check_cancelled(cancelled)?;
        if !safe_model(model) || !safe_effort(effort) {
            return Err(format!(
                "Claude Code needs a model and an effort the user chose: {MODELS}"
            ));
        }
        let cli = self.cli()?;
        let (owner, name) = repos::repo(repo)?;
        let repo = format!("{owner}/{name}");
        let db = self.db()?;
        let existing = db.for_branch(&repo, branch).map_err(db_error)?;
        let mut prompt = format!("{task}\n\n{NOTE}");
        if let Some(stored) = existing.as_ref().and_then(|s| s.launch_digest.as_deref()) {
            // A trust retry must send the exact original bytes, including Covalent's note.
            let previous = format!("{task}\n\n{PREVIOUS_NOTE}");
            if stored == launch_digest(&[&repo, branch, model, effort, &previous]) {
                prompt = previous;
            }
        }
        if prompt.len() > 32 * 1024 || prompt.contains('\0') {
            return Err("Claude Code launch task is too large or contains a NUL".into());
        }
        let digest = launch_digest(&[&repo, branch, model, effort, &prompt]);
        let session = match existing {
            Some(existing) => existing,
            None => {
                cli.capabilities()?;
                check_cancelled(cancelled)?;
                let id = format!("native-{}", reagent::types::new_id());
                let label = format!("covalent-{}", reagent::types::new_id());
                if !db
                    .reserve(&id, &label, &repo, branch, &digest, model, effort)
                    .map_err(db_error)?
                {
                    return Err("This branch already has a Claude Code reservation; use session_list or session_status".into());
                }
                let prepare = || -> Result<_, String> {
                    check_cancelled(cancelled)?;
                    let path = repos::add_worktree(&self.data, &repo, branch)?;
                    let canonical = path
                        .canonicalize()
                        .map_err(|_| "Cannot resolve the new Claude Code worktree")?;
                    repos::verify_worktree(&self.data, &repo, branch, &canonical)?;
                    let path = canonical
                        .to_str()
                        .ok_or("Claude Code needs a UTF-8 worktree path")?;
                    db.prepared(&id, path).map_err(db_error)?;
                    Ok(NativeSession {
                        id: id.clone(),
                        label,
                        repo,
                        branch: branch.into(),
                        worktree: Some(path.into()),
                        phase: Phase::Ready,
                        cli_id: None,
                        revision: 1,
                        launch_digest: Some(digest.to_vec()),
                        model: Some(model.into()),
                        effort: Some(effort.into()),
                    })
                };
                match prepare() {
                    Ok(session) => session,
                    Err(e) => {
                        // Even if git left files behind (e.g. a timed-out worktree add), no
                        // native command was attempted. Release only our registry row.
                        let release = if db.release_preparation(&id).unwrap_or(false) {
                            "The reservation was released; any files were left untouched."
                        } else {
                            "The reservation could not be released safely; inspect it before retrying."
                        };
                        return Err(format!("Could not prepare Claude Code reservation {id}: {e}. No Claude Code launch was attempted. {release}"));
                    }
                }
            }
        };
        let id = &session.id;
        if !matches!(session.phase, Phase::Ready | Phase::Trust) {
            return Err(format!("Claude Code reservation {id} already exists ({}); use session_status or session_read. It will not be relaunched.", session.phase.as_str()));
        }
        match session.launch_digest.as_deref() {
            None => return Err(format!("Claude Code reservation {id} predates launch binding and cannot be retried. Leave it untouched and confirm a new branch for any new task.")),
            Some(stored) if stored != digest => return Err(format!("Claude Code reservation {id} is bound to a different launch brief. Retry only the same task, pull request intent, model and effort; no Claude Code launch was attempted.")),
            Some(_) => {}
        }
        check_cancelled(cancelled)?;
        let worktree = self.worktree(&session)?;
        cli.preflight(worktree)
            .map_err(|e| format!("Reservation {id}: {e}"))?;
        check_cancelled(cancelled)?;
        let before = cli.inventory()?;
        if before.conflicts(&session.label, worktree) {
            return Err(format!("Inventory already has an entry for the label or worktree of {id}; refusing to launch or attach."));
        }
        // Recheck after the CLI probes, especially on an interactive-trust retry.
        self.worktree(&session)?;
        check_cancelled(cancelled)?;
        // Set launch intent before the external side effect. A crash after this point must
        // reconcile, never retry by absence. A confirmed trust refusal is the sole exception.
        if !db.claim_launch(&session, &digest).map_err(db_error)? {
            return Err(format!("Claude Code reservation {id} changed concurrently; use session_status, do not relaunch"));
        }
        let result = cli.launch(worktree, &session.label, &prompt, model, effort, cancelled);
        if matches!(result, Err(LaunchError::Trust))
            && cli
                .inventory()
                .is_ok_and(|inventory| !inventory.conflicts(&session.label, worktree))
            && db
                .transition(
                    id,
                    session.revision + 1,
                    Phase::Launching,
                    Phase::Trust,
                    None,
                )
                .map_err(db_error)?
        {
            return Err(format!("Claude Code requires trust for {}. Open the official Claude Code CLI interactively in that exact folder, approve trust if you trust the project, then explicitly retry session_start with the same repo, branch, exact task, pull request intent, model and effort ({id}). Covalent has not changed trust settings.", worktree.display()));
        }
        if let Err(LaunchError::BeforeSpawn(e)) = &result {
            let restored = db
                .transition(
                    id,
                    session.revision + 1,
                    Phase::Launching,
                    session.phase,
                    None,
                )
                .unwrap_or(false);
            let note = if restored {
                ""
            } else {
                " The registry could not restore the prior phase; inspect it with session_status."
            };
            return Err(format!(
                "Reservation {id}: {e} No background command was dispatched by this request.{note}"
            ));
        }
        if let Some(answer) = self.bound(&db, id, result.is_ok())? {
            return Ok((answer, begun(&session, 0)));
        }
        let note = match result {
            Err(LaunchError::Uncertain(e)) => e,
            _ => "The CLI did not provide a uniquely verifiable inventory entry yet.".into(),
        };
        Err(format!("Claude Code launch {id} is unresolved. {note} Use session_status or session_read to check it; do not relaunch."))
    }

    /// Bound waits briefly for the CLI's inventory to show a dispatched session as this one.
    /// Inventory can lag a successful dispatch. After an error it is looked at once; later
    /// status and read calls reconcile, even if the server restarted in this window.
    fn bound(&self, db: &NativeStore, id: &str, dispatched: bool) -> Result<Option<Value>, String> {
        for attempt in 0..if dispatched { 4 } else { 1 } {
            if attempt != 0 {
                std::thread::sleep(Duration::from_millis(200));
            }
            let Ok(inventory) = self.cli()?.inventory() else {
                break;
            };
            let current = self.current(db, id)?;
            let answer = self.status_with(db, &current, Ok(Some(inventory)), false)?;
            if answer["phase"] == Phase::Bound.as_str() && answer["observation"] == "verified" {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    /// Send gives a session a new message. Claude Code continues a session under its own ID
    /// only once its process has stopped, so an idle one is stopped first. It has no way to
    /// queue a message for a working one from outside, so that is refused.
    pub fn send(
        &self,
        session: &NativeSession,
        message: &str,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        check_cancelled(cancelled)?;
        let (id, name) = (&session.id, &session.branch);
        if !matches!(session.phase, Phase::Bound | Phase::Stopped) {
            return Err(format!("Claude Code session {id} is {}; it cannot take a message until session_status shows that resolved", session.phase.as_str()));
        }
        let cli = self.cli()?;
        let cli_id = session
            .cli_id
            .as_deref()
            .ok_or("Claude Code session has no bound CLI ID")?;
        let worktree = self.worktree(session)?;
        let db = self.db()?;
        if session.phase == Phase::Bound {
            match cli
                .inventory()?
                .managed(&session.label, worktree, Some(cli_id))?
            {
                Some(row) if row.state() == "working" => return Err(format!("{name} is still working, and Claude Code cannot hold a message for it. Wait for its notice, or stop it and send again to redirect it.")),
                Some(row) if row.is_running() => {
                    self.stop(session, cancelled)?;
                }
                _ if db
                    .transition(id, session.revision, Phase::Bound, Phase::Stopped, None)
                    .map_err(db_error)? => {}
                _ => return Err("Claude Code session changed concurrently; no message was sent".into()),
            }
        }
        let stopped = self.current(&db, id)?;
        if !db
            .transition(id, stopped.revision, Phase::Stopped, Phase::Launching, None)
            .map_err(db_error)?
        {
            return Err("Claude Code session changed concurrently; no message was sent".into());
        }
        let from = transcript::find(cli.home(), cli_id).map_or(0, |path| transcript::length(&path));
        let result = cli.resume(worktree, cli_id, &format!("{message}\n\n{NOTE}"), cancelled);
        if let Err(e @ (LaunchError::BeforeSpawn(_) | LaunchError::Trust)) = &result {
            let restored = db
                .transition(
                    id,
                    stopped.revision + 1,
                    Phase::Launching,
                    Phase::Stopped,
                    None,
                )
                .unwrap_or(false);
            let note = if restored {
                ""
            } else {
                " The registry could not restore the prior phase; inspect it with session_status."
            };
            return Err(format!("No message was sent to {name}: {e}.{note}"));
        }
        // The session's row was in the inventory before this message, so seeing it there
        // again settles the registry but does not show that the message arrived.
        let unresolved = |note: &str| {
            format!("The message to {name} ({id}) is unresolved. {note} Use session_status to check it; do not send it again.")
        };
        match (result, self.bound(&db, id, true)?) {
            (Ok(()), Some(mut answer)) => {
                answer["state"] = json!("working");
                Ok((answer, begun(session, from)))
            }
            (Ok(()), None) => Err(unresolved(
                "The CLI has not shown the session running again yet.",
            )),
            (Err(e), _) => Err(unresolved(&e.to_string())),
        }
    }

    /// Ask puts a question about a session's work to a copy of it that has no tools and is
    /// never saved, so the session is not interrupted and never sees the question.
    pub fn ask(&self, session: &NativeSession, question: &str) -> Result<Value, String> {
        let cli_id = session
            .cli_id
            .as_deref()
            .ok_or("Claude Code session has not started yet")?;
        let seen = self.transcript(session, 0).unwrap_or_default();
        let model = session.model.as_deref().unwrap_or(&seen.model);
        let effort = session.effort.as_deref().unwrap_or(&seen.effort);
        let answer = self
            .cli()?
            .ask(self.worktree(session)?, cli_id, model, effort, question)?;
        Ok(json!({"name": session.branch, "answer": answer}))
    }

    /// Ended waits for the turn that began when the session's transcript was `from` bytes
    /// long, and says how it ended, as a chat's notice should. A turn the user stopped needs
    /// no notice.
    pub fn ended(&self, id: &str, from: u64) -> Option<Ended> {
        let started = Instant::now();
        let mut unseen = 0;
        loop {
            std::thread::sleep(self.poll);
            let db = self.db().ok()?;
            let session = self.current(&db, id).ok()?;
            let name = &session.branch;
            let observed = match session.phase {
                Phase::Stopping | Phase::Stopped => Ok(("stopped", None)),
                _ => self.cli().and_then(Cli::inventory).and_then(|inventory| {
                    self.observe(&db, &session, &inventory)
                        .map(|(state, row)| (state, row.and_then(|row| row.waiting_for.clone())))
                }),
            };
            let (state, waiting_for) = observed.unwrap_or(("unknown", None));
            // Claude Code calls a session working until the background work it started has
            // ended too, and may answer again then; the reply that counts is its last.
            if state == "working" {
                unseen = 0;
                continue;
            }
            let seen = self.transcript(&session, from).unwrap_or_default();
            if let Some(reply) = seen
                .reply()
                .filter(|_| seen.turn_ended() || state == "waiting")
            {
                return Some(Ended::reported("Claude Code", name, reply));
            }
            // Covalent's own record of a stop is never about an earlier turn.
            if matches!(session.phase, Phase::Stopping | Phase::Stopped) {
                return None;
            }
            // A session just woken still shows its last turn's state until this one starts.
            if seen.items.is_empty() && state != "needs_input" && started.elapsed() < SETTLE {
                continue;
            }
            let (outcome, text) = match state {
                "stopped" => return None,
                "needs_input" => (
                    Outcome::NeedsInput,
                    format!(
                        "Claude Code session {name} is waiting for you: {}",
                        waiting_for.as_deref().unwrap_or("it needs an answer")
                    ),
                ),
                "failed" => (
                    Outcome::Failed,
                    format!("Claude Code session {name} ended with an error"),
                ),
                "waiting" => (
                    Outcome::Unknown,
                    format!("Claude Code session {name} ended its task without a reply"),
                ),
                // The CLI or its inventory may be briefly unavailable; give it a minute.
                _ if unseen < 20 => {
                    unseen += 1;
                    continue;
                }
                _ => (
                    Outcome::Unknown,
                    format!("Claude Code session {name} can no longer be observed"),
                ),
            };
            return Some(Ended {
                outcome,
                text,
                reply: None,
            });
        }
    }

    fn worktree<'a>(&self, session: &'a NativeSession) -> Result<&'a Path, String> {
        let path = Path::new(
            session
                .worktree
                .as_deref()
                .ok_or("No verified worktree was recorded")?,
        );
        repos::verify_worktree(&self.data, &session.repo, &session.branch, path)?;
        Ok(path)
    }

    /// Returns an allowlisted state and the matching CLI ID, never raw inventory metadata.
    fn observe<'a>(
        &self,
        db: &NativeStore,
        session: &NativeSession,
        inventory: &'a Inventory,
    ) -> Result<(&'static str, Option<&'a InventoryRow>), String> {
        if !matches!(
            session.phase,
            Phase::Launching | Phase::Bound | Phase::Stopping
        ) {
            return Ok((session.phase.as_str(), None));
        }
        let Ok(worktree) = self.worktree(session) else {
            return Ok(("unverifiable", None));
        };
        if session.phase != Phase::Launching && session.cli_id.is_none() {
            return Ok(("unverifiable", None));
        }
        let entry = match inventory.managed(&session.label, worktree, session.cli_id.as_deref()) {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                return Ok((
                    match session.phase {
                        Phase::Launching => "launch_unresolved",
                        Phase::Stopping => "stop_unresolved",
                        _ => "absent",
                    },
                    None,
                ))
            }
            Err(_) => return Ok(("unverifiable", None)),
        };
        let cli_id = entry.identity();
        // With a short-only identity, ambiguity must also prevent restart reconciliation;
        // a full UUID can be observed even when there is no safe short command selector.
        if cli_id.len() == 8 && inventory.selector(&entry.id).is_err() {
            return Ok(("unverifiable", None));
        }
        if session.phase == Phase::Launching
            && !db
                .transition(
                    &session.id,
                    session.revision,
                    Phase::Launching,
                    Phase::Bound,
                    Some(cli_id),
                )
                .map_err(db_error)?
        {
            // Another observer may already have bound this same ID. Do not use a stale
            // observation for an action; callers can obtain a new snapshot.
            return Ok(("unknown", None));
        }
        Ok((entry.state(), Some(entry)))
    }

    pub fn status(&self, session: &NativeSession) -> Result<Value, String> {
        let db = self.db()?;
        let inventory = if matches!(
            session.phase,
            Phase::Launching | Phase::Bound | Phase::Stopping
        ) {
            self.cli().and_then(Cli::inventory).map(Some)
        } else {
            Ok(None)
        };
        let mut value = self.status_with(&db, session, inventory, true)?;
        if let Some(seen) = self.transcript(session, 0) {
            let mut calls: Vec<&str> = seen
                .items
                .iter()
                .rev()
                .filter_map(|item| match item {
                    Item::Tool(call) => Some(call.as_str()),
                    _ => None,
                })
                .take(5)
                .collect();
            calls.reverse();
            value["last_reply"] = json!(seen.reply().map(|reply| clip(reply, REPLY)));
            value["recent_tool_calls"] = json!(calls);
            value["tokens"] = json!({"input": seen.input_tokens, "output": seen.output_tokens});
            value["pull_requests"] = json!(seen.pull_requests);
            if !seen.model.is_empty() {
                value["model"] = json!(seen.model);
            }
        }
        if let Some(cli_id) = &session.cli_id {
            value["open_in_terminal"] = json!(format!("claude attach {}", clip_id(cli_id)));
        }
        Ok(value)
    }

    fn status_with(
        &self,
        db: &NativeStore,
        session: &NativeSession,
        inventory: Result<Option<Inventory>, String>,
        git: bool,
    ) -> Result<Value, String> {
        let mut value = summary(session);
        let (state, observed) = match &inventory {
            Ok(Some(inventory)) => self.observe(db, session, inventory)?,
            Ok(None) => (session.phase.as_str(), None),
            Err(e) => {
                value["observation_unavailable"] = json!(e);
                (
                    if session.phase == Phase::Bound {
                        "unknown"
                    } else {
                        session.phase.as_str()
                    },
                    None,
                )
            }
        };
        if observed.is_some() && session.phase == Phase::Launching {
            value["phase"] = json!(Phase::Bound.as_str());
        }
        if let Some(waiting_for) = observed.and_then(|row| row.waiting_for.as_deref()) {
            value["waiting_for"] = json!(waiting_for);
        }
        value["observation"] = json!(if observed.is_some() {
            "verified"
        } else {
            state
        });
        value["state"] = json!(if session.phase == Phase::Stopping {
            "stop_unresolved"
        } else {
            state
        });
        value["observed_at_ms"] = json!(now_ms());
        value["note"] = json!("The CLI's own report. waiting means its last turn ended, not that the task is done: read last_reply and git. needs_input means it is asking something only the user can answer.");
        if git {
            value["git"] = self
                .worktree(session)
                .map(repos::facts)
                .unwrap_or(Value::Null);
        }
        Ok(value)
    }

    /// Read pages back through what Claude Code recorded, newest last, from `before` when given.
    pub fn read(&self, session: &NativeSession, before: Option<u64>) -> Result<Value, String> {
        let seen = self
            .transcript(session, 0)
            .ok_or("Claude Code has recorded nothing for this session yet")?;
        let end = before.map_or(seen.items.len(), |b| (b as usize).min(seen.items.len()));
        let (mut lines, mut size, mut first) = (Vec::new(), 0, end);
        for (index, item) in seen.items[..end].iter().enumerate().rev() {
            let line = transcript::describe(item);
            if size + line.len() > READ && !lines.is_empty() {
                break;
            }
            first = index;
            if !line.is_empty() {
                size += line.len();
                lines.push(line);
            }
        }
        lines.reverse();
        let mut value = summary(session);
        value["history"] = json!(lines);
        value["before"] = json!((first > 0).then_some(first));
        value["note"] = json!("The session's own record, not proof: check git in session_status before saying work was committed, pushed or opened as a pull request.");
        Ok(value)
    }

    pub fn stop(&self, session: &NativeSession, cancelled: &AtomicBool) -> Result<Value, String> {
        if cancelled.load(Ordering::SeqCst) {
            return Err(STOP_CANCELLED.into());
        }
        if session.phase != Phase::Bound {
            return Err("Claude Code stop requires an already bound session without a pending stop; use session_status to check it first".into());
        }
        let cli = self.cli()?;
        let worktree = self.worktree(session)?;
        let db = self.db()?;
        let inventory = cli.inventory()?;
        let bound_id = session
            .cli_id
            .as_deref()
            .ok_or("Claude Code session has no bound CLI ID")?;
        let entry = inventory
            .managed(&session.label, worktree, Some(bound_id))?
            .ok_or("No uniquely verified managed Claude Code entry to stop")?;
        if !entry.is_running() {
            return Err("Claude Code inventory does not verify that the bound session is running; nothing was stopped".into());
        }
        inventory.selector(&entry.id)?;
        if cancelled.load(Ordering::SeqCst) {
            return Err(STOP_CANCELLED.into());
        }
        if !db
            .transition(
                &session.id,
                session.revision,
                Phase::Bound,
                Phase::Stopping,
                None,
            )
            .map_err(db_error)?
        {
            return Err("Claude Code session changed concurrently; no stop was sent".into());
        }
        let dispatch = || {
            if cancelled.load(Ordering::SeqCst) {
                return Err(StopError::BeforeSpawn(STOP_CANCELLED.into()));
            }
            let worktree = self.worktree(session).map_err(StopError::BeforeSpawn)?;
            // Re-observe after claiming the stop. In particular, never use a short ID
            // that was reassigned or became ambiguous while Covalent was claiming it.
            let fresh = cli.inventory().map_err(StopError::BeforeSpawn)?;
            let latest = fresh
                .managed(&session.label, worktree, Some(bound_id))
                .map_err(StopError::BeforeSpawn)?
                .ok_or_else(|| {
                    StopError::BeforeSpawn("The managed session is no longer visible".into())
                })?;
            if latest.id != entry.id || latest.pid != entry.pid || !latest.is_running() {
                return Err(StopError::BeforeSpawn(
                    "The verified Claude Code session changed before stop".into(),
                ));
            }
            let selector = fresh.selector(&latest.id).map_err(StopError::BeforeSpawn)?;
            // Cancellation after spawn doesn't undo a stop. Finish observing and recording
            // the actual outcome even if the calling chat no longer waits for it.
            cli.stop(selector, cancelled)
        };
        match dispatch() {
            Ok(()) => {}
            Err(StopError::BeforeSpawn(e)) => {
                let restored = db
                    .transition(
                        &session.id,
                        session.revision + 1,
                        Phase::Stopping,
                        Phase::Bound,
                        None,
                    )
                    .unwrap_or(false);
                let note = if restored {
                    ""
                } else {
                    " The registry could not restore the prior phase; inspect it with session_status."
                };
                return Err(format!("No Claude Code stop was dispatched: {e}.{note}"));
            }
            Err(e) => {
                return Err(format!(
                    "Claude Code stop is unresolved for {}: {e}. Do not assume it stopped.",
                    session.id
                ))
            }
        }
        // Exit zero is necessary but not sufficient: require the same retained entry
        // without live metadata (or explicitly stopped). Absence alone is not evidence.
        let confirmed = cli.inventory().is_ok_and(|after| {
            after
                .managed(&session.label, worktree, Some(bound_id))
                .is_ok_and(|row| {
                    // A session stopped after its turn ended keeps the state `done`.
                    row.is_some_and(|row| {
                        row.id == entry.id
                            && !row.pid.is_some_and(|pid| pid > 0)
                            && row.status.is_none()
                    })
                })
        });
        if !confirmed {
            return Err(format!("Claude Code stop is unresolved for {}: the command returned success, but inventory did not confirm the bound session was stopped.", session.id));
        }
        if !db
            .transition(
                &session.id,
                session.revision + 1,
                Phase::Stopping,
                Phase::Stopped,
                None,
            )
            .map_err(db_error)?
        {
            return Err("Claude Code accepted stop, but Covalent could not record it".into());
        }
        let mut value = summary(session);
        value["phase"] = json!("stopped");
        value["state"] = json!("stopped");
        value["observed_at_ms"] = json!(now_ms());
        value["note"] =
            json!("Stopped: its process is gone and its conversation is kept. session_send continues it. This does not mean the task completed.");
        Ok(value)
    }
}

fn summary(session: &NativeSession) -> Value {
    json!({
        "backend": BACKEND, "session_id": session.id, "repo": session.repo,
        "name": session.branch, "branch": session.branch, "folder": session.worktree,
        "phase": session.phase.as_str(), "model": session.model, "effort": session.effort,
    })
}

/// A turn is known by its session and by where the transcript ended when it was sent.
fn begun(session: &NativeSession, from: u64) -> Begun {
    Begun {
        name: session.branch.clone(),
        run: RunRef {
            session: SessionRef {
                session_id: session.id.clone(),
                instance_id: session.label.clone(),
            },
            run_id: from.to_string(),
        },
    }
}

/// The short ID the CLI's own commands take is the start of the full one.
fn clip_id(cli_id: &str) -> &str {
    cli_id.get(..8).unwrap_or(cli_id)
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err(
            "Claude Code start was cancelled before dispatch; no background process was launched"
                .into(),
        )
    } else {
        Ok(())
    }
}

/// Only for matching an existing reservation made before notices included a next step.
const PREVIOUS_NOTE: &str =
    "This message comes from Covalent, a chat the user may be speaking to from \
    their phone; they are not watching this terminal. Work in this worktree on its own branch \
    and commit your work there. Push and open a pull request only when the message asks for \
    one, and never merge. When you finish, or need the user to decide something, end with a \
    short plain summary that reads well aloud: what you did, what is left, and any question.";

fn launch_digest(brief: &[&str]) -> [u8; 32] {
    // PR intent is in the approved task brief. Hash the exact framed prompt sent to the CLI,
    // with the repository, branch, model and effort. Length framing avoids concatenation
    // ambiguity. Different bytes fail closed, even if the caller means the same thing.
    let mut hash = Sha256::new();
    for field in ["covalent/claude-code/v2"].iter().chain(brief) {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field.as_bytes());
    }
    hash.finalize().into()
}

fn db_error(_: rusqlite::Error) -> String {
    "Covalent's Claude Code session registry could not be read or updated".into()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
#[path = "native_sessions_test.rs"]
pub(crate) mod tests;
