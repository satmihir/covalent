use crate::repos;
use reactor::{Harness, Labels, Permissions, Reactor, Spec, Workspace};
use reagent::session_api::{
    read_saved_entries, saved_sessions, BlockView, ContentBytes, EntryContent, EntryView, RunKind,
    RunRef, RunState, SavedEntryPage, SavedSession, SessionRef, SessionSnapshot,
};
use reagent::session_socket::{call, Request};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// LISTED bounds how many Sessions a list names, so it can be read aloud.
const LISTED: usize = 15;

/// REPLY bounds the reply text one status returns.
pub(crate) const REPLY: usize = 2000;

/// READ bounds the text one page of a Session's history returns.
pub(crate) const READ: usize = 12_000;

/// NOTE goes with every message a chat sends to a coding Session, which nobody is watching.
pub(crate) const NOTE: &str = "This message comes from Covalent, a chat the user may be speaking to from their phone; they are not watching this terminal. Work in this worktree on its own branch and commit your work there. Push and open a pull request only when asked, and never merge. Covalent watches the pull request itself: open it, then end your turn without waiting for its checks. Do the same when you push to it again. Use job_update as you start and when changing steps; set similar true only when the counted steps take about equally long. Use job_ask only for a choice belonging to the owner where a wrong guess would waste real work; continue independent work or end the turn. Use job_chart for measured figures over attempts or a comparison, and job_items for a list of things being worked through. Use job_finish just before your final reply. Start your final reply with two short plain lines for the chat notice: summarize the work, checks and gaps, then 'Next:' with a concrete next step or question. Put details afterward.";

/// UNWATCHED_NOTE went with messages before Covalent followed pull requests. It and the notes
/// below remain in saved histories.
const UNWATCHED_NOTE: &str = "This message comes from Covalent, a chat the user may be speaking to from their phone; they are not watching this terminal. Work in this worktree on its own branch and commit your work there. Push and open a pull request only when asked, and never merge. Use job_update as you start and when changing steps; set similar true only when the counted steps take about equally long. Use job_ask only for a choice belonging to the owner where a wrong guess would waste real work; continue independent work or end the turn. Use job_chart for measured figures over attempts or a comparison, and job_items for a list of things being worked through. Use job_finish just before your final reply. Start your final reply with two short plain lines for the chat notice: summarize the work, checks and gaps, then 'Next:' with a concrete next step or question. Put details afterward.";

/// CARD_NOTE went with messages before there were questions and charts.
const CARD_NOTE: &str =
    "This message comes from Covalent, a chat the user may be speaking to from \
    their phone; they are not watching this terminal. Work in this worktree on its own branch \
    and commit your work there. Push and open a pull request only when the message asks for \
    one, and never merge. They watch a card in the chat instead: if you have the tool \
    job_update, call it as you start and at each change of step, and if you have job_finish, \
    call it once just before your final reply. Start your final reply with two short plain \
    lines for the chat notice. First summarize what changed, checks and any gaps. Then write \
    'Next:' with one concrete suggested next step, or the question you need answered. Put \
    details afterward.";

/// OLD_NOTE went with the messages of sessions from before the card, whose history has it.
const OLD_NOTE: &str = "This message comes from Covalent, a chat the user may be speaking to from \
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
    merge. Covalent watches the pull request itself: open it, then end your turn without \
    waiting for its checks. Do the same when you push to it again.";
const UNWATCHED_VIEW_NOTE: &str =
    "This message comes from the user, typed in Covalent's live view of this session, \
    where they are watching your work. Work in this worktree on its own branch and commit your \
    work there. Push and open a pull request only when the message asks for one, and never \
    merge.";

/// BACKEND names re:agent Sessions in tool data, as Claude Code's say `CLAUDE_CODE`.
pub(crate) const BACKEND: &str = "re:agent";
pub(crate) const CLAUDE_CODE: &str = "claude-code";

/// CLAUDE_MODEL is what a Claude Code session runs unless the user names a model: the newest
/// Opus. Its effort is then Claude Code's own default for the model.
pub(crate) const CLAUDE_MODEL: &str = "opus";

/// UNWATCHED is how long a coding turn goes on with no Covalent running, so that stopping
/// Covalent for a while, or the machine it is updated on being slow, ends no work.
const UNWATCHED: Duration = Duration::from_secs(24 * 60 * 60);

/// Coding starts and reaches coding sessions, of re:agent or Claude Code, through reactor: each
/// works in a worktree Covalent makes, in a seat process of its own (this binary's
/// `reactor-seat` mode) that outlives Covalent. reactor starts, resumes, stops and follows
/// them; Covalent names them and tells its chats about them.
#[derive(Clone)]
pub struct Coding {
    /// data is Covalent's data folder, holding `repos/`, `worktrees/` and `reactor/`.
    pub data: PathBuf,
    config: reactor::Config,
    /// reactor is opened by the first call that needs it, and stays open.
    reactor: Arc<Mutex<Option<Reactor>>>,
    chat_schema: ChatToolSchema,
}

/// The coding tool contract that was verified for this chat opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChatToolSchema {
    /// Legacy chats were told only of re:agent sessions.
    Legacy,
    /// Native chats can also start and reach Claude Code sessions.
    Native,
    Unknown,
}

/// Begun is a Run that a tool started in a coding session, for its chat to watch.
#[derive(Clone, Debug)]
pub struct Begun {
    pub name: String,
    pub backend: &'static str,
    /// repo is `owner/name`, or empty for a session started outside Covalent.
    pub repo: String,
    /// title says what the user asked for, for the job's card.
    pub title: String,
    /// run names the agent's own session, and as its instance reactor's ID for that session.
    pub run: RunRef,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed,
    Unknown,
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

    /// Brief is the text without the session's name, for a card that already shows it.
    pub(crate) fn brief(&self) -> &str {
        let text = self
            .text
            .split_once(" session ")
            .map_or("", |(_, rest)| rest);
        let text = text
            .split_once(' ')
            .map_or(self.text.as_str(), |(_, rest)| rest);
        text.strip_prefix("reports: ").unwrap_or(text)
    }
}

/// Listed is one coding session as the tools name it.
pub(crate) struct Listed {
    pub(crate) saved: SavedSession,
    pub(crate) backend: &'static str,
    /// name is the worktree's branch for sessions Covalent started, else the folder's name.
    pub(crate) name: String,
    /// repo is `owner/name` for sessions Covalent started, else empty.
    pub(crate) repo: String,
    pub(crate) state: &'static str,
    /// seat is reactor's ID for a Claude Code session, whose history reactor keeps.
    seat: Option<String>,
    /// old_id is the ID chats knew a Claude Code session by before reactor ran it.
    old_id: Option<String>,
}

