use crate::native_sessions::Native;
use crate::repos;
use crate::store::NativeSession;
use reagent::session_api::{
    read_saved_entries, saved_sessions, BlockView, CommandInfo, ContentBytes, EntryContent,
    EntryView, RunInfo, RunKind, RunRef, RunState, SavedSession, SessionSnapshot,
};
use reagent::session_socket::{call, Request};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{atomic::AtomicBool, mpsc};
use std::time::Duration;

/// LISTED bounds how many Sessions a list names, so it can be read aloud.
const LISTED: usize = 15;

/// REPLY bounds the reply text one status returns.
pub(crate) const REPLY: usize = 2000;

/// READ bounds the text one page of a Session's history returns.
pub(crate) const READ: usize = 12_000;

/// NOTE goes with every message a chat sends to a coding Session, which nobody is watching.
pub(crate) const NOTE: &str =
    "This message comes from Covalent, a chat the user may be speaking to from \
    their phone; they are not watching this terminal. Work in this worktree on its own branch \
    and commit your work there. Push and open a pull request only when the message asks for \
    one, and never merge. Start your final reply with two short plain lines for the chat \
    notice. First summarize what changed, checks and any gaps. Then write 'Next:' with one \
    concrete suggested next step, or the question you need answered. Put details afterward.";

/// VIEW_NOTE goes with a message the user typed in Covalent's live view of this Session, where
/// they are watching it.
pub(crate) const VIEW_NOTE: &str =
    "This message comes from the user, typed in Covalent's live view of this session, \
    where they are watching your work. Work in this worktree on its own branch and commit your \
    work there. Push and open a pull request only when the message asks for one, and never \
    merge.";

/// BACKEND names re:agent Sessions in tool data, as Claude Code's say `claude-code`.
pub(crate) const BACKEND: &str = "re:agent";

/// Coding starts and reaches coding Sessions: re:agent Sessions working in worktrees, each in
/// a process of its own, run by `launcher` (this binary's `reagent` mode).
#[derive(Clone, Debug)]
pub struct Coding {
    /// data is Covalent's data folder, holding `repos/`, `worktrees/` and `coding-logs/`.
    pub data: PathBuf,
    /// launcher is the program and leading arguments that run re:agent's command line.
    pub launcher: Vec<OsString>,
    /// idle_exit is how long a coding Session's process stays with nothing to do, such as `10m`.
    pub idle_exit: String,
    native: Native,
    chat_schema: ChatToolSchema,
}

/// The coding tool contract that was verified for this chat opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChatToolSchema {
    Legacy,
    Native,
    Unknown,
}

/// Begun is a Run that a tool started in a coding Session, for its chat to watch.
#[derive(Clone, Debug)]
pub struct Begun {
    pub name: String,
    pub run: RunRef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed,
    Unknown,
    /// The session is waiting on something only the user can answer.
    NeedsInput,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    pub outcome: Outcome,
    pub text: String,
    /// Full public reply text for a successful conversation, separate from the notice excerpt.
    pub reply: Option<String>,
}

impl Ended {
    /// Keep room for the suggested next step even when the summary runs long. The full
    /// reply remains available separately; this is a report, not a claim of success.
    pub(crate) fn reported(backend: &str, name: &str, reply: &str) -> Self {
        let mut lines = reply.lines().map(str::trim).filter(|line| !line.is_empty());
        let Some(first) = lines.next() else {
            return Self {
                outcome: Outcome::Unknown,
                text: format!("{backend} session {name} ended without a reply. Check its status."),
                reply: None,
            };
        };
        const EXCERPT: usize = 300;
        let excerpt = match lines.next() {
            Some(next) if next.starts_with("Next:") => {
                let next = clip(next, 120);
                format!("{} {next}", clip(first, EXCERPT - 1 - next.len()))
            }
            _ => clip(first, EXCERPT),
        };
        Self {
            outcome: Outcome::Completed,
            text: format!("{backend} session {name} reports: {excerpt}"),
            reply: Some(reply.to_owned()),
        }
    }
}

/// Listed is one coding Session as the tools name it.
pub(crate) struct Listed {
    pub(crate) saved: SavedSession,
    /// name is the worktree's branch for Sessions Covalent started, else the folder's name.
    pub(crate) name: String,
    /// repo is `owner/name` for Sessions Covalent started, else empty.
    pub(crate) repo: String,
    pub(crate) state: &'static str,
}

impl Listed {
    fn matches(&self, which: &str) -> bool {
        self.name == which
            || (!self.repo.is_empty() && format!("{}/{}", self.repo, self.name) == which)
            || self.saved.session_id == which
    }
}

