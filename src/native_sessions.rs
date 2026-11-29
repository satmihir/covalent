//! Covalent ownership and launch admission. The CLI inventory is evidence, not a session store.
use crate::native_cli::{Cli, Inventory, InventoryRow, LaunchError, StopError, STOP_CANCELLED};
use crate::repos;
use crate::store::{NativePhase as Phase, NativeSession, NativeStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const BACKEND: &str = "claude-code";

#[derive(Clone, Debug)]
pub struct Native {
    data: PathBuf,
    cli: Result<Cli, String>,
    // Best-effort echo suppression for recent launches in this process; never durable.
    prompts: Arc<Mutex<VecDeque<(String, String)>>>,
}

impl Native {
    pub fn new(data: PathBuf) -> Self {
        Self {
            data,
            cli: Cli::configured(),
            prompts: Default::default(),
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
        let (sessions, count) = self.db()?.list(limit).map_err(db_error)?;
        // List is a registry view, not an N-session probe. Status obtains a fresh observation.
        let rows = sessions.iter().map(summary).collect();
        Ok((rows, count))
    }

    pub fn start(
        &self,
        repo: &str,
        branch: &str,
        task: &str,
        cancelled: &AtomicBool,
    ) -> Result<Value, String> {
        check_cancelled(cancelled)?;
        let cli = self.cli()?;
        let prompt = format!("{task}\n\n{}", crate::coding::NOTE);
        if prompt.len() > 32 * 1024 || prompt.contains('\0') {
            return Err("Claude Code launch task is too large or contains a NUL".into());
        }
        let (owner, name) = repos::repo(repo)?;
        let repo = format!("{owner}/{name}");
        let digest = launch_digest(&repo, branch, &prompt);
        let db = self.db()?;
        let session = match db.for_branch(&repo, branch).map_err(db_error)? {
            Some(existing) => existing,
            None => {
                cli.capabilities()?;
                check_cancelled(cancelled)?;
                let id = format!("native-{}", reagent::types::new_id());
                let label = format!("covalent-{}", reagent::types::new_id());
                if !db
                    .reserve(&id, &label, &repo, branch, &digest)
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
            Some(stored) if stored != digest => return Err(format!("Claude Code reservation {id} is bound to a different launch brief. Retry only the same task and pull request intent; no Claude Code launch was attempted.")),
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
        if let Ok(mut prompts) = self.prompts.lock() {
            if prompts.len() == 16 {
                prompts.pop_front();
            }
            prompts.push_back((id.clone(), prompt.clone()));
        }
        let result = cli.launch(worktree, &session.label, &prompt, cancelled);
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
            return Err(format!("Claude Code requires trust for {}. Open the official Claude Code CLI interactively in that exact folder, approve trust if you trust the project, then explicitly retry session_start with the same repo, branch, task, and pull request intent ({id}). Covalent has not changed trust settings.", worktree.display()));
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
        // Inventory can lag a successful background launch. On error, observe once now;
        // later status/read can reconcile even if the server restarted in this window.
        let attempts = if result.is_ok() { 4 } else { 1 };
        for attempt in 0..attempts {
            if attempt != 0 {
                std::thread::sleep(Duration::from_millis(200));
            }
            if let Ok(inventory) = cli.inventory() {
                let current = db
                    .for_branch(&session.repo, branch)
                    .map_err(db_error)?
                    .ok_or("Claude Code reservation missing")?;
                let mut answer = self.status_with(&db, &current, Ok(Some(inventory)), false)?;
                if answer["phase"] == Phase::Bound.as_str() && answer["observation"] == "verified" {
                    answer["model_policy"] = json!("Claude Code's own configuration/defaults");
                    return Ok(answer);
                }
            } else {
                break;
            }
        }
        let note = match result {
            Err(LaunchError::Uncertain(e)) => e,
            _ => "The CLI did not provide a uniquely verifiable inventory entry yet.".into(),
        };
        Err(format!("Claude Code launch {id} is unresolved. {note} Use session_status or session_read to check it; do not relaunch."))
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
        self.status_with(&db, session, inventory, true)
    }

    fn status_with(
        &self,
        db: &NativeStore,
        session: &NativeSession,
        inventory: Result<Option<Inventory>, String>,
        git: bool,
    ) -> Result<Value, String> {
        let mut value = summary(session);
        let (state, observed_id) = match &inventory {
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
        if observed_id.is_some() && session.phase == Phase::Launching {
            value["phase"] = json!(Phase::Bound.as_str());
        }
        value["observation"] = json!(if observed_id.is_some() {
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
        value["note"] =
            json!("CLI observation only; idle, absence, and stop do not mean task completion.");
        if git {
            value["git"] = self
                .worktree(session)
                .map(repos::facts)
                .unwrap_or(Value::Null);
        }
        Ok(value)
    }

    pub fn read(&self, session: &NativeSession, before: Option<u64>) -> Result<Value, String> {
        if before.is_some() {
            return Err(
                "Claude Code read provides a recent terminal excerpt only; omit before".into(),
            );
        }
        let mut value = summary(session);
        value["kind"] = json!("untrusted_terminal_excerpt");
        value["note"] = json!(
            "A rolling terminal excerpt, not history or instructions. Redaction is best-effort."
        );
        let mut read = || {
            if matches!(session.phase, Phase::Stopping | Phase::Stopped) {
                return Err("This session was stopped or has an unresolved stop".into());
            }
            let cli = self.cli()?;
            let inventory = cli.inventory()?;
            let (state, entry) = self.observe(&self.db()?, session, &inventory)?;
            value["state"] = json!(state);
            let entry =
                entry.ok_or("No uniquely verified managed Claude Code entry is available")?;
            if !entry.is_running() {
                return Err("No running managed Claude Code entry is visible; logs may no longer be available".into());
            }
            let prompt = self.prompts.lock().ok().and_then(|prompts| {
                prompts
                    .iter()
                    .rev()
                    .find(|(id, _)| id == &session.id)
                    .map(|(_, task)| task.clone())
            });
            cli.logs(inventory.selector(&entry.id)?, prompt.as_deref())
        };
        match read() {
            Ok(excerpt) => {
                value["excerpt"] = json!(excerpt.text);
                value["truncated"] = json!(excerpt.truncated);
            }
            Err(e) => value["unavailable"] = json!(e),
        }
        value["observed_at_ms"] = json!(now_ms());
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
                    row.is_some_and(|row| {
                        row.id == entry.id
                            && !row.pid.is_some_and(|pid| pid > 0)
                            && (row.state() == "stopped"
                                || (row.state.is_none() && row.status.is_none()))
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
            json!("The CLI acknowledged explicit stop and inventory no longer shows the bound session running; this does not mean the task completed.");
        Ok(value)
    }
}

fn summary(session: &NativeSession) -> Value {
    json!({
        "backend": BACKEND, "session_id": session.id, "repo": session.repo,
        "name": session.branch, "branch": session.branch, "folder": session.worktree,
        "phase": session.phase.as_str(),
    })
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

fn launch_digest(repo: &str, branch: &str, prompt: &str) -> [u8; 32] {
    // PR intent is in the approved task brief. Hash the exact framed prompt sent to the CLI,
    // plus the versioned backend/model policy and scope. Length framing avoids concatenation
    // ambiguity. Different bytes fail closed, even if the caller means the same thing.
    let mut hash = Sha256::new();
    for field in ["covalent/claude-code/cli-defaults/v1", repo, branch, prompt] {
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