impl Listed {
    fn has_id(&self, which: &str) -> bool {
        self.saved.session_id == which || self.old_id.as_deref() == Some(which)
    }

    fn matches(&self, which: &str) -> bool {
        self.name == which
            || (!self.repo.is_empty() && format!("{}/{}", self.repo, self.name) == which)
            || self.has_id(which)
    }

    /// Page reads the session's history, ending before Entry `before`.
    fn page(&self, coding: &Coding, before: Option<u64>) -> Result<SavedEntryPage, String> {
        match &self.seat {
            Some(seat) => coding.reactor()?.read(seat, before).map_err(|e| e.message),
            None => read_saved_entries(&self.saved.session_id, before, 100).map_err(|e| e.message),
        }
    }
}

/// Claude_code is the Claude Code program: `COVALENT_CLAUDE_CODE`, or `claude` on the PATH.
pub(crate) fn claude_code() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("COVALENT_CLAUDE_CODE").filter(|v| !v.is_empty()) {
        return Some(named.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("claude"))
        .find(|program| program.is_file())
}

impl Coding {
    /// New runs coding sessions with this same binary. Nothing is opened or made yet.
    pub fn new(data: PathBuf) -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("covalent"));
        Self::with_seat(data, vec![exe.into(), "reactor-seat".into()])
    }

    /// With_seat runs coding sessions' processes with `seat`.
    fn with_seat(data: PathBuf, seat: Vec<OsString>) -> Self {
        let mut config = reactor::Config::new(data.join("reactor"), seat);
        config.unwatched_limit = UNWATCHED;
        if let Some(program) = claude_code() {
            config.claude.program = program.into();
        }
        Self {
            data,
            config,
            reactor: Arc::default(),
            chat_schema: ChatToolSchema::Native,
        }
    }

    /// Bind a tool handler to the backends declared by this chat's own schema.
    pub(crate) fn for_chat(&self, chat_schema: ChatToolSchema) -> Self {
        Self {
            chat_schema,
            ..self.clone()
        }
    }

    /// Reactor is the open reactor. The server opens it as it starts, so that sessions which
    /// went on without it are followed again at once.
    pub fn reactor(&self) -> Result<Reactor, String> {
        let mut held = self.reactor.lock().unwrap();
        if let Some(reactor) = &*held {
            return Ok(reactor.clone());
        }
        let reactor = Reactor::open(self.config.clone())
            .map_err(|e| format!("Covalent cannot run coding sessions: {}", e.message))?;
        self.adopt_old_claude(&reactor);
        *held = Some(reactor.clone());
        Ok(reactor)
    }

    /// Look up a workspace only in the already-open reactor, without opening or adopting sessions.
    pub(crate) fn known_workspace(&self, seat: &str) -> Option<PathBuf> {
        let reactor = self.reactor.lock().unwrap().clone()?;
        reactor.status(seat).ok().map(|info| info.workspace)
    }

    /// Adopt_old_claude hands reactor the Claude Code sessions Covalent ran itself before it
    /// had reactor, as `claude --bg`, once each. One that still has a process is left for the
    /// next start: two processes must not write one session.
    fn adopt_old_claude(&self, reactor: &Reactor) {
        let old = match old_claude(&self.data.join("covalent.db")) {
            Ok(old) => old,
            // A store that never had such sessions has no table of them.
            Err(_) => return,
        };
        let known = reactor.list(&Labels::new()).unwrap_or_default();
        let old: Vec<_> = old
            .into_iter()
            .filter(|(id, ..)| !known.iter().any(|s| s.labels.get("old_id") == Some(id)))
            .collect();
        if old.is_empty() {
            return;
        }
        let running = match running_claude(&self.config.claude.program) {
            Ok(running) => running,
            Err(e) => {
                eprintln!("covalent: earlier Claude Code sessions are not carried over yet: {e}");
                return;
            }
        };
        for (id, cli_id, worktree, model, effort) in old {
            if running.contains(&cli_id) || !Path::new(&worktree).is_dir() {
                continue;
            }
            let mut spec = self.spec(Harness::ClaudeCode, worktree.into(), model, effort);
            spec.labels.insert("old_id".into(), id.clone());
            if let Err(e) = reactor.adopt(spec, &cli_id) {
                eprintln!("covalent: carry over Claude Code session {id}: {e}");
            }
        }
    }

    /// Spec is how every coding session runs: it writes, runs commands and may use agents. It
    /// is not sandboxed. Claude Code may search the web, as it does by itself.
    fn spec(
        &self,
        harness: Harness,
        workspace: PathBuf,
        model: String,
        effort: Option<String>,
    ) -> Spec {
        let backend = match harness {
            Harness::Reagent => BACKEND,
            Harness::ClaudeCode => CLAUDE_CODE,
        };
        Spec {
            harness,
            workspace: Workspace::Existing(workspace),
            model,
            effort: effort.filter(|e| !e.is_empty()),
            instructions: None,
            permissions: Permissions {
                read_only: false,
                commands: true,
                web_search: harness == Harness::ClaudeCode,
                agents: true,
            },
            host_tools: crate::jobs::tools(),
            labels: Labels::from([("backend".into(), backend.into())]),
        }
    }

    pub(crate) fn require_session_mutations(&self) -> Result<(), String> {
        if self.chat_schema == ChatToolSchema::Unknown {
            return Err("Covalent could not verify this chat's coding tool schema. This chat can only read re:agent sessions; use a new chat to start, stop, send to, or ask a coding session.".into());
        }
        Ok(())
    }

    /// List names the newest coding sessions on this machine, working ones first, including
    /// re:agent ones started in a terminal; Covalent's own chats are left out.
    pub fn list(&self) -> Result<Value, String> {
        let mut sessions = self.sessions()?;
        sessions.sort_by_key(|s| (s.state != "working", u64::MAX - s.saved.modified_at_ms));
        let more = sessions.len().saturating_sub(LISTED);
        let rows: Vec<Value> = sessions
            .iter()
            .take(LISTED)
            .map(|s| {
                json!({
                    "name": s.name,
                    "backend": s.backend,
                    "session_id": s.saved.session_id,
                    "repo": s.repo,
                    "folder": s.saved.workspace,
                    "state": s.state,
                    "model": s.saved.model,
                    "last_saved": ago(s.saved.modified_at_ms),
                    "first_message": s.saved.first_message,
                })
            })
            .collect();
        Ok(json!({"sessions": rows, "more": more}))
    }

    /// Status describes one coding session: its state, its latest reply, its recent tool
    /// calls, and what git says about its worktree.
    pub fn status(&self, which: &str) -> Result<Value, String> {
        let s = self.find(which)?;
        let page = s.page(self, None)?;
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
        let failure = (s.state == "failed").then(|| match s.saved.blocked.as_str() {
            "" => format!("{}: {}", s.saved.last_status, s.saved.last_reason),
            blocked => format!("{blocked}: {}", s.saved.last_reason),
        });
        let mut status = json!({
            "name": s.name,
            "backend": s.backend,
            "session_id": s.saved.session_id,
            "repo": s.repo,
            "folder": s.saved.workspace,
            "state": s.state,
            "failure": failure,
            "model": s.saved.model,
            "effort": s.saved.reasoning_effort,
            "last_saved": ago(s.saved.modified_at_ms),
            "tokens": {"input": usage.input_tokens, "output": usage.output_tokens},
            "last_reply": reply.map(|r| clip(&r, REPLY)),
            "recent_tool_calls": calls,
            "git": repos::facts(Path::new(&s.saved.workspace)),
        });
        if s.old_id.is_some() {
            status["note"] = json!("Work from before Covalent moved this session to reactor is not in this status or session_read. The agent remembers it: use session_ask.");
        }
        // Only one process may write a Claude Code session, so not while its own runs.
        if s.backend == CLAUDE_CODE && !s.saved.open {
            status["open_in_terminal"] = json!(format!(
                "cd '{}' && claude --resume {}",
                s.saved.workspace, s.saved.session_id
            ));
        }
        Ok(status)
    }

    /// Read pages back through a session's history, newest last, from `before` when given.
    pub fn read(&self, which: &str, before: Option<u64>) -> Result<Value, String> {
        let s = self.find(which)?;
        let page = s.page(self, before)?;
        let mut lines: Vec<String> = Vec::new();
        let mut size = 0;
        let mut first = page.start + page.entries.len() as u64;
        for entry in page.entries.iter().rev().take(30) {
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
            "backend": s.backend,
            "session_id": s.saved.session_id,
            "repo": s.repo,
            "history": lines,
            "before": (first > 0).then_some(first),
        }))
    }

    /// Start makes a worktree on a new branch `name` in `repo`, starts a re:agent Session there
    /// with the resolved CLI settings, and gives it `task`.
    pub fn start(
        &self,
        repo: &str,
        name: &str,
        task: &str,
        model: &str,
        effort: &str,
    ) -> Result<(Value, Begun), String> {
        self.start_with_cancel(
            (repo, name, task, ""),
            model,
            effort,
            &AtomicBool::new(false),
        )
    }

    /// Start_with_cancel starts nothing once `cancelled`. `title` says what the user asked for
    /// in a few words; without it the task does.
    pub(crate) fn start_with_cancel(
        &self,
        (repo, name, task, title): (&str, &str, &str, &str),
        model: &str,
        effort: &str,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        self.require_session_mutations()?;
        session_name(name)?;
        let (model, effort) = resolve(model, effort)?;
        self.begin(
            Harness::Reagent,
            (repo, name, task, title),
            model,
            effort,
            cancelled,
        )
    }

    /// Start_claude is `start` for Claude Code, with the user's `model` and `effort` or the
    /// defaults where those are empty.
    pub fn start_claude(
        &self,
        (repo, name, task, title): (&str, &str, &str, &str),
        model: &str,
        effort: &str,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        self.require_session_mutations()?;
        if self.chat_schema != ChatToolSchema::Native {
            return Err("This chat's coding tools do not support Claude Code; use a new chat for that backend".into());
        }
        session_name(name)?;
        let model = if model.is_empty() {
            CLAUDE_MODEL
        } else {
            model
        };
        self.begin(
            Harness::ClaudeCode,
            (repo, name, task, title),
            model.into(),
            effort.into(),
            cancelled,
        )
    }

    fn begin(
        &self,
        harness: Harness,
        (repo, name, task, title): (&str, &str, &str, &str),
        model: String,
        effort: String,
        cancelled: &AtomicBool,
    ) -> Result<(Value, Begun), String> {
        if task.trim().is_empty() {
            return Err("the task is empty".into());
        }
        repos::repo(repo)?;
        if harness == Harness::ClaudeCode && claude_code().is_none() {
            return Err("Claude Code is not installed where Covalent runs: there is no `claude` on its PATH, and COVALENT_CLAUDE_CODE is not set".into());
        }
        let reactor = self.reactor()?;
        let worktree = repos::add_worktree(&self.data, repo, name)?;
        // The agent program names its folder by its real path, and sessions are found by it.
        let folder = worktree.canonicalize().unwrap_or(worktree);
        let spec = self.spec(harness, folder, model.clone(), Some(effort.clone()));
        let started = if cancelled.load(Ordering::Acquire) {
            Err("the reply was stopped before the session started".into())
        } else {
            reactor.start(spec).map_err(|e| e.message)
        };
        let started = started.and_then(|seat| {
            let result = if cancelled.load(Ordering::Acquire) {
                Err("the reply was stopped before the session started".into())
            } else {
                self.send_to(&reactor, &seat, name, task, title)
            };
            let result = if cancelled.load(Ordering::Acquire) {
                Err("the reply was stopped before the session started".into())
            } else {
                result
            };
            if result.is_err() {
                let _ = reactor.retire(&seat, false);
            }
            result
        });
        let begun = match started {
            Ok(begun) => begun,
            Err(e) => {
                repos::remove_worktree(&self.data, repo, name);
                return Err(e);
            }
        };
        let id = &begun.run.session.session_id;
        let effort = if effort.is_empty() {
            "default"
        } else {
            &effort
        };
        let data = json!({"name": name, "backend": begun.backend, "repo": repo, "session_id": id, "model": model, "effort": effort, "branch": name, "state": "working"});
        Ok((data, begun))
    }

    /// Send gives a coding session a new message, starting its process if it has none. A
    /// message sent while it works waits for the Run in progress.
    pub fn send(&self, which: &str, message: &str, title: &str) -> Result<(Value, Begun), String> {
        self.require_session_mutations()?;
        if message.trim().is_empty() {
            return Err(
                "the message is empty; provide an instruction for the coding session".into(),
            );
        }
        let s = self.find(which)?;
        Self::require_workspace(&s)?;
        let (reactor, seat) = self.reach(&s).map_err(|e| e.message)?;
        let begun = self.send_to(&reactor, &seat, &s.name, message, title)?;
        let viewable = self.attachable(&s.saved.session_id).is_some();
        let data = json!({"name": s.name, "backend": s.backend, "session_id": s.saved.session_id, "state": "working", "viewable": viewable});
        Ok((data, begun))
    }

    fn send_to(
        &self,
        reactor: &Reactor,
        seat: &str,
        name: &str,
        text: &str,
        title: &str,
    ) -> Result<Begun, String> {
        let run_id = reactor
            .send(seat, text, Some(NOTE))
            .map_err(|e| e.message)?;
        let info = reactor.status(seat).map_err(|e| e.message)?;
        let claude = info.labels.get("backend").is_some_and(|b| b == CLAUDE_CODE);
        Ok(Begun {
            name: name.into(),
            backend: if claude { CLAUDE_CODE } else { BACKEND },
            repo: self.named(&info.workspace.to_string_lossy()).1,
            title: if title.trim().is_empty() {
                text.into()
            } else {
                title.into()
            },
            run: RunRef {
                session: SessionRef {
                    session_id: info.agent_session.unwrap_or_default(),
                    instance_id: seat.into(),
                },
                run_id,
            },
        })
    }

    /// Steer gives the turn a session is in more guidance, which it reads once its current tool
    /// calls finish. It is None when that turn has ended, so that the guidance needs a turn of
    /// its own.
    pub(crate) fn steer(&self, run: &RunRef, message: &str) -> Result<Option<()>, String> {
        let steered = self
            .reactor()?
            .steer(&run.session.instance_id, &run.run_id, message);
        match steered {
            Ok(()) => Ok(Some(())),
            Err(e) if matches!(e.code.as_str(), "conflict" | "not_found") => Ok(None),
            Err(e) => Err(e.message),
        }
    }

    /// Stop_run stops the session a run is in. Unlike `stop` it reads no saved sessions, which
    /// takes seconds where there are hundreds.
    pub(crate) fn stop_run(&self, run: &RunRef) -> Result<(), String> {
        let reactor = self.reactor()?;
        reactor
            .stop(&run.session.instance_id)
            .map_err(|e| e.message)
    }

    /// Git reads the worktree of a session once its work ended.
    pub(crate) fn git(&self, session_id: &str) -> Value {
        self.find(session_id)
            .map_or(Value::Null, |s| repos::facts(Path::new(&s.saved.workspace)))
    }

    fn require_workspace(s: &Listed) -> Result<(), String> {
        if !Path::new(&s.saved.workspace).is_dir() {
            return Err(format!(
                "The coding session's workspace {} is missing or inaccessible; restore it before sending more work.",
                s.saved.workspace
            ));
        }
        Ok(())
    }

    /// Send_from_view gives an attachable Session a message the user typed while watching it,
    /// starting its process if it has none, and says whether it waits behind a working turn.
    pub(crate) fn send_from_view(
        &self,
        s: &Listed,
        request_id: &str,
        text: &str,
    ) -> Result<bool, reactor::Error> {
        Self::require_workspace(s).map_err(|message| reactor::Error {
            code: "unavailable".into(),
            message,
        })?;
        let (reactor, seat) = self.reach(s)?;
        let queued = reactor.status(&seat)?.state == reactor::State::Working;
        reactor.send_once(&seat, request_id, text, Some(VIEW_NOTE))?;
        Ok(queued)
    }

    /// Reach returns reactor and its ID for a session, which it takes over first if the session
    /// was started without it: by an earlier Covalent, or in a terminal.
    fn reach(&self, s: &Listed) -> Result<(Reactor, String), reactor::Error> {
        let unavailable = |message: String| reactor::Error {
            code: "unavailable".into(),
            message,
        };
        let reactor = self.reactor().map_err(unavailable)?;
        if let Some(seat) = &s.seat {
            return Ok((reactor, seat.clone()));
        }
        let id = &s.saved.session_id;
        let known = reactor.list(&Labels::new())?;
        if let Some(known) = known
            .into_iter()
            .find(|k| k.agent_session.as_deref() == Some(id))
        {
            return Ok((reactor, known.id));
        }
        let spec = self.spec(
            Harness::Reagent,
            PathBuf::from(&s.saved.workspace),
            s.saved.model.clone(),
            Some(s.saved.reasoning_effort.clone()),
        );
        match reactor.adopt(spec, id) {
            Ok(seat) => Ok((reactor, seat)),
            Err(e) if e.code == "busy" => Err(unavailable(format!(
                "{} is open somewhere else, such as a terminal, so it cannot be reached from here",
                s.name
            ))),
            Err(e) => Err(e),
        }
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

    /// Ask puts a question to a coding session's model about its own work, without tools and
    /// without interrupting it, and returns the answer.
    pub fn ask(&self, which: &str, question: &str) -> Result<Value, String> {
        if question.trim().is_empty() {
            return Err("The question is empty.".into());
        }
        self.require_session_mutations()?;
        let s = self.find(which)?;
        let (reactor, seat) = self.reach(&s).map_err(|e| e.message)?;
        let answer = reactor
            .ask(&seat, question)
            .map_err(|e| format!("the question ended with {}: {}", e.code, e.message))?;
        Ok(json!({"name": s.name, "answer": answer}))
    }

    /// Stop cancels what a coding session is working on, and what waits behind it, and returns
    /// once its process has ended. The next message starts it again.
    pub fn stop(&self, which: &str) -> Result<Value, String> {
        self.require_session_mutations()?;
        let s = self.find(which)?;
        let id = &s.saved.session_id;
        if s.state != "working" {
            return Ok(
                json!({"name": s.name, "session_id": id, "state": s.state, "note": "it was not working"}),
            );
        }
        let (reactor, seat) = self.reach(&s).map_err(|e| e.message)?;
        reactor.stop(&seat).map_err(|e| e.message)?;
        let unknown = reactor
            .saved(&seat)
            .ok()
            .flatten()
            .is_none_or(|saved| saved.last_reason.contains("effects are unknown"));
        Ok(
            json!({"name": s.name, "session_id": id, "state": "stopped", "effects_unknown": unknown}),
        )
    }

    /// Sessions reads every coding session this chat may know of.
    fn sessions(&self) -> Result<Vec<Listed>, String> {
        let saved = saved_sessions().map_err(|e| e.message)?;
        let mut sessions: Vec<Listed> = saved.into_iter().filter_map(|s| self.listed(s)).collect();
        if self.chat_schema == ChatToolSchema::Native {
            sessions.extend(self.claude_sessions()?);
        }
        Ok(sessions)
    }

    fn claude_sessions(&self) -> Result<Vec<Listed>, String> {
        let reactor = self.reactor()?;
        let labels = Labels::from([("backend".into(), CLAUDE_CODE.into())]);
        let mut sessions = Vec::new();
        for info in reactor.list(&labels).map_err(|e| e.message)? {
            // A session whose start failed was never used, and its worktree is gone.
            if info.state == reactor::State::Retired {
                continue;
            }
            let Some(saved) = reactor.saved(&info.id).map_err(|e| e.message)? else {
                continue;
            };
            let (name, repo) = self.named(&saved.workspace);
            sessions.push(Listed {
                state: claude_state(&saved),
                backend: CLAUDE_CODE,
                name,
                repo,
                saved,
                seat: Some(info.id),
                old_id: info.labels.get("old_id").cloned(),
            });
        }
        Ok(sessions)
    }

    /// Listed names a saved re:agent Session, or is None for a Covalent chat.
    fn listed(&self, saved: SavedSession) -> Option<Listed> {
        if saved.origin == "covalent" {
            return None;
        }
        let (name, repo) = self.named(&saved.workspace);
        Some(Listed {
            state: state(&saved),
            backend: BACKEND,
            name,
            repo,
            saved,
            seat: None,
            old_id: None,
        })
    }

    /// Named reads a session's name and repository from the folder it works in.
    fn named(&self, workspace: &str) -> (String, String) {
        // Agents save canonical paths, so a symlinked data folder is compared as it resolves.
        let area = self.data.join("worktrees");
        let area = std::fs::canonicalize(&area).unwrap_or(area);
        let folder = Path::new(workspace);
        match folder.strip_prefix(&area).ok().map(parts) {
            Some(Some((owner, repo, name))) => (name, format!("{owner}/{repo}")),
            _ => (
                folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                String::new(),
            ),
        }
    }

    /// Resolve a stop target using the same names as session_stop.
    pub(crate) fn stop_target_id(&self, which: &str) -> Result<String, String> {
        self.require_session_mutations()?;
        Ok(self.find(which)?.saved.session_id)
    }

    /// Find picks one session by its name, `repo/name`, or session ID. An exact ID wins.
    fn find(&self, which: &str) -> Result<Listed, String> {
        let which = which.trim();
        let mut found: Vec<Listed> = self
            .sessions()?
            .into_iter()
            .filter(|s| s.matches(which))
            .collect();
        if let Some(i) = found.iter().position(|s| s.has_id(which)) {
            return Ok(found.swap_remove(i));
        }
        match found.len() {
            0 => Err(format!(
                "there is no coding session named {which}; session_list names them"
            )),
            1 => Ok(found.into_iter().next().unwrap()),
            // Only the session ID tells apart sessions started outside Covalent in like-named folders.
            _ => Err(format!(
                "several sessions are named {which}; give one's session ID instead: {}",
                found
                    .iter()
                    .map(|s| format!(
                        "{} ({} in {}, saved {})",
                        s.saved.session_id,
                        s.backend,
                        s.saved.workspace,
                        ago(s.saved.modified_at_ms)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Ended waits until a turn that a tool started ends, and says how, as a chat's notice
    /// should. A turn the user stopped needs no notice.
    pub fn ended(&self, begun: &Begun) -> Option<Ended> {
        let end = self.reactor().and_then(|reactor| {
            reactor
                .wait(&begun.run.session.instance_id, &begun.run.run_id)
                .map_err(|e| e.message)
        });
        let name = &begun.name;
        let agent = match begun.backend {
            CLAUDE_CODE => "Claude Code",
            other => other,
        };
        let (outcome, text) = match end {
            Ok(end) => match end.status.as_str() {
                "cancelled" => return None,
                "completed" => return Some(Ended::reported(agent, name, &end.reply)),
                "lost" | "unknown" => (
                    Outcome::Unknown,
                    format!("{agent} session {name} stopped answering before its task ended"),
                ),
                "rate_limited" => (
                    Outcome::Failed,
                    format!(
                        "{agent} session {name} hit the plan's limit: {}",
                        end.reason
                    ),
                ),
                status => (
                    Outcome::Failed,
                    format!("{agent} session {name} ended with {status}: {}", end.reason),
                ),
            },
            Err(e) => (
                Outcome::Unknown,
                format!("{agent} session {name} can no longer be observed: {e}"),
            ),
        };
        Some(Ended {
            outcome,
            text,
            reply: None,
        })
    }
}

/// OldClaude is a Claude Code session as Covalent recorded it before reactor: Covalent's ID,
/// Claude Code's, the worktree, the model and the effort.
type OldClaude = (String, String, String, String, Option<String>);

/// Old_claude reads the Claude Code sessions Covalent ran itself, from the table it kept.
fn old_claude(store: &Path) -> rusqlite::Result<Vec<OldClaude>> {
    let store =
        rusqlite::Connection::open_with_flags(store, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut rows = store.prepare(
        "SELECT id, cli_id, worktree, coalesce(model, ?1), effort FROM native_sessions
         WHERE length(cli_id) = 36 AND worktree IS NOT NULL ORDER BY rowid",
    )?;
    let rows = rows.query_map([CLAUDE_MODEL], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })?;
    rows.collect()
}

/// Running_claude names the Claude Code sessions that have a process now, from the CLI's list.
fn running_claude(program: &std::ffi::OsStr) -> Result<Vec<String>, String> {
    let program = program.to_string_lossy();
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let listed = repos::run_claude(
        &program,
        &["agents", "--json"],
        &home,
        Duration::from_secs(20),
    )?;
    let listed: Vec<Value> =
        serde_json::from_str(&listed).map_err(|e| format!("claude agents --json: {e}"))?;
    Ok(listed
        .iter()
        .filter(|row| row["pid"].as_u64().is_some())
        .filter_map(|row| row["sessionId"].as_str().map(str::to_owned))
        .collect())
}

/// State says what a saved re:agent Session is doing in one word.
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
    if !s.blocked.is_empty() || !matches!(s.last_status.as_str(), "" | "completed" | "cancelled") {
        return "failed";
    }
    if s.last_status == "cancelled" {
        return "stopped";
    }
    "waiting"
}

/// Claude_state says what a Claude Code session is doing, in the same words.
fn claude_state(s: &SavedSession) -> &'static str {
    match (s.phase.as_str(), s.last_status.as_str()) {
        ("tool", _) if s.open => "working",
        ("tool", _) => "interrupted",
        (_, "failed" | "rate_limited") => "failed",
        (_, "cancelled") => "stopped",
        _ => "waiting",
    }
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
            // A Claude Code seat names reactor as the source of the user's own messages, and
            // keeps Covalent's note in their text.
            let who = match text(source).as_str() {
                "" | "reactor" => "user",
                _ => "harness",
            };
            let said = text(t)
                .replace(NOTE, "")
                .replace(UNWATCHED_NOTE, "")
                .replace(CARD_NOTE, "")
                .replace(OLD_NOTE, "")
                .replace(VIEW_NOTE, "")
                .replace(UNWATCHED_VIEW_NOTE, "");
            format!("{who}: {}", clip(said.trim_end(), 1500))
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

pub(crate) fn clip(text: &str, limit: usize) -> String {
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    const CHILD: &str = "COVALENT_CODING_TEST_ROOT";

    /// CLAUDE stands in for the Claude Code program: it says "Done." to every message, or works
    /// on one naming HOLD_ME until it is interrupted. It logs its launches in `claude-calls`
    /// beside itself, and lists the sessions in `claude-agents`.
    const CLAUDE: &str = r#"#!/bin/sh
root=$(dirname "$0")
case "$*" in
  *--version*) echo '2.1.357 (Claude Code)'; exit;;
  'agents --json') cat "$root/claude-agents" 2>/dev/null || echo '[]'; exit;;
  *--no-session-persistence*)
    echo '{"type":"result","is_error":false,"result":"Still working on it.","modelUsage":{}}'; exit;;
  *--resume*) echo resume >> "$root/claude-calls";;
  *) echo start >> "$root/claude-calls";;
esac
while IFS= read -r line; do
  case "$line" in
    *'"interrupt"'*)
      id=$(printf '%s' "$line" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"'"$id"'"}}'
      echo '{"type":"result","subtype":"error_during_execution","is_error":true}';;
    *'"type":"user"'*)
      echo '{"type":"system","subtype":"init","model":"claude-opus-test"}'
      case "$line" in *HOLD_ME*) continue;; esac
      echo '{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","role":"assistant","model":"claude-opus-test","content":[{"type":"text","text":"Done."}],"usage":{"input_tokens":5,"output_tokens":3}}}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"Done.","modelUsage":{}}';;
  esac