impl Coding {
    /// New runs coding Sessions with this same binary.
    pub fn new(data: PathBuf) -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("covalent"));
        Self {
            native: Native::new(data.clone()),
            chat_schema: ChatToolSchema::Native,
            data,
            launcher: vec![exe.into(), "reagent".into()],
            idle_exit: "10m".into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_native_fixture(data: PathBuf, native: Native) -> Self {
        Self {
            native,
            ..Self::new(data)
        }
    }

    /// Bind a tool handler to the backends declared by this chat's own schema.
    pub(crate) fn for_chat(&self, chat_schema: ChatToolSchema) -> Self {
        Self {
            chat_schema,
            ..self.clone()
        }
    }

    fn native(&self) -> Option<&Native> {
        (self.chat_schema == ChatToolSchema::Native).then_some(&self.native)
    }

    fn require_session_mutations(&self) -> Result<(), String> {
        if self.chat_schema == ChatToolSchema::Unknown {
            return Err("Covalent could not verify this chat's coding tool schema. This chat can only read re:agent sessions; use a new chat to start, stop, send to, or ask a coding session.".into());
        }
        Ok(())
    }

    /// List names the newest coding Sessions on this machine, working ones first, including
    /// those started in a terminal; Covalent's own chats are left out.
    pub fn list(&self) -> Result<Value, String> {
        let mut sessions = self.sessions()?;
        sessions.sort_by_key(|s| s.state != "working");
        // Leave room for both backends without shrinking the legacy list when there are no
        // native sessions. Each backend can fill space the other backend doesn't need.
        let (mut rows, native_count) = if let Some(native) = self.native() {
            let native_limit = LISTED - sessions.len().min(LISTED / 2);
            native.list(native_limit)?
        } else {
            (Vec::new(), 0)
        };
        rows.extend(
            sessions
                .iter()
                .take(LISTED.saturating_sub(rows.len()))
                .map(|s| {
                    json!({
                        "name": s.name,
                        "backend": "re:agent",
                        "session_id": s.saved.session_id,
                        "repo": s.repo,
                        "folder": s.saved.workspace,
                        "state": s.state,
                        "model": s.saved.model,
                        "last_saved": ago(s.saved.modified_at_ms),
                        "first_message": s.saved.first_message,
                    })
                }),
        );
        Ok(
            json!({"sessions": rows, "more": (sessions.len() + native_count).saturating_sub(LISTED)}),
        )
    }

    /// Status describes one coding Session: its state, its latest reply, its recent tool
    /// calls, and what git says about its worktree.
    pub fn status(&self, which: &str) -> Result<Value, String> {
        if let Some((native, session)) = self.find_native(which)? {
            return native.status(&session);
        }
        let s = self.find(which)?;
        let page = read_saved_entries(&s.saved.session_id, None, 100).map_err(|e| e.message)?;
        let reply = page.entries.iter().rev().find_map(|e| assistant_text(e));
        let calls: Vec<String> = page
            .entries
            .iter()
            .flat_map(tool_calls)
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let usage = &s.saved.usage;
        Ok(json!({
            "name": s.name,
            "backend": BACKEND,
            "session_id": s.saved.session_id,
            "repo": s.repo,
            "folder": s.saved.workspace,
            "state": s.state,
            "failure": (s.state == "failed").then(|| format!("{}: {}", s.saved.blocked, s.saved.last_reason)),
            "model": s.saved.model,
            "effort": s.saved.reasoning_effort,
            "last_saved": ago(s.saved.modified_at_ms),
            "tokens": {"input": usage.input_tokens, "output": usage.output_tokens},
            "last_reply": reply.map(|r| clip(&r, REPLY)),
            "recent_tool_calls": calls,
            "git": repos::facts(Path::new(&s.saved.workspace)),
        }))
    }

    /// Read pages back through a Session's history, newest last, from `before` when given.
    pub fn read(&self, which: &str, before: Option<u64>) -> Result<Value, String> {
        if let Some((native, session)) = self.find_native(which)? {
            return native.read(&session, before);
        }
        let s = self.find(which)?;
        let page = read_saved_entries(&s.saved.session_id, before, 30).map_err(|e| e.message)?;
        let mut lines: Vec<String> = Vec::new();
        let mut size = 0;
        let mut first = page.start + page.entries.len() as u64;
        for entry in page.entries.iter().rev() {
            let line = describe(entry);
            if line.is_empty() {
                first = entry.index;
                continue;
            }
            if size + line.len() > READ && !lines.is_empty() {
                break;
            }
            size += line.len();
            lines.push(line);
            first = entry.index;
        }
        lines.reverse();
        Ok(json!({
            "name": s.name,
            "backend": BACKEND,
            "session_id": s.saved.session_id,
            "repo": s.repo,
            "history": lines,
            "before": (first > 0).then_some(first),
        }))
    }

    /// Start_native starts a Claude Code session on `task` in a new worktree of `repo`.
    pub fn start_native(
        &self,
        repo: &str,
        name: &str,
        task: &str,
        model: &str,
        effort: &str,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        self.require_session_mutations()?;
        let native = self.native().ok_or(
            "This chat's coding tools do not support Claude Code; use a new chat for that backend",
        )?;
        session_name(name)?;
        if task.trim().is_empty() {
            return Err("the task is empty".into());
        }
        native.start(repo, name, task, model, effort, cancelled)
    }

    /// Start makes a worktree on a new branch `name` in `repo`, starts a Session there with
    /// the resolved CLI settings, and gives it `task`.
    pub fn start(
        &self,
        repo: &str,
        name: &str,
        task: &str,
        model: &str,
        effort: &str,
    ) -> Result<(Value, Begun), String> {
        self.require_session_mutations()?;
        session_name(name)?;
        let (model, effort) = resolve(model, effort)?;
        if task.trim().is_empty() {
            return Err("the task is empty".into());
        }
        let worktree = repos::add_worktree(&self.data, repo, name)?;
        let args: Vec<OsString> = vec![
            "serve".into(),
            "--workspace".into(),
            worktree.clone().into(),
            "--model".into(),
            model.as_str().into(),
            "--reasoning-effort".into(),
            effort.as_str().into(),
        ];
        let started = self
            .launch(&args, &format!("{}-{name}", repo.replace('/', "-")))
            .and_then(|id| self.send_to(&id, task, NOTE).map(|run| (id, run)));
        let (id, run) = match started {
            Ok(started) => started,
            Err(e) => {
                repos::remove_worktree(&self.data, repo, name);
                return Err(e);
            }
        };
        let begun = Begun {
            name: name.into(),
            run,
        };
        let data = json!({"name": name, "backend": BACKEND, "repo": repo, "session_id": id, "model": model, "effort": effort, "branch": name, "state": "working"});
        Ok((data, begun))
    }

    /// Send gives a coding Session a new message, starting its process if it has none. A
    /// message sent while it works waits for the Run in progress.
    pub fn send(
        &self,
        which: &str,
        message: &str,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        self.require_session_mutations()?;
        if let Some((native, session)) = self.find_native(which)? {
            return native.send(&session, message, cancelled);
        }
        let s = self.find(which)?;
        self.serve(&s)?;
        let run = self.send_to(&s.saved.session_id, message, NOTE)?;
        let begun = Begun {
            name: s.name.clone(),
            run,
        };
        let data = json!({"name": s.name, "backend": BACKEND, "session_id": s.saved.session_id, "state": "working"});
        Ok((data, begun))
    }

    /// Send_from_view gives an attachable Session a message the user typed while watching it,
    /// starting its process if it has none, and says whether it waits behind a working turn.
    pub(crate) fn send_from_view(
        &self,
        s: &Listed,
        request_id: &str,
        text: &str,
    ) -> Result<bool, reagent::session_api::ApiError> {
        let unavailable = |message: String| reagent::session_api::ApiError {
            code: "unavailable",
            message,
        };
        self.serve(s).map_err(unavailable)?;
        let id = &s.saved.session_id;
        let queued = call::<SessionSnapshot>(id, &Request::GetSnapshot)?
            .active_conversation_run
            .is_some();
        let request = Request::SendMessage {
            request_id: request_id.into(),
            text: text.into(),
            note: Some(VIEW_NOTE.into()),
        };
        call::<CommandInfo>(id, &request)?;
        Ok(queued)
    }

    /// Attachable finds the Session with exactly this ID if Covalent launched it here with
    /// re:agent, in a worktree of its own; nothing else may be watched or answered from a view.
    pub(crate) fn attachable(&self, id: &str) -> Option<Listed> {
        let id_like = id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !id_like {
            return None;
        }
        let saved = saved_sessions().ok()?;
        let saved = saved.into_iter().find(|s| s.session_id == id)?;
        let listed = self.listed(saved)?;
        (!listed.repo.is_empty()).then_some(listed)
    }

    /// Ask puts a question to a coding Session's model about its own work, without tools and
    /// without interrupting it, and returns the answer.
    pub fn ask(&self, which: &str, question: &str) -> Result<Value, String> {
        self.require_session_mutations()?;
        if let Some((native, session)) = self.find_native(which)? {
            return native.ask(&session, question);
        }
        let s = self.find(which)?;
        self.serve(&s)?;
        let id = &s.saved.session_id;
        let request = Request::Ask {
            request_id: reagent::types::new_id(),
            question: question.into(),
        };
        let run = call::<CommandInfo>(id, &request)
            .map_err(|e| e.message)?
            .run
            .ok_or("the question was admitted without a Run")?;
        let info = call::<RunInfo>(id, &Request::WaitRun { run }).map_err(|e| e.message)?;
        let result = info.result.ok_or("the question ended without an answer")?;
        if result.status != "completed" {
            return Err(format!(
                "the question ended with {}: {}",
                result.status, result.reason
            ));
        }
        Ok(json!({"name": s.name, "answer": String::from_utf8_lossy(&result.reply)}))
    }

    /// Stop cancels the Run a coding Session is working on and waits until it has stopped.
    pub fn stop(&self, which: &str, cancelled: &AtomicBool) -> Result<Value, String> {
        self.require_session_mutations()?;
        if let Some((native, session)) = self.find_native(which)? {
            return native.stop(&session, cancelled);
        }
        let s = self.find(which)?;
        let id = &s.saved.session_id;
        let Ok(snapshot) = call::<SessionSnapshot>(id, &Request::GetSnapshot) else {
            return Ok(json!({"name": s.name, "state": s.state, "note": "it was not working"}));
        };
        let runs: Vec<_> = snapshot
            .live_runs
            .into_iter()
            .filter(|r| r.kind == RunKind::Conversation && r.state != RunState::Terminal)
            .map(|r| r.run)
            .collect();
        for run in &runs {
            call::<RunInfo>(id, &Request::CancelRun { run: run.clone() }).map_err(|e| e.message)?;
        }
        let mut unknown = false;
        for run in runs {
            let info = call::<RunInfo>(id, &Request::WaitRun { run }).map_err(|e| e.message)?;
            unknown |= info
                .result
                .is_some_and(|r| r.reason.contains("effects are unknown"));
        }
        Ok(json!({"name": s.name, "state": "stopped", "effects_unknown": unknown}))
    }

    /// Sessions reads every saved Session that is not a Covalent chat.
    fn sessions(&self) -> Result<Vec<Listed>, String> {
        let saved = saved_sessions().map_err(|e| e.message)?;
        Ok(saved.into_iter().filter_map(|s| self.listed(s)).collect())
    }

    /// Listed names a saved Session, or is None for a Covalent chat.
    fn listed(&self, saved: SavedSession) -> Option<Listed> {
        if saved.origin == "covalent" {
            return None;
        }
        // re:agent saves canonical paths, so a symlinked data folder is compared as it resolves.
        let area = self.data.join("worktrees");
        let area = std::fs::canonicalize(&area).unwrap_or(area);
        let folder = PathBuf::from(&saved.workspace);
        let (name, repo) = match folder.strip_prefix(&area).ok().map(parts) {
            Some(Some((owner, repo, name))) => (name, format!("{owner}/{repo}")),
            _ => (
                folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                String::new(),
            ),
        };
        let state = state(&saved);
        Some(Listed {
            saved,
            name,
            repo,
            state,
        })
    }

    /// Exact stable IDs win. Names must be unique across both backends.
    fn find_native(&self, which: &str) -> Result<Option<(&Native, NativeSession)>, String> {
        let Some(backend) = self.native() else {
            return Ok(None);
        };
        let which = which.trim();
        let mut native = backend.find(which)?;
        if native.is_empty() {
            return Ok(None);
        }
        if let Some(i) = native.iter().position(|s| s.id == which) {
            return Ok(Some((backend, native.swap_remove(i))));
        }
        let legacy = self.sessions()?;
        if legacy.iter().any(|s| s.saved.session_id == which) {
            return Ok(None);
        }
        if native.len() == 1 && !legacy.iter().any(|s| s.matches(which)) {
            return Ok(native.pop().map(|session| (backend, session)));
        }
        Err(format!(
            "Several sessions match {which}; use the exact session_id from session_list"
        ))
    }

    /// Find picks one re:agent Session by its name, `repo/name`, or Session ID.
    fn find(&self, which: &str) -> Result<Listed, String> {
        let which = which.trim();
        let mut found: Vec<Listed> = self
            .sessions()?
            .into_iter()
            .filter(|s| s.matches(which))
            .collect();
        if let Some(i) = found.iter().position(|s| s.saved.session_id == which) {
            return Ok(found.swap_remove(i));
        }
        match found.len() {
            0 => Err(format!(
                "there is no re:agent session named {which}; session_list names them"
            )),
            1 => Ok(found.into_iter().next().unwrap()),
            // Only the Session ID tells apart Sessions started outside Covalent in like-named folders.
            _ => Err(format!(
                "several sessions are named {which}; give one's session ID instead: {}",
                found
                    .iter()
                    .map(|s| format!(
                        "{} (in {}, saved {})",
                        s.saved.session_id,
                        s.saved.workspace,
                        ago(s.saved.modified_at_ms)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Serve makes sure a Session has a process listening, starting one if it has none.
    fn serve(&self, s: &Listed) -> Result<(), String> {
        let id = &s.saved.session_id;
        if call::<SessionSnapshot>(id, &Request::GetSnapshot).is_ok() {
            return Ok(());
        }
        if s.saved.open {
            return Err(format!(
                "{} is open somewhere else, such as a terminal, so it cannot be reached from here",
                s.name
            ));
        }
        let args: Vec<OsString> = vec!["serve".into(), "--resume".into(), id.into()];
        self.launch(&args, id).map(|_| ())
    }

    /// Launch starts a detached re:agent process with `args` and returns the Session ID it
    /// names once it listens. Its stderr is kept in `coding-logs/<log>.log`.
    pub(crate) fn launch(&self, args: &[OsString], log: &str) -> Result<String, String> {
        let logs = self.data.join("coding-logs");
        std::fs::create_dir_all(&logs).map_err(|e| format!("make {}: {e}", logs.display()))?;
        let path = logs.join(format!("{log}.log"));
        let stderr = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("open {}: {e}", path.display()))?;
        let mut child = Command::new(&self.launcher[0])
            .args(&self.launcher[1..])
            .args(args)
            .args(["--idle-exit", &self.idle_exit])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(stderr)
            // Its own process group, so a signal meant for Covalent does not reach it.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("start re:agent: {e}"))?;
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // The ready line is the first that parses; anything printed before it is skipped.
            let ready = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .find_map(|line| {
                    let value: Value = serde_json::from_str(&line).ok()?;
                    value["session_id"].as_str().map(str::to_owned)
                });
            let _ = tx.send(ready);
        });
        let ready = rx.recv_timeout(Duration::from_secs(60));
        // The process outlives this call; a thread reaps it when it exits.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        match ready {
            Ok(Some(id)) => Ok(id),
            _ => Err(format!(
                "re:agent did not start; its log is {}: {}",
                path.display(),
                last_line(&path)
            )),
        }
    }

    fn send_to(&self, id: &str, text: &str, note: &str) -> Result<RunRef, String> {
        let request = Request::SendMessage {
            request_id: reagent::types::new_id(),
            text: text.into(),
            note: Some(note.into()),
        };
        call::<CommandInfo>(id, &request)
            .map_err(|e| e.message)?
            .run
            .ok_or_else(|| "the message was admitted without a Run".into())
    }

    /// Ended waits until a turn that a tool started ends, and says how, as a chat's notice
    /// should. A turn the user stopped needs no notice.
    pub fn ended(&self, begun: &Begun) -> Option<Ended> {
        let session = &begun.run.session.session_id;
        if session.starts_with("native-") {
            return self.native.ended(session, begun.run.run_id.parse().ok()?);
        }
        let run = Request::WaitRun {
            run: begun.run.clone(),
        };
        describe_end(begun, call::<RunInfo>(session, &run).ok())
    }
}

fn describe_end(begun: &Begun, info: Option<RunInfo>) -> Option<Ended> {
    let ended = info
        .filter(|info| {
            info.run == begun.run
                && info.kind == RunKind::Conversation
                && info.state == RunState::Terminal
        })
        .and_then(|info| info.result);
    let name = &begun.name;
    let (outcome, text) = match ended {
        Some(r) if r.status == "cancelled" => return None,
        Some(r) if r.status == "completed" => {
            return Some(Ended::reported(
                BACKEND,
                name,
                &String::from_utf8_lossy(&r.reply),
            ));
        }
        Some(r) => (
            Outcome::Failed,
            format!(
                "re:agent session {name} ended with {}: {}",
                r.status, r.reason
            ),
        ),
        None => (
            Outcome::Unknown,
            format!("re:agent session {name} stopped answering before its task ended"),
        ),
    };
    Some(Ended {
        outcome,
        text,
        reply: None,
    })
}

/// State says what a saved Session is doing in one word.
fn state(s: &SavedSession) -> &'static str {
    let mid_run = matches!(s.phase.as_str(), "model" | "accepted" | "tool");
    let live = s.open
        && call::<SessionSnapshot>(&s.session_id, &Request::GetSnapshot).is_ok_and(|snapshot| {
            snapshot
                .live_runs
                .iter()
                .any(|r| r.kind == RunKind::Conversation && r.state != RunState::Terminal)
        });
    if live || (mid_run && s.open) {
        return "working";
    }
    if mid_run {
        return "interrupted";
    }
    if !s.blocked.is_empty() {
        return "failed";
    }
    if s.last_status == "cancelled" {
        return "stopped";
    }
    "waiting"
}

/// Parts reads `<owner>/<repo>/<session>` from a path inside the worktree area.
fn parts(relative: &Path) -> Option<(String, String, String)> {
    let parts: Vec<String> = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    match parts.as_slice() {
        [owner, repo, name] => Some((owner.clone(), repo.clone(), name.clone())),
        _ => None,
    }
}

/// Session_name accepts a name that is also a fine branch and folder name, and short to say.
fn session_name(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !valid {
        return Err(format!(
            "{name:?} is not a session name: use up to 40 lowercase letters, digits and hyphens"
        ));
    }
    Ok(())
}

/// Use the same resolver as `reagent serve` for both the read-back and the launch.
/// The CLI passes an empty model and `auto` effort when the flags are absent. Keep
/// Covalent's catalog checks: some providers defer invalid efforts until the first request.
pub fn resolve(model: &str, effort: &str) -> Result<(String, String), String> {
    reagent::provider::validate_environment()?;
    let mut config = json!({"model": model, "reasoning_effort": effort});
    let configured = reagent::provider::configure(&mut config);
    let model = config["model"]
        .as_str()
        .ok_or("re:agent did not resolve a model")?;
    let info = reagent::catalog::model_info(model);
    if info.is_null() {
        return Err(format!("{model:?} is not a model in re:agent's catalog"));
    }
    configured.map_err(|error| format!("Cannot configure re:agent for {model}: {error}"))?;
    let effort = config["reasoning_effort"]
        .as_str()
        .ok_or("re:agent did not resolve an effort")?;
    let efforts: Vec<&str> = info["efforts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let listed = if efforts.is_empty() {
        effort.is_empty()
    } else {
        efforts.contains(&effort)
    };
    if !listed {
        return Err(format!(
            "{model} takes the efforts {}, not {effort:?}",
            efforts.join(", ")
        ));
    }
    Ok((model.to_owned(), effort.to_owned()))
}

fn text(bytes: &ContentBytes) -> String {
    String::from_utf8_lossy(&bytes.bytes).into_owned()
}

fn assistant_text(entry: &EntryView) -> Option<String> {
    let EntryContent::Assistant { blocks, .. } = &entry.content else {
        return None;
    };
    let words: Vec<String> = blocks
        .iter()
        .filter_map(|b| match b {
            BlockView::Text { text: t, .. } => Some(text(t)),
            _ => None,
        })
        .filter(|t| !t.trim().is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join("\n"))
}

fn tool_calls(entry: &EntryView) -> Vec<String> {
    let EntryContent::Assistant { blocks, .. } = &entry.content else {
        return vec![];
    };
    blocks
        .iter()
        .filter_map(|b| match b {
            BlockView::ToolCall {
                name, arguments, ..
            } => Some(format!("{}({})", text(name), clip(&text(arguments), 120))),
            _ => None,
        })
        .collect()
}

/// Describe writes one Entry as a line of history the chat model can read.
fn describe(entry: &EntryView) -> String {
    match &entry.content {
        EntryContent::User {
            text: t, source, ..
        } => {
            let who = if text(source).is_empty() {
                "user"
            } else {
                "harness"
            };
            format!("{who}: {}", clip(&text(t), 1500))
        }
        EntryContent::Assistant { .. } => {
            let mut parts: Vec<String> = assistant_text(entry)
                .map(|t| vec![format!("assistant: {}", clip(&t, 1500))])
                .unwrap_or_default();
            parts.extend(
                tool_calls(entry)
                    .into_iter()
                    .map(|c| format!("tool call: {c}")),
            );
            parts.join("\n")
        }
        EntryContent::Tool { name, outcome, .. } => {
            let result = if outcome.ok {
                "ok".to_owned()
            } else {
                format!("failed: {}", clip(&text(&outcome.message), 200))
            };
            format!("tool result {}: {result}", text(name))
        }
        EntryContent::Summary { text: t } => format!("summary: {}", clip(&text(t), 1500)),
        EntryContent::Shell { command, .. } => format!("user shell: {}", clip(&text(command), 200)),
        _ => String::new(),
    }
}

fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// Ago says how long ago a time was, the way it would be said.
fn ago(ms: u64) -> String {
    let now = crate::chats::now_ms().max(0) as u64;
    let minutes = now.saturating_sub(ms) / 60_000;
    match minutes {
        0 => "just now".into(),
        1 => "a minute ago".into(),
        2..60 => format!("{minutes} minutes ago"),
        60..2880 => format!("{} hours ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

fn last_line(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            text.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    const CHILD: &str = "COVALENT_CODING_TEST_ROOT";

    #[test]
    fn notice_keeps_the_next_step_and_the_original_reply_separate() {
        let reply = format!("\n{}\n\nNext: Try signing in.\nDetails…", "💬".repeat(100));
        let notice = Ended::reported(BACKEND, "login", &reply);
        assert!(notice.text.ends_with("… Next: Try signing in."));
        assert!(!notice.text.contains("Details"));
        assert_eq!(notice.reply.as_deref(), Some(reply.as_str()));
        let empty = Ended::reported(BACKEND, "login", " \n\t");
        assert_eq!(empty.outcome, Outcome::Unknown);
        assert!(empty.reply.is_none());
    }

    /// Reagent is how these tests run a coding Session: the test binary, started with
    /// `-- ARGS`, hands ARGS to re:agent's command line as `covalent reagent` would.
    #[test]
    fn reagent() {
        let args: Vec<OsString> = std::env::args_os()
            .skip_while(|arg| arg != "--")
            .skip(1)
            .collect();
        if args.is_empty() {
            return;
        }
        std::process::exit(reagent::cli::main_os(args));
    }

    fn read_request(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut header = vec![];
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
        }
        let size = String::from_utf8(header)
            .unwrap()
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; size];
        stream.read_exact(&mut body).unwrap();
        String::from_utf8(body).unwrap()
    }

    /// Answer plays the coding model: a request naming HOLD_ME (and no later FOLLOW_UP) is
    /// held open until the client goes away or the test releases the fixture. A request
    /// naming ASK_ME is answered as a question, one whose latest words are
    /// `CONSENT_FIXTURE NAME` asks for the folder NAME in the root, and normal coding turns get
    /// "Done." (plus some detail for the second routing test turn).
    fn answer(mut stream: TcpStream, stop: &AtomicBool, release_hold: &Path) {
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = read_request(&mut stream);
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
        );
        // Only the chat model advertises the host tools used in the routing test.
        let request: Value = serde_json::from_str(&body).unwrap();
        let inputs = request["input"].as_array();
        let last = inputs.and_then(|input| input.last());
        let user_texts = || {
            inputs
                .into_iter()
                .flatten()
                .filter(|input| input["role"] == "user")
                .filter_map(|input| input["content"][0]["text"].as_str())
        };
        let call = match last.map(Value::to_string).unwrap_or_default().as_str() {
            input if input.contains("START_TEST_SESSION") => Some((
                "session_start",
                json!({"repo":"me/proj","name":"fix-it","task":"first","model":"gpt-6.1-sol","effort":"high"}),
            )),
            input if input.contains("HOLD_TEST_SESSION") => Some((
                "session_send",
                json!({"session":"fix-it","message":"HOLD_ME"}),
            )),
            input if input.contains("SEND_TEST_SESSION") => Some((
                "session_send",
                json!({"session":"fix-it","message":"SECOND_TEST_TURN"}),
            )),
            input if input.contains("LIST_TEST_SESSIONS") => Some(("session_list", json!({}))),
            input if input.contains("CONSENT_FIXTURE ") => {
                let (_, rest) = input.split_once("CONSENT_FIXTURE ").unwrap();
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                let root = release_hold.parent().unwrap();
                Some(("request_workspace_access", json!({"path": root.join(name)})))
            }
            _ => last
                .and_then(|input| input["content"][0]["text"].as_str())
                .and_then(|text| text.split_once(' '))
                .and_then(|(command, target)| {
                    let name = match command {
                        "STOP_TEST_SESSION" => "session_stop",
                        "STATUS_TEST_SESSION" => "session_status",
                        "READ_TEST_SESSION" => "session_read",
                        _ => return None,
                    };
                    Some((name, json!({"session":target})))
                }),
        };
        if let Some((name, args)) = call {
            let advertised = request["tools"].as_array().is_some_and(|tools| {
                tools
                    .iter()
                    .any(|tool| tool["type"] == "function" && tool["name"] == name)
            });
            if advertised {
                let id = reagent::types::new_id();
                let call = json!({"type":"function_call","id":format!("fc_{id}"),"call_id":format!("call_{id}"),"name":name,"arguments":args.to_string(),"status":"completed"});
                response(&mut stream, json!([call]));
                return;
            }
        }
        let text = if body.contains("ASK_ME") {
            "Still working on it."
        } else if user_texts().any(|text| text.contains("HOLD_ME"))
            && !user_texts().any(|text| text.contains("FOLLOW_UP"))
        {
            while !release_hold.exists() {
                if stop.load(Ordering::Acquire) || stream.write_all(b": held\n\n").is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            "Done."
        } else if last.is_some_and(|line| line.to_string().contains("SECOND_TEST_TURN")) {
            "Tests pass.\nNext: Try signing in.\n\nThe full coding reply contains this detail."
        } else {
            "Done."
        };
        response(
            &mut stream,
            json!([{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]),
        );
    }

    fn response(stream: &mut TcpStream, output: Value) {
        let response = json!({"id":"fixture","status":"completed","model":"gpt-6.1-sol","output":output,"usage":{"input_tokens":11,"output_tokens":3}});
        let event = json!({"type":"response.completed","response":response});
        let _ = write!(stream, "event: response.completed\ndata: {event}\n\n");
    }

    /// Isolated reruns a test in a child process with its own HOME under /tmp, which keeps
    /// socket paths short enough for macOS, against a loopback server playing the model.
    pub(crate) fn isolated(name: &str) -> Option<PathBuf> {
        if let Some(root) = std::env::var_os(CHILD) {
            return Some(root.into());
        }
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let stop = stop.clone();
            let release_hold = root.path().join("release-held-model");
            std::thread::spawn(move || {
                let mut answers = vec![];
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            let stop = stop.clone();
                            let release_hold = release_hold.clone();
                            answers.push(std::thread::spawn(move || {
                                answer(stream, &stop, &release_hold)
                            }));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(2)),
                    }
                }
                for answer in answers {
                    answer.join().unwrap();
                }
            })
        };
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, root.path())
            .env("HOME", root.path())
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env("OPENAI_API_KEY", "offline-coding-fixture")
            .env("REAGENT_OPENAI_BASE_URL", &endpoint)
            .env("REAGENT_OPENAI_AUTH", "key")
            .env_remove("API_PROXY_URL")
            .env("GIT_CONFIG_GLOBAL", root.path().join("gitconfig"))
            .output()
            .unwrap();
        stop.store(true, Ordering::Release);
        server.join().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        None
    }

    fn git(dir: &Path, args: &[&str]) {
        repos::run("git", args, dir, Duration::from_secs(30)).unwrap();
    }

    #[test]
    fn a_claude_code_session_that_never_started_takes_no_message_or_question() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("covalent.db");
        crate::store::Store::open(&db).unwrap();
        let registry = crate::store::NativeStore::open(&db).unwrap();
        for (id, label, repo) in [
            ("native-demo", "covalent-a", "me/repo"),
            ("native-other", "covalent-b", "other/repo"),
        ] {
            registry
                .reserve(id, label, repo, "ship", &[0; 32], "opus", "high")
                .unwrap();
        }
        let coding = Coding::new(dir.path().into());
        let go = AtomicBool::new(false);
        for which in ["native-demo", "me/repo/ship"] {
            assert!(coding
                .ask(which, "progress?")
                .unwrap_err()
                .contains("has not started"));
            let Err(message) = coding.send(which, "continue", &go) else {
                panic!("a session that never started took a message")
            };
            assert!(message.contains("is preparing"), "{message}");
        }
        assert!(coding
            .ask("ship", "progress?")
            .unwrap_err()
            .contains("exact session_id"));
        let listed = coding.list().unwrap();
        let native = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["backend"] == "claude-code")
            .count();
        assert_eq!(native, 2);
    }

    /// Coding keeps its area in `root/data`, where `me/proj` is already cloned from a local
    /// origin, and runs coding Sessions as this test binary.
    pub(crate) fn coding(root: &Path) -> Coding {
        std::fs::write(
            root.join("gitconfig"),
            "[user]\n\tname = Test\n\temail = test@example.com\n[init]\n\tdefaultBranch = main\n",
        )
        .unwrap();
        let seed = root.join("seed");
        std::fs::create_dir(&seed).unwrap();
        git(&seed, &["init", "-q"]);
        std::fs::write(seed.join("README.md"), "proj\n").unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-q", "-m", "first"]);
        git(root, &["clone", "-q", "--bare", "seed", "origin.git"]);
        let data = root.join("data");
        let clone = repos::clone_path(&data, "me", "proj");
        std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
        git(
            root,
            &["clone", "-q", "origin.git", clone.to_str().unwrap()],
        );
        let exe = std::env::current_exe().unwrap();
        Coding {
            native: Native::new(data.clone()),
            chat_schema: ChatToolSchema::Native,
            data,
            launcher: [
                exe.as_os_str(),
                "--exact".as_ref(),
                "coding::tests::reagent".as_ref(),
                "--nocapture".as_ref(),
                "-q".as_ref(),
                "--".as_ref(),
            ]
            .map(OsString::from)
            .into(),
            idle_exit: "2s".into(),
        }
    }

    pub(crate) fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn each_coding_turn_notifies_the_chat_that_issued_its_tool_call() {
        use crate::chats::{Chats, Event, Launch};
        use crate::store::Store;

        let Some(root) =
            isolated("coding::tests::each_coding_turn_notifies_the_chat_that_issued_its_tool_call")
        else {
            return;
        };
        let coding = coding(&root);
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            images: false,
            mcp_servers: Vec::new(),
        };
        let store = Store::open(&root.join("covalent.db")).unwrap();
        let chats = Chats::with_coding(store, launch, coding.clone());
        let a = chats.create(None, None).unwrap().id;
        let b = chats.create(None, None).unwrap().id;
        let mut events = chats.subscribe();
        let mut both = Vec::new();
        for (chat, prompt) in [(&a, "START_TEST_SESSION"), (&b, "SEND_TEST_SESSION")] {
            chats.send(chat, prompt, prompt, false, &[]).unwrap();
            eventually("one normal chat reply and a coding notice", || {
                let rows = chats.get(chat).unwrap().1;
                rows.len() == 3 && rows.iter().all(|r| r.status == "complete")
            });
            let rows = chats.get(chat).unwrap().1;
            assert!(rows.iter().all(|row| &row.chat_id == chat));
            // The watcher can record a notice before or after the chat's pair is stored.
            let (notices, turn): (Vec<_>, Vec<_>) =
                rows.iter().partition(|row| row.role == "notice");
            let [user, reply] = turn.as_slice() else {
                panic!("expected one chat turn: {rows:?}");
            };
            let [notice] = notices.as_slice() else {
                panic!("expected one coding notice: {rows:?}");
            };
            assert_eq!(user.role, "user");
            assert_eq!(user.id, prompt);
            assert_eq!(user.text, prompt);
            assert_eq!(reply.role, "assistant");
            assert_eq!(reply.text, "Done.");
            assert!(notice.has_coding_reply);
            let expected = if chat == &a {
                assert_eq!(notice.text, "re:agent session fix-it reports: Done.");
                "Done."
            } else {
                assert_eq!(
                    notice.text,
                    "re:agent session fix-it reports: Tests pass. Next: Try signing in."
                );
                "Tests pass.\nNext: Try signing in.\n\nThe full coding reply contains this detail."
            };
            assert_eq!(chats.coding_reply(chat, &notice.id).unwrap(), expected);
            both.push(notice.id.clone());
        }
        assert_ne!(both[0], both[1]);
        assert_eq!(chats.get(&a).unwrap().1.len(), 3);
        let mut routed = Vec::new();
        eventually("two notice events", || {
            while let Ok(event) = events.try_recv() {
                if let Event::Admitted { chat_id, messages } = event {
                    if let [notice] = &messages[..] {
                        routed.push((chat_id, notice.id.clone()));
                    }
                }
            }
            routed.len() >= 2
        });
        assert_eq!(routed.len(), 2);
        assert!(routed.contains(&(a.clone(), both[0].clone())));
        assert!(routed.contains(&(b.clone(), both[1].clone())));
        assert!(chats.coding_reply(&b, &both[0]).is_err());
        let done = chats.coding_status().unwrap();
        assert!(!done[&b].active);
        assert_eq!(done[&b].reply_ids, [both[1].clone()]);

        chats
            .send(&b, "held", "HOLD_TEST_SESSION", false, &[])
            .unwrap();
        eventually("active coding in its issuing chat", || {
            let statuses = chats.coding_status().unwrap();
            statuses[&b].active && coding.status("fix-it").unwrap()["state"] == "working"
        });
        let active = chats.coding_status().unwrap();
        assert!(active[&b].active);
        assert!(!active[&a].active);
        assert_eq!(active[&b].reply_ids, [both[1].clone()]);
        coding.stop("fix-it", &AtomicBool::new(false)).unwrap();
        eventually("the stopped watch to clear", || {
            !chats.coding_status().unwrap()[&b].active
        });
        assert_eq!(
            chats.coding_status().unwrap()[&b].reply_ids,
            [both[1].clone()]
        );
        assert_eq!(
            chats
                .get(&b)
                .unwrap()
                .1
                .iter()
                .filter(|row| row.role == "notice")
                .count(),
            1
        );
        // Let the fixture's daemon exit before its isolated HOME is removed.
        let id = coding.find("fix-it").unwrap().saved.session_id;
        eventually("the coding session to go idle", || {
            !saved_sessions()
                .unwrap()
                .iter()
                .any(|s| s.session_id == id && s.open)
        });
    }

    #[test]
    fn a_coding_session_works_answers_stops_and_resumes_in_its_own_worktree() {
        let Some(root) = isolated(
            "coding::tests::a_coding_session_works_answers_stops_and_resumes_in_its_own_worktree",
        ) else {
            return;
        };
        let coding = coding(&root);
        let refused = coding.start("me/proj", "Fix It", "HOLD_ME", "gpt-6.1-sol", "high");
        assert!(refused.unwrap_err().contains("not a session name"));
        let refused = coding.start("me/proj", "fix-it", "HOLD_ME", "gpt-6.1-sol", "loud");
        assert!(refused.unwrap_err().contains("efforts"));

        let (started, begun) = coding
            .start(
                "me/proj",
                "fix-it",
                "HOLD_ME and fix the test",
                "gpt-6.1-sol",
                "high",
            )
            .unwrap();
        assert_eq!(begun.name, "fix-it");
        assert_eq!(started["state"], "working");
        let worktree = repos::worktree_path(&coding.data, "me", "proj", "fix-it");
        assert_eq!(repos::facts(&worktree)["branch"], "fix-it");
        let again = coding.start("me/proj", "fix-it", "HOLD_ME", "gpt-6.1-sol", "high");
        assert!(again
            .unwrap_err()
            .contains("already has a session named fix-it"));

        eventually("the session to work", || {
            coding.status("fix-it").unwrap()["state"] == "working"
        });
        let listed = coding.list().unwrap();
        assert_eq!(listed["sessions"][0]["name"], "fix-it");
        assert_eq!(listed["sessions"][0]["repo"], "me/proj");

        let asked = coding
            .ask("me/proj/fix-it", "ASK_ME what is left?")
            .unwrap();
        assert_eq!(asked["answer"], "Still working on it.");

        assert_eq!(
            coding.stop("fix-it", &AtomicBool::new(false)).unwrap()["state"],
            "stopped"
        );
        assert_eq!(coding.ended(&begun), None, "a stopped Run needs no notice");
        let stopped = coding.status("fix-it").unwrap();
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["session_id"], started["session_id"]);
        assert_eq!(stopped["backend"], "re:agent");
        assert_eq!(stopped["git"]["pushed"], false);
        assert_eq!(stopped["git"]["commits_ahead_of_default_branch"], 0);

        let (_, follow_up) = coding
            .send("fix-it", "FOLLOW_UP: carry on", &AtomicBool::new(false))
            .unwrap();
        assert_eq!(
            coding.ended(&follow_up),
            Some(Ended {
                outcome: Outcome::Completed,
                text: "re:agent session fix-it reports: Done.".into(),
                reply: Some("Done.".into()),
            })
        );
        eventually("the follow-up to finish", || {
            let status = coding.status("fix-it").unwrap();
            status["state"] == "waiting" && status["last_reply"] == "Done."
        });
        let history = coding
            .read(stopped["session_id"].as_str().unwrap(), None)
            .unwrap();
        assert_eq!(history["session_id"], started["session_id"]);
        assert_eq!(history["backend"], "re:agent");
        let lines = history["history"].as_array().unwrap();
        assert!(lines
            .iter()
            .any(|l| l.as_str().unwrap().contains("HOLD_ME")));
        assert!(lines.iter().any(|l| l == "assistant: Done."));

        // Its process exits when idle; the next message starts another that resumes it.
        let id = started["session_id"].as_str().unwrap().to_owned();
        let open = || {
            saved_sessions()
                .unwrap()
                .iter()
                .any(|s| s.session_id == id && s.open)
        };
        eventually("the idle process to exit", || !open());
        assert_eq!(coding.status("fix-it").unwrap()["state"], "waiting");
        coding
            .send("fix-it", "FOLLOW_UP: once more", &AtomicBool::new(false))
            .unwrap();
        eventually("the resumed session to answer", || {
            let page = read_saved_entries(&id, None, 100).unwrap();
            page.entries
                .iter()
                .filter(|e| assistant_text(e).as_deref() == Some("Done."))
                .count()
                == 2
        });
        eventually("the resumed process to exit", || !open());
        assert!(
            coding.stop("fix-it", &AtomicBool::new(false)).unwrap()["note"] == "it was not working"
        );
        assert!(coding
            .status("nothing")
            .unwrap_err()
            .contains("no re:agent session named"));
    }

    #[test]
    fn sessions_in_like_named_folders_are_told_apart_by_session_id() {
        let Some(root) =
            isolated("coding::tests::sessions_in_like_named_folders_are_told_apart_by_session_id")
        else {
            return;
        };
        let coding = coding(&root);
        // Sessions started in a terminal, in two checkouts that share a folder name.
        let ids: Vec<String> = ["a", "b"]
            .map(|parent| {
                let folder = root.join(parent).join("re-agent");
                std::fs::create_dir_all(&folder).unwrap();
                let args: Vec<OsString> = vec!["serve".into(), "--workspace".into(), folder.into()];
                coding.launch(&args, parent).unwrap()
            })
            .into();

        let listed = coding.list().unwrap();
        let mut listed_ids: Vec<&str> = listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["name"] == "re-agent")
            .map(|s| s["session_id"].as_str().unwrap())
            .collect();
        listed_ids.sort();
        let mut expected: Vec<&str> = ids.iter().map(String::as_str).collect();
        expected.sort();
        assert_eq!(listed_ids, expected);

        let refused = coding.status("re-agent").unwrap_err();
        for id in &ids {
            assert!(refused.contains(id.as_str()), "{refused}");
            let status = coding.status(id).unwrap();
            assert_eq!(status["name"], "re-agent");
            assert!(status["folder"].as_str().unwrap().ends_with("re-agent"));
        }
        eventually("the idle processes to exit", || {
            saved_sessions()
                .unwrap()
                .iter()
                .all(|s| !ids.contains(&s.session_id) || !s.open)
        });
    }
}