done
"#;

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

    /// Seat is how these tests run a coding session's process, as `covalent reactor-seat` does.
    #[test]
    fn seat() {
        // A seat that serves a session has no arguments of its own after the `--`.
        let mut args = std::env::args().skip_while(|arg| arg != "--");
        if args.next().is_some() {
            std::process::exit(reactor::seat::main(&args.collect::<Vec<_>>()));
        }
    }

    /// This_test is the test binary as a program that runs only `test`, with the arguments
    /// that follow.
    fn this_test(test: &str) -> Vec<OsString> {
        let exe = std::env::current_exe().unwrap();
        // With more threads the test harness announces a test still running after a minute, and
        // exits because whoever read the ready line has closed its output.
        let args = [
            "--exact",
            test,
            "--nocapture",
            "-q",
            "--test-threads=1",
            "--",
        ];
        [exe.into()]
            .into_iter()
            .chain(args.map(OsString::from))
            .collect()
    }

    /// In_terminal starts a re:agent Session in `folder` as a user would without Covalent, and
    /// returns its ID. Its process exits after two idle seconds.
    pub(crate) fn in_terminal(folder: &Path) -> String {
        let program = this_test("coding::tests::reagent");
        let mut child = Command::new(&program[0])
            .args(&program[1..])
            .args(["serve", "--idle-exit", "2s", "--workspace"])
            .arg(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // The ready line is the first that parses; the test harness prints before it.
        let id = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .find_map(|line| {
                let ready: Value = serde_json::from_str(&line).ok()?;
                ready["session_id"].as_str().map(str::to_owned)
            });
        std::thread::spawn(move || child.wait());
        id.expect("re:agent did not start")
    }

    /// Claude_calls are the launches of the stand-in Claude Code, `start` or `resume` each.
    pub(crate) fn claude_calls(root: &Path) -> Vec<String> {
        let calls = std::fs::read_to_string(root.join("claude-calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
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
            // The session says what it does, works until released, and says how it ended.
            _ if user_texts().any(|text| text.contains("REPORT_ME")) => {
                let calls = inputs.into_iter().flatten();
                let made = calls
                    .filter(|i| i["type"] == "function_call_output")
                    .count();
                while made == 1 && !release_hold.exists() {
                    if stop.load(Ordering::Acquire) || stream.write_all(b": held\n\n").is_err() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                [
                    ("job_update", json!({"doing":"Measuring","done":1,"total":3})),
                    ("job_finish", json!({"result":"Starts twice as fast","evidence":"2.1 s before, 1.0 s after"})),
                ]
                .into_iter()
                .nth(made)
            }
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
            .env("COVALENT_CLAUDE_CODE", root.path().join("claude"))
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

    /// Coding keeps its area in `root/data`, where `me/proj` is already cloned from a local
    /// origin, and runs coding Sessions as this test binary.
    pub(crate) fn coding(root: &Path) -> Coding {
        coding_idle(root, Duration::from_secs(2))
    }

    /// Coding whose sessions end after `idle_exit`. One too short loses a job whose last events
    /// take longer than that to read, as a 2 MB message does on a busy machine.
    pub(crate) fn coding_idle(root: &Path, idle_exit: Duration) -> Coding {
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
        let claude = root.join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut coding = Coding::with_seat(root.join("data"), this_test("coding::tests::seat"));
        coding.config.idle_exit = idle_exit;
        coding
    }

    pub(crate) fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(120);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_session_is_told_to_leave_the_pull_request_to_covalent() {
        for note in [NOTE, VIEW_NOTE] {
            assert!(note.contains("Covalent watches the pull request itself: open it, then end your turn without waiting for its checks."), "{note}");
        }
        for note in [UNWATCHED_NOTE, UNWATCHED_VIEW_NOTE] {
            assert!(!note.contains("Covalent watches"), "{note}");
        }
    }

    /// What Work's box asks for gets a session of its own; the chat's later turns may steer any.
    #[test]
    fn new_work_is_not_given_to_a_session_that_has_other_work() {
        use crate::chats::{Chats, Launch};
        use crate::store::Store;

        let Some(root) =
            isolated("coding::tests::new_work_is_not_given_to_a_session_that_has_other_work")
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
            google: None,
        };
        let store = Store::open(&root.join("covalent.db")).unwrap();
        let chats = Chats::with_coding(store, launch, coding.clone());
        let a = chats.create(None, None).unwrap().id;
        let b = chats.create(None, None).unwrap().id;
        let steps = || chats.jobs(&a).unwrap()[0].earlier.len();
        chats
            .send(&a, "start", "START_TEST_SESSION", false, &[])
            .unwrap();
        eventually("the first work to end", || {
            chats
                .jobs(&a)
                .unwrap()
                .iter()
                .any(|j| j.state == "finished")
        });
        let answered = |chat: &str, replies: usize| {
            eventually("the reply", || {
                let rows = chats.get(chat).unwrap().1;
                let done =
                    |r: &&crate::store::Message| r.role == "assistant" && r.status == "complete";
                rows.iter().filter(done).count() == replies
            });
        };
        // The same request again, as after a lost answer, changes nothing.
        for _ in 0..2 {
            chats.send_new_work(&b, "new", "SEND_TEST_SESSION").unwrap();
        }
        answered(&b, 1);
        assert_eq!(steps(), 0);
        assert!(chats.pointers(&b).unwrap().is_empty());

        chats
            .send(&b, "later", "SEND_TEST_SESSION", false, &[])
            .unwrap();
        answered(&b, 2);
        eventually("the step", || steps() == 1);
        assert_eq!(chats.pointers(&b).unwrap().len(), 1);
        eventually("the second turn to end", || {
            chats.jobs(&a).unwrap()[0].state == "finished"
        });
    }

    /// Each turn's ending is told once, in the chat that issued the call which began the session
    /// and so has its card, though another chat asked for the turn.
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
            google: None,
        };
        let store = Store::open(&root.join("covalent.db")).unwrap();
        let chats = Chats::with_coding(store, launch, coding.clone());
        let a = chats.create(None, None).unwrap().id;
        let b = chats.create(None, None).unwrap().id;
        let mut events = chats.subscribe();
        let mut both: Vec<String> = Vec::new();
        for (chat, prompt) in [(&a, "START_TEST_SESSION"), (&b, "SEND_TEST_SESSION")] {
            chats.send(chat, prompt, prompt, false, &[]).unwrap();
            eventually("one normal chat reply and a coding notice", || {
                let rows = |chat| chats.get(chat).unwrap().1;
                let notices = rows(&a).iter().filter(|r| r.role == "notice").count();
                let turn = rows(chat);
                let turn: Vec<_> = turn.iter().filter(|r| r.role != "notice").collect();
                notices == both.len() + 1
                    && turn.len() == 2
                    && turn.iter().all(|r| r.status == "complete")
            });
            let rows = chats.get(chat).unwrap().1;
            assert!(rows.iter().all(|row| &row.chat_id == chat));
            // The watcher can record a notice before or after the chat's pair is stored.
            let turn: Vec<_> = rows.iter().filter(|row| row.role != "notice").collect();
            let [user, reply] = turn.as_slice() else {
                panic!("expected one chat turn: {rows:?}");
            };
            assert_eq!(rows.len(), if chat == &a { 3 } else { 2 }, "{rows:?}");
            let told = chats.get(&a).unwrap().1;
            let new =
                |row: &&crate::store::Message| row.role == "notice" && !both.contains(&row.id);
            let notices: Vec<_> = told.iter().filter(new).collect();
            let [notice] = notices.as_slice() else {
                panic!("expected one coding notice: {told:?}");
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
            assert_eq!(chats.coding_reply(&a, &notice.id).unwrap(), expected);
            assert!(chats.coding_reply(&b, &notice.id).is_err());
            let id = notice.id.clone();
            both.push(id);
        }
        assert_ne!(both[0], both[1]);
        assert_eq!(chats.get(&a).unwrap().1.len(), 4);
        // The other chat's reply points to the one card, once, and has none of its own.
        let [job] = &chats.jobs(&a).unwrap()[..] else {
            panic!("expected one job");
        };
        assert_eq!(job.earlier.len(), 1);
        assert!(chats.jobs(&b).unwrap().is_empty());
        let rows = chats.get(&b).unwrap().1;
        let pointers = chats.pointers(&b).unwrap();
        assert_eq!(pointers.len(), 1);
        assert_eq!(pointers[0].message_id, rows[1].id);
        assert_eq!(
            (&pointers[0].job_id, &pointers[0].title),
            (&job.id, &job.title)
        );
        assert!(chats.pointers(&a).unwrap().is_empty());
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
        assert!(routed.contains(&(a.clone(), both[1].clone())));
        let done = chats.coding_status().unwrap();
        assert!(!done[&a].active && !done[&b].active);
        assert_eq!(done[&a].reply_ids, both);
        assert!(done[&b].reply_ids.is_empty());

        chats
            .send(&b, "held", "HOLD_TEST_SESSION", false, &[])
            .unwrap();
        eventually("active coding in the chat that has its card", || {
            let statuses = chats.coding_status().unwrap();
            statuses[&a].active && coding.status("fix-it").unwrap()["state"] == "working"
        });
        let active = chats.coding_status().unwrap();
        assert!(active[&a].active);
        assert!(!active[&b].active);
        assert_eq!(active[&a].reply_ids, both);
        coding.stop("fix-it").unwrap();
        eventually("the stopped watch to clear", || {
            !chats.coding_status().unwrap()[&a].active
        });
        assert_eq!(chats.coding_status().unwrap()[&a].reply_ids, both);
        assert_eq!(
            chats
                .get(&a)
                .unwrap()
                .1
                .iter()
                .filter(|row| row.role == "notice")
                .count(),
            2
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

        assert_eq!(coding.stop("fix-it").unwrap()["state"], "stopped");
        assert_eq!(coding.ended(&begun), None, "a stopped Run needs no notice");
        let stopped = coding.status("fix-it").unwrap();
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["session_id"], started["session_id"]);
        assert_eq!(stopped["backend"], "re:agent");
        assert_eq!(stopped["git"]["pushed"], false);
        assert_eq!(stopped["git"]["commits_ahead_of_default_branch"], 0);

        let (_, follow_up) = coding.send("fix-it", "FOLLOW_UP: carry on", "").unwrap();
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
        coding.send("fix-it", "FOLLOW_UP: once more", "").unwrap();
        eventually("the resumed session to answer", || {
            let page = read_saved_entries(&id, None, 100).unwrap();
            page.entries
                .iter()
                .filter(|e| assistant_text(e).as_deref() == Some("Done."))
                .count()
                == 2
        });
        eventually("the resumed process to exit", || !open());
        assert!(coding.stop("fix-it").unwrap()["note"] == "it was not working");
        assert!(coding
            .status("nothing")
            .unwrap_err()
            .contains("no coding session named"));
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
                in_terminal(&folder)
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

    #[test]
    fn a_claude_code_session_works_answers_stops_and_resumes_as_a_reagent_one_does() {
        let Some(root) = isolated(
            "coding::tests::a_claude_code_session_works_answers_stops_and_resumes_as_a_reagent_one_does",
        ) else {
            return;
        };
        let coding = coding(&root);
        let go = AtomicBool::new(false);
        let refused =
            coding.start_claude(("me/proj", "ship", "x", ""), "", "", &AtomicBool::new(true));
        assert!(refused.unwrap_err().contains("stopped before"));
        let (started, begun) = coding
            .start_claude(("me/proj", "ship", "HOLD_ME please", ""), "", "", &go)
            .unwrap();
        assert_eq!(started["backend"], "claude-code");
        assert_eq!(started["model"], "opus");
        assert_eq!(started["effort"], "default");
        let id = started["session_id"].as_str().unwrap();
        assert_eq!(begun.run.session.session_id, id);
        eventually("the session to work", || {
            coding.status("ship").unwrap()["state"] == "working"
        });
        assert!(coding.status("ship").unwrap()["open_in_terminal"].is_null());
        assert_eq!(coding.list().unwrap()["sessions"][0]["session_id"], id);
        assert_eq!(
            coding.ask("ship", "what is left?").unwrap()["answer"],
            "Still working on it."
        );
        assert_eq!(coding.stop("ship").unwrap()["state"], "stopped");
        assert_eq!(coding.ended(&begun), None, "a stopped Run needs no notice");
        assert_eq!(coding.status(id).unwrap()["state"], "stopped");

        let (_, next) = coding.send("me/proj/ship", "carry on", "").unwrap();
        let ended = coding.ended(&next).unwrap();
        assert_eq!(ended.text, "Claude Code session ship reports: Done.");
        eventually("the idle process to exit", || {
            coding.status("ship").unwrap()["open_in_terminal"]
                .as_str()
                .is_some_and(|c| c.ends_with(&format!("claude --resume {id}")))
        });
        let status = coding.status("ship").unwrap();
        assert_eq!(status["state"], "waiting");
        assert_eq!(status["last_reply"], "Done.");
        let history = coding.read("ship", None).unwrap();
        let lines = history["history"].as_array().unwrap();
        assert!(lines.iter().any(|l| l == "user: carry on"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "assistant: Done."), "{lines:?}");
        assert_eq!(claude_calls(&root), ["start", "resume"]);
    }

    #[test]
    fn sessions_from_before_reactor_are_carried_over_once_and_go_on() {
        let Some(root) =
            isolated("coding::tests::sessions_from_before_reactor_are_carried_over_once_and_go_on")
        else {
            return;
        };
        let first = coding(&root);
        let (idle, busy) = (
            "11111111-1111-4111-8111-111111111111",
            "22222222-2222-4222-8222-222222222222",
        );
        let store = rusqlite::Connection::open(first.data.join("covalent.db")).unwrap();
        store
            .execute_batch(
                "CREATE TABLE native_sessions (id TEXT, cli_id TEXT, worktree TEXT, model TEXT, effort TEXT)",
            )
            .unwrap();
        for (old, id, name) in [("native-1", idle, "idle"), ("native-2", busy, "busy")] {
            let worktree = repos::add_worktree(&first.data, "me/proj", name).unwrap();
            store
                .execute(
                    "INSERT INTO native_sessions VALUES (?1, ?2, ?3, NULL, 'high')",
                    [old, id, worktree.canonicalize().unwrap().to_str().unwrap()],
                )
                .unwrap();
        }
        // One of them still has a process of its own, so it must wait.
        let running = json!([{"sessionId": busy, "pid": 25}, {"sessionId": idle}]);
        std::fs::write(root.join("claude-agents"), running.to_string()).unwrap();
        let names = |coding: &Coding| {
            let listed = coding.list().unwrap();
            let rows = listed["sessions"].as_array().unwrap();
            let mut names: Vec<String> = rows.iter().map(|r| r["name"].to_string()).collect();
            names.sort();
            names
        };
        assert_eq!(names(&first), ["\"idle\""]);
        // Chats remember the ID it had.
        let status = first.status("native-1").unwrap();
        assert_eq!(status["session_id"], idle);
        assert_eq!(status["effort"], "high");
        assert!(status["note"].as_str().unwrap().contains("before"));
        let (_, begun) = first.send("native-1", "carry on", "").unwrap();
        assert!(first.ended(&begun).unwrap().reply.is_some());
        assert_eq!(claude_calls(&root), ["resume"]);

        std::fs::write(root.join("claude-agents"), "[]").unwrap();
        // What the next start of Covalent does.
        first.adopt_old_claude(&first.reactor().unwrap());
        assert_eq!(names(&first), ["\"busy\"", "\"idle\""]);
        eventually("the idle process to exit", || {
            !first.find("idle").unwrap().saved.open
        });
    }

    #[test]
    fn a_reagent_session_started_without_reactor_takes_messages_once_its_process_ends() {
        let Some(root) = isolated(
            "coding::tests::a_reagent_session_started_without_reactor_takes_messages_once_its_process_ends",
        ) else {
            return;
        };
        let coding = coding(&root);
        let folder = root.join("elsewhere");
        std::fs::create_dir(&folder).unwrap();
        let id = in_terminal(&folder);
        let refused = coding.send(&id, "hello", "").unwrap_err();
        assert!(refused.contains("open somewhere else"), "{refused}");
        // Listing sessions asks a working process what it does, which would keep it awake.
        let open = || {
            let saved = saved_sessions().unwrap();
            saved.iter().any(|s| s.session_id == id && s.open)
        };
        eventually("the terminal's process to exit", || !open());
        let (sent, begun) = coding.send(&id, "hello", "").unwrap();
        assert_eq!(sent["session_id"], id);
        assert_eq!(
            coding.ended(&begun).unwrap().reply.as_deref(),
            Some("Done.")
        );
        eventually("the idle process to exit", || !open());
    }
}
