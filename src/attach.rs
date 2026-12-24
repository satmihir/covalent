use crate::activity::{self, Action};
use crate::chats::Failure;
use crate::coding::{Coding, Listed};
use reagent::session_api::{
    read_saved_entries, ApiError, BlockView, CommandInfo, EntryContent, EntryCursor, EntryPage,
    EntryView, EventCursor, EventKind, EventPage, PreviewPage, RunRef, SessionLifecycle,
    SessionSnapshot, WorkspaceApprovalRef, WorkspaceConsentRequest, WorkspaceConsentState,
    WorkspaceDecision,
};
use reagent::session_socket::{call, Connection, Request};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// ROWS bounds the transcript a view holds, newest last.
const ROWS: usize = 200;

/// TEXT bounds one transcript row's text.
const TEXT: usize = 20_000;

/// WAIT_MS bounds each long-poll, and so how long a follower outlives its last tab.
const WAIT_MS: u64 = 10_000;

/// CONSENT_MS is how long a workspace request waits for an answer: re:agent's maximum.
const CONSENT_MS: u64 = 300_000;

/// Attach follows the coding Sessions that live views are open on: one follower per Session,
/// shared by all of its tabs, holding the one connection through which they answer approvals.
pub struct Attach {
    coding: Coding,
    followers: Mutex<HashMap<String, Arc<Follower>>>,
}

/// View is everything a tab shows of one Session. Every event carries a `seq`; a tab applies
/// only events newer than the snapshot it holds.
#[derive(Clone, Debug, Serialize)]
pub struct View {
    seq: u64,
    session_id: String,
    name: String,
    repo: String,
    model: String,
    effort: String,
    /// live is true while a process serves the Session.
    live: bool,
    /// state is `working` or `idle` while live, else the saved state, such as `waiting`.
    state: String,
    rows: Vec<Row>,
    run: Option<RunView>,
    /// preview is the working Run's reply so far.
    preview: String,
    approvals: Approvals,
    /// consent is the workspace request waiting for an answer, if this view can see it.
    consent: Option<Consent>,
    /// resolved is how the latest request that stopped waiting ended, as re:agent reported it.
    resolved: Option<Resolved>,
    /// preview_token changes with each snapshot, so a preview follower from before it stops.
    #[serde(skip)]
    preview_token: u64,
}

/// Row is one transcript line: what the user said, what the agent said, or a tool it used.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Row {
    key: String,
    role: &'static str,
    text: String,
    action: Option<Action>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct RunView {
    run_id: String,
    /// activity is re:agent's word for what the Run does now, such as `workspace_consent`.
    activity: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Approvals {
    available: bool,
    reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Consent {
    approval_id: String,
    path: String,
    missing: bool,
    plan: bool,
    read_only: bool,
    deadline_at_ms: u64,
    /// approval is the exact reference a decision must echo back.
    approval: WorkspaceApprovalRef,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Resolved {
    approval_id: String,
    state: WorkspaceConsentState,
}

/// Follower keeps one Session's View current from its events, Entries and reply preview.
struct Follower {
    id: String,
    coding: Coding,
    view: Mutex<View>,
    events: broadcast::Sender<Value>,
    /// owner is the connection registered as the Session's consent owner, if any.
    owner: Mutex<Option<Connection>>,
    /// tabs counts subscribers; it changes only under Attach's lock.
    tabs: Mutex<usize>,
    stop: AtomicBool,
    /// started is set once the first subscriber has built the View and started the thread.
    started: Mutex<bool>,
    track: Mutex<Track>,
}

/// Track is where reading has got to.
#[derive(Default)]
struct Track {
    entries: Option<EntryCursor>,
    calls: Vec<Action>,
    instance: String,
    previewing: Option<String>,
    retry_owner: Option<Instant>,
}

/// Tab is one open view's subscription; dropping it lets the follower go when it was the last.
pub struct Tab {
    attach: Arc<Attach>,
    follower: Arc<Follower>,
    /// first is the snapshot this tab starts from.
    pub first: Value,
    pub events: broadcast::Receiver<Value>,
}

impl Tab {
    /// Snapshot is the follower's current View, for a tab that fell behind.
    pub fn snapshot(&self) -> Value {
        snapshot_event(&self.follower.view.lock().unwrap())
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        self.attach.release(&self.follower);
    }
}

fn snapshot_event(view: &View) -> Value {
    json!({"type": "snapshot", "seq": view.seq, "view": view})
}

impl Attach {
    pub fn new(coding: Coding) -> Arc<Self> {
        Arc::new(Self {
            coding,
            followers: Mutex::new(HashMap::new()),
        })
    }

    fn find(&self, id: &str) -> Result<Listed, Failure> {
        self.coding.attachable(id).ok_or_else(|| {
            Failure::new(
                404,
                "not_found",
                "There is no session Covalent started here with that ID.",
            )
        })
    }

    /// Subscribe opens a tab on a Session, starting its follower if no other tab has.
    pub fn subscribe(self: &Arc<Self>, id: &str) -> Result<Tab, Failure> {
        let listed = self.find(id)?;
        let follower = {
            let mut followers = self.followers.lock().unwrap();
            let follower = followers
                .entry(id.to_owned())
                .or_insert_with(|| Follower::new(self.coding.clone(), &listed))
                .clone();
            *follower.tabs.lock().unwrap() += 1;
            follower
        };
        let events = follower.events.subscribe();
        let mut started = follower.started.lock().unwrap();
        if !*started {
            let cursor = follower.resync();
            let thread = follower.clone();
            std::thread::spawn(move || thread.run(cursor));
            *started = true;
        }
        drop(started);
        let first = snapshot_event(&follower.view.lock().unwrap());
        Ok(Tab {
            attach: self.clone(),
            follower,
            first,
            events,
        })
    }

    /// Release ends a tab; the last one stops its follower and gives up its approvals, so the
    /// Session refuses workspace requests at once again.
    fn release(&self, follower: &Arc<Follower>) {
        let mut followers = self.followers.lock().unwrap();
        let mut tabs = follower.tabs.lock().unwrap();
        *tabs -= 1;
        if *tabs > 0 {
            return;
        }
        if followers
            .get(&follower.id)
            .is_some_and(|f| Arc::ptr_eq(f, follower))
        {
            followers.remove(&follower.id);
        }
        follower.stop.store(true, Ordering::Release);
        follower.owner.lock().unwrap().take();
    }

    /// Send gives the Session a message typed in a view, starting its process if it has none.
    pub fn send(&self, id: &str, request_id: &str, text: &str) -> Result<Value, Failure> {
        if text.trim().is_empty() {
            return Err(Failure::new(
                400,
                "invalid_argument",
                "The message is empty.",
            ));
        }
        let listed = self.find(id)?;
        let queued = self
            .coding
            .send_from_view(&listed, request_id, text)
            .map_err(|e| failure(&e.code, e.message))?;
        Ok(json!({"queued": queued}))
    }

    /// Resolve relays one decision for an exact approval to re:agent, which alone decides
    /// whether it counts.
    pub fn resolve(
        &self,
        id: &str,
        approval_id: &str,
        request_id: &str,
        decision: WorkspaceDecision,
        approval: &WorkspaceApprovalRef,
    ) -> Result<Value, Failure> {
        if approval.approval_id != approval_id {
            return Err(Failure::new(
                400,
                "invalid_argument",
                "The approval does not match its address.",
            ));
        }
        self.find(id)?;
        let no_owner = || {
            Failure::new(
                409,
                "no_owner",
                "No live view holds this session's approvals, so it cannot be answered here.",
            )
        };
        let follower = self
            .followers
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(no_owner)?;
        let mut owner = follower.owner.lock().unwrap();
        let connection = owner.as_mut().ok_or_else(no_owner)?;
        let request = Request::ResolveWorkspaceAccess {
            request_id: request_id.into(),
            approval: approval.clone(),
            decision,
        };
        match connection.call::<CommandInfo>(&request) {
            Ok(info) => Ok(json!({"request_id": info.request_id})),
            Err(error) => {
                if error.code == "unavailable" {
                    owner.take();
                }
                Err(failure(error.code, error.message))
            }
        }
    }
}

/// Failure keeps re:agent's code and message, choosing only the HTTP status.
fn failure(code: &str, message: String) -> Failure {
    let status = match code {
        "invalid_argument" => 400,
        "permission_denied" => 403,
        "not_found" => 404,
        "expired" => 410,
        "conflict" | "cancelled" | "busy" | "blocked" => 409,
        "resource_exhausted" => 429,
        "unavailable" | "closed" => 503,
        _ => 500,
    };
    Failure::new(status, code, message)
}

impl Follower {
    fn new(coding: Coding, listed: &Listed) -> Arc<Self> {
        let view = View {
            seq: 0,
            session_id: listed.saved.session_id.clone(),
            name: listed.name.clone(),
            repo: listed.repo.clone(),
            model: listed.saved.model.clone(),
            effort: listed.saved.reasoning_effort.clone(),
            live: false,
            state: listed.state.into(),
            rows: vec![],
            run: None,
            preview: String::new(),
            approvals: unavailable("The session is not running."),
            consent: None,
            resolved: None,
            preview_token: 0,
        };
        Arc::new(Self {
            id: listed.saved.session_id.clone(),
            coding,
            view: Mutex::new(view),
            // Previews arrive many times a second; a tab that still falls behind gets a snapshot.
            events: broadcast::channel(1024).0,
            owner: Mutex::new(None),
            tabs: Mutex::new(0),
            stop: AtomicBool::new(false),
            started: Mutex::new(false),
            track: Mutex::new(Track::default()),
        })
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Publish changes the View and announces the change under the same lock, numbered after
    /// every earlier one; a change that returns no event is not announced.
    fn publish(&self, change: impl FnOnce(&mut View) -> Option<Value>) {
        if self.stopped() {
            return;
        }
        let mut view = self.view.lock().unwrap();
        view.seq += 1;
        match change(&mut view) {
            Some(mut event) => {
                event["seq"] = json!(view.seq);
                let _ = self.events.send(event);
            }
            None => view.seq -= 1,
        }
    }

    /// Run follows the Session until its last tab leaves: its events while a process serves
    /// it, and otherwise waits for one to start.
    fn run(self: Arc<Self>, mut cursor: Option<EventCursor>) {
        while !self.stopped() {
            cursor = match cursor {
                Some(cursor) => self.follow(cursor),
                None if self.wait_for_process() => self.resync(),
                None => None,
            };
        }
    }

    /// Wait_for_process returns true once a process serves the Session, false when stopped.
    fn wait_for_process(&self) -> bool {
        while !self.stopped() {
            std::thread::sleep(Duration::from_millis(250));
            let snapshot = call::<SessionSnapshot>(&self.id, &Request::GetSnapshot);
            if snapshot.is_ok_and(|s| open(&s)) {
                return true;
            }
        }
        false
    }

    /// Resync rebuilds the whole View and announces it as a snapshot, which replaces what every
    /// tab holds. It returns where to read events from, or None when no process serves it.
    fn resync(self: &Arc<Self>) -> Option<EventCursor> {
        if self.stopped() {
            return None;
        }
        let listed = self.coding.attachable(&self.id);
        let snapshot = call::<SessionSnapshot>(&self.id, &Request::GetSnapshot)
            .ok()
            .filter(open);
        let Some(snapshot) = snapshot else {
            self.owner.lock().unwrap().take();
            let rows = self.saved_rows();
            let state = listed.map_or("waiting", |l| l.state);
            self.publish(|view| {
                *view = View {
                    seq: view.seq,
                    live: false,
                    state: state.into(),
                    rows,
                    run: None,
                    preview: String::new(),
                    approvals: unavailable(
                        "The session is not running. A message starts it again.",
                    ),
                    consent: None,
                    resolved: None,
                    preview_token: view.preview_token + 1,
                    ..view.clone()
                };
                Some(snapshot_event(view))
            });
            return None;
        };
        let instance = snapshot.session.instance_id.clone();
        let reopened = {
            let mut track = self.track.lock().unwrap();
            let reopened = track.instance != instance;
            *track = Track {
                instance,
                ..Track::default()
            };
            reopened
        };
        if reopened || self.owner.lock().unwrap().is_none() {
            self.register();
        }
        let mut rows = vec![];
        self.read_entries(&mut rows);
        let (run, consent, approvals) = self.status(&snapshot);
        self.publish(|view| {
            *view = View {
                seq: view.seq,
                live: true,
                state: state(&run),
                model: snapshot.model.clone(),
                effort: snapshot.reasoning_effort.clone(),
                rows: rows.clone(),
                run: run.clone(),
                preview: String::new(),
                approvals,
                consent,
                resolved: None,
                preview_token: view.preview_token + 1,
                ..view.clone()
            };
            Some(snapshot_event(view))
        });
        if let Some(run) = &snapshot.active_conversation_run {
            self.preview(run);
        }
        Some(snapshot.event_cursor)
    }

    /// Register makes this follower's connection the Session's consent owner, and records why
    /// approvals are unavailable if it cannot. A stopped follower never registers.
    fn register(&self) {
        self.owner.lock().unwrap().take();
        // Each attempt holds the owner lock and checks for a stop first. Release sets the stop
        // before it takes that lock, so it either prevents the attempt or drops its connection.
        let attempt = || {
            let mut owner = self.owner.lock().unwrap();
            if self.stopped() {
                return Ok(false);
            }
            let mut connection = Connection::open(&self.id)?;
            let request = Request::RegisterWorkspaceConsent {
                timeout_ms: CONSENT_MS,
            };
            connection.call::<Value>(&request)?;
            *owner = Some(connection);
            Ok(true)
        };
        let mut result: Result<bool, ApiError> = attempt();
        // The connection a previous follower just closed may not have been noticed yet.
        for _ in 0..10 {
            if !matches!(&result, Err(e) if e.code == "busy") || self.stopped() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            result = attempt();
        }
        let approvals = match result {
            Ok(false) => return,
            Ok(true) => Approvals {
                available: true,
                reason: None,
            },
            Err(e) if e.code == "busy" => {
                unavailable("Something else, such as another Covalent, holds this session's approvals.")
            }
            Err(e) if e.code == "invalid_argument" => unavailable(
                "This session's process was started by an older Covalent and cannot take approvals. They work once it restarts.",
            ),
            Err(e) => unavailable(&format!("Approvals are unavailable: {}", e.message)),
        };
        if !approvals.available {
            self.track.lock().unwrap().retry_owner = Some(Instant::now() + Duration::from_secs(10));
        }
        self.publish(|view| {
            if view.approvals == approvals {
                return None;
            }
            view.approvals = approvals;
            Some(json!({"type": "approvals", "approvals": view.approvals}))
        });
    }

    /// Follow reads one page of events and applies it, returning where to read next.
    fn follow(self: &Arc<Self>, cursor: EventCursor) -> Option<EventCursor> {
        let read = Request::ReadEvents {
            cursor,
            limit: 100,
            wait_ms: WAIT_MS,
        };
        // A cursor that expired or belongs to an earlier opening, or a process that went
        // away, all start again from a snapshot.
        let page = call::<EventPage>(&self.id, &read);
        if self.stopped() {
            return None;
        }
        let Ok(page) = page else {
            return self.resync();
        };
        if page.end_of_opening || page.events.iter().any(|e| e.history_rewritten) {
            return self.resync();
        }
        if page.events.iter().any(|e| e.entries_available.is_some()) {
            let mut rows = vec![];
            self.read_entries(&mut rows);
            if !rows.is_empty() {
                self.publish(|view| {
                    for row in &rows {
                        upsert(&mut view.rows, row.clone());
                    }
                    Some(json!({"type": "rows", "rows": rows}))
                });
            }
        }
        for event in &page.events {
            if let EventKind::WorkspaceConsentChanged { approval, state } = &event.change {
                if *state == WorkspaceConsentState::Pending {
                    continue;
                }
                let resolved = Resolved {
                    approval_id: approval.approval_id.clone(),
                    state: *state,
                };
                self.publish(|view| {
                    if view.consent.as_ref().map(|c| &c.approval_id) == Some(&resolved.approval_id)
                    {
                        view.consent = None;
                    }
                    view.resolved = Some(resolved);
                    Some(json!({"type": "resolved", "resolved": view.resolved, "consent": view.consent}))
                });
            }
        }
        let retry = self
            .track
            .lock()
            .unwrap()
            .retry_owner
            .is_some_and(|at| Instant::now() >= at);
        if retry {
            self.register();
        }
        let changed = page.events.iter().any(|e| {
            matches!(
                e.change,
                EventKind::RunChanged { .. }
                    | EventKind::WorkspaceConsentChanged { .. }
                    | EventKind::WorkspaceConsentOwnerChanged { .. }
            )
        });
        if changed {
            let Ok(snapshot) = call::<SessionSnapshot>(&self.id, &Request::GetSnapshot) else {
                return self.resync();
            };
            let (run, consent, approvals) = self.status(&snapshot);
            self.publish(|view| {
                let restarted =
                    view.run.as_ref().map(|r| &r.run_id) != run.as_ref().map(|r| &r.run_id);
                if !restarted
                    && view.run == run
                    && view.consent == consent
                    && view.approvals == approvals
                {
                    return None;
                }
                if restarted {
                    view.preview.clear();
                }
                view.state = state(&run);
                view.run = run;
                view.consent = consent;
                view.approvals = approvals;
                Some(
                    json!({"type": "status", "state": view.state, "run": view.run,
                    "preview": view.preview, "consent": view.consent, "approvals": view.approvals}),
                )
            });
            if let Some(run) = &snapshot.active_conversation_run {
                self.preview(run);
            }
        }
        Some(page.next_cursor)
    }

    /// Status reads the working Run, the pending request this follower can see, and whether it
    /// can answer approvals.
    fn status(&self, snapshot: &SessionSnapshot) -> (Option<RunView>, Option<Consent>, Approvals) {
        let run = snapshot
            .active_conversation_run
            .as_ref()
            .map(|run| RunView {
                run_id: run.run_id.clone(),
                activity: snapshot
                    .live_runs
                    .iter()
                    .find(|r| &r.run == run)
                    .map(|r| r.activity.clone())
                    .unwrap_or_default(),
            });
        let approvals = self.view.lock().unwrap().approvals.clone();
        let mut owner = self.owner.lock().unwrap();
        let Some(connection) = owner.as_mut() else {
            let approvals = if approvals.available {
                unavailable("This view lost its hold on the session's approvals.")
            } else {
                approvals
            };
            return (run, None, approvals);
        };
        if snapshot.pending_workspace_approval.is_none() {
            return (run, None, approvals);
        }
        match connection
            .call::<Option<WorkspaceConsentRequest>>(&Request::GetPendingWorkspaceAccess)
        {
            Ok(pending) => (run, pending.map(consent), approvals),
            Err(e) => {
                owner.take();
                let reason = format!("Approvals are unavailable: {}", e.message);
                (run, None, unavailable(&reason))
            }
        }
    }

    /// Read_entries reads the Entries added since the last read and adds the rows they change.
    fn read_entries(&self, rows: &mut Vec<Row>) {
        let mut track = self.track.lock().unwrap();
        loop {
            let read = Request::ReadEntries {
                cursor: track.entries.clone(),
                limit: 100,
            };
            let Ok(page) = call::<EntryPage>(&self.id, &read) else {
                return;
            };
            for entry in &page.entries {
                project(entry, &mut track.calls, rows);
            }
            track.entries = Some(page.next_cursor);
            if !page.has_more {
                break;
            }
        }
        let start = rows.len().saturating_sub(ROWS);
        rows.drain(..start);
        let calls = track.calls.len().saturating_sub(ROWS);
        track.calls.drain(..calls);
    }

    /// Saved_rows reads the newest Entries from the checkpoint, for a Session with no process.
    fn saved_rows(&self) -> Vec<Row> {
        let mut rows = vec![];
        let mut calls = vec![];
        // Saved history is paged backwards, and each page reads the whole checkpoint, so stop
        // once the pages hold ROWS rows. Replay in chronological order so tool outcomes can
        // update their calls just as they do in a live view.
        let mut pages = Vec::new();
        let mut held = 0;
        let mut end = None;
        while let Ok(page) = read_saved_entries(&self.id, end, 100) {
            let start = page.start;
            if page.entries.is_empty() {
                break;
            }
            let mut found = vec![];
            for entry in &page.entries {
                project(entry, &mut vec![], &mut found);
            }
            held += found.len();
            pages.push(page.entries);
            if start == 0 || held >= ROWS {
                break;
            }
            end = Some(start);
        }
        for page in pages.iter().rev() {
            for entry in page {
                project(entry, &mut calls, &mut rows);
            }
        }
        let start = rows.len().saturating_sub(ROWS);
        rows.drain(..start);
        rows
    }

    /// Preview follows a working Run's reply as it is written, once per Run.
    fn preview(self: &Arc<Self>, run: &RunRef) {
        {
            let mut track = self.track.lock().unwrap();
            if track.previewing.as_ref() == Some(&run.run_id) {
                return;
            }
            track.previewing = Some(run.run_id.clone());
        }
        let token = self.view.lock().unwrap().preview_token;
        let (follower, run) = (self.clone(), run.clone());
        std::thread::spawn(move || {
            let mut cursor = None;
            let mut current = true;
            while current && !follower.stopped() {
                let read = Request::ReadPreview {
                    run: run.clone(),
                    cursor,
                    wait_ms: WAIT_MS,
                };
                let Ok(page) = call::<PreviewPage>(&follower.id, &read) else {
                    return;
                };
                if page.finished {
                    return;
                }
                cursor = Some(page.next.clone());
                if !page.restarted && page.text.is_empty() {
                    continue;
                }
                follower.publish(|view| {
                    current = view.preview_token == token;
                    if !current || view.run.as_ref().map(|r| &r.run_id) != Some(&run.run_id) {
                        return None;
                    }
                    if page.restarted {
                        view.preview.clear();
                    }
                    view.preview.push_str(&page.text);
                    Some(json!({"type": "preview", "run_id": run.run_id, "restarted": page.restarted, "text": page.text}))
                });
            }
        });
    }
}

/// Open is true for a Session that is not closing, whose events can still be followed.
fn open(snapshot: &SessionSnapshot) -> bool {
    !matches!(
        snapshot.lifecycle,
        SessionLifecycle::Closing | SessionLifecycle::Closed
    )
}

fn state(run: &Option<RunView>) -> String {
    if run.is_some() { "working" } else { "idle" }.into()
}

fn unavailable(reason: &str) -> Approvals {
    Approvals {
        available: false,
        reason: Some(reason.into()),
    }
}

fn consent(request: WorkspaceConsentRequest) -> Consent {
    Consent {
        approval_id: request.approval.approval_id.clone(),
        path: String::from_utf8_lossy(&request.path).into_owned(),
        missing: request.missing,
        plan: request.plan,
        read_only: request.read_only,
        deadline_at_ms: request.approval.deadline_at_ms,
        approval: request.approval,
    }
}

/// Project adds the rows one Entry makes or changes: the user's words, the agent's words, and
/// each tool call, which its outcome later updates.
fn project(entry: &EntryView, calls: &mut Vec<Action>, rows: &mut Vec<Row>) {
    let text = |bytes: &[u8]| clip(&String::from_utf8_lossy(bytes));
    let key = format!("e{}", entry.index);
    match &entry.content {
        // A message with a source came from the harness, not from a person.
        EntryContent::User {
            text: words,
            source,
            ..
        } if source.bytes.is_empty() => upsert(
            rows,
            Row {
                key,
                role: "user",
                text: text(&words.bytes),
                action: None,
            },
        ),
        EntryContent::Assistant { blocks, .. } => {
            let words: Vec<String> = blocks
                .iter()
                .filter_map(|b| match b {
                    BlockView::Text { text: t } => Some(text(&t.bytes)),
                    _ => None,
                })
                .filter(|t| !t.trim().is_empty())
                .collect();
            if !words.is_empty() {
                let row = Row {
                    key,
                    role: "assistant",
                    text: words.join("\n\n"),
                    action: None,
                };
                upsert(rows, row);
            }
            changed(calls, rows, &entry.content);
        }
        EntryContent::Tool { .. } => changed(calls, rows, &entry.content),
        EntryContent::Summary { .. } => upsert(
            rows,
            Row {
                key,
                role: "summary",
                text: "Earlier work was summarized to save room.".into(),
                action: None,
            },
        ),
        _ => {}
    }
}

/// Changed records tool calls and outcomes and adds a row for each call they touch.
fn changed(calls: &mut Vec<Action>, rows: &mut Vec<Row>, content: &EntryContent) {
    let before = calls.clone();
    if !activity::record(calls, content) {
        return;
    }
    for action in calls.iter().filter(|a| !before.contains(a)) {
        upsert(
            rows,
            Row {
                key: format!("c{}", action.call_id),
                role: "tool",
                text: String::new(),
                action: Some(action.clone()),
            },
        );
    }
}

/// Upsert replaces the row with the same key, or adds it at the end.
fn upsert(rows: &mut Vec<Row>, row: Row) {
    match rows.iter_mut().find(|r| r.key == row.key) {
        Some(existing) => *existing = row,
        None => {
            rows.push(row);
            if rows.len() > ROWS {
                rows.remove(0);
            }
        }
    }
}

fn clip(text: &str) -> String {
    if text.len() <= TEXT {
        return text.to_owned();
    }
    let mut end = TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::{Chats, Launch};
    use crate::coding::tests::{coding, eventually, in_terminal, isolated};
    use axum::body::Body;
    use axum::http::{header, StatusCode};
    use axum::Router;
    use http_body_util::BodyExt;
    use reagent::session_api::saved_sessions;
    use std::path::Path;
    use tower::ServiceExt;

    const TOKEN: &str = "a-token-only-attach-tests-know";

    fn app(root: &Path) -> (Router, Arc<Chats>, Coding) {
        let coding = coding(root);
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
        let store = crate::store::Store::open(&root.join("covalent.db")).unwrap();
        let chats = Chats::with_coding(store, launch, coding.clone());
        let token = crate::access::Token(TOKEN.into());
        let router = crate::http::router(chats.clone(), None, &root.join("web"), &[], token);
        (router, chats, coding)
    }

    fn request(method: &str, uri: &str, body: Value) -> axum::extract::Request {
        axum::extract::Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    async fn post(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(request("POST", uri, body))
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn decide(
        app: &Router,
        id: &str,
        consent: &Value,
        request_id: &str,
        decision: &str,
    ) -> (StatusCode, Value) {
        let uri = format!(
            "/api/coding-sessions/{id}/approvals/{}",
            consent["approval_id"].as_str().unwrap()
        );
        let body = json!({"request_id": request_id, "decision": decision, "approval": consent["approval"]});
        post(app, &uri, body).await
    }

    async fn say(app: &Router, id: &str, text: &str) -> Value {
        let uri = format!("/api/coding-sessions/{id}/messages");
        let body = json!({"request_id": reagent::types::new_id(), "text": text});
        let (status, body) = post(app, &uri, body).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Tab is an open live view, keeping the View as the page does from the events it reads.
    struct Tab {
        body: Body,
        buffer: String,
        view: Value,
        /// first is the first event the tab read.
        first: Value,
        /// last is the type of the latest event that changed the view.
        last: String,
    }

    impl Tab {
        async fn open(app: &Router, id: &str) -> Self {
            let uri = format!("/api/coding-sessions/{id}/events");
            let response = app
                .clone()
                .oneshot(request("GET", &uri, Value::Null))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let mut tab = Tab {
                body: response.into_body(),
                buffer: String::new(),
                view: Value::Null,
                first: Value::Null,
                last: String::new(),
            };
            tab.first = tab.next().await;
            tab
        }

        /// Next reads one event and applies it as the page does, skipping any it already has.
        async fn next(&mut self) -> Value {
            loop {
                if let Some(end) = self.buffer.find("\n\n") {
                    let block: String = self.buffer.drain(..end + 2).collect();
                    let Some(data) = block.lines().find_map(|l| l.strip_prefix("data: ")) else {
                        continue;
                    };
                    let event: Value = serde_json::from_str(data).unwrap();
                    self.apply(&event);
                    return event;
                }
                let frame = tokio::time::timeout(Duration::from_secs(20), self.body.frame())
                    .await
                    .expect("no event within 20s")
                    .expect("the stream ended")
                    .unwrap();
                if let Ok(data) = frame.into_data() {
                    self.buffer.push_str(std::str::from_utf8(&data).unwrap());
                }
            }
        }

        fn apply(&mut self, event: &Value) {
            let kind = event["type"].as_str().unwrap();
            if kind == "snapshot" {
                self.view = event["view"].clone();
                self.last = kind.into();
                return;
            }
            if event["seq"].as_u64() <= self.view["seq"].as_u64() {
                return;
            }
            let view = &mut self.view;
            view["seq"] = event["seq"].clone();
            self.last = kind.into();
            match kind {
                "rows" => {
                    let rows = view["rows"].as_array_mut().unwrap();
                    for row in event["rows"].as_array().unwrap() {
                        match rows.iter_mut().find(|r| r["key"] == row["key"]) {
                            Some(existing) => *existing = row.clone(),
                            None => rows.push(row.clone()),
                        }
                    }
                }
                "preview" => {
                    let mut text = view["preview"].as_str().unwrap().to_owned();
                    if event["restarted"] == true {
                        text.clear();
                    }
                    text.push_str(event["text"].as_str().unwrap());
                    view["preview"] = json!(text);
                }
                _ => {
                    for (key, value) in event.as_object().unwrap() {
                        if !matches!(key.as_str(), "type" | "seq") {
                            view[key] = value.clone();
                        }
                    }
                }
            }
        }

        async fn until(&mut self, what: &str, done: impl Fn(&Value) -> bool) {
            let end = Instant::now() + Duration::from_secs(30);
            while !done(&self.view) {
                assert!(
                    Instant::now() < end,
                    "timed out waiting for {what}: {}",
                    self.view
                );
                self.next().await;
            }
        }
    }

    /// Last_access is the code of the Session's latest workspace request, `ok` if it was granted.
    fn last_access(id: &str) -> String {
        let page = read_saved_entries(id, None, 100).unwrap();
        page.entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.content {
                EntryContent::Tool { name, outcome, .. }
                    if name.bytes == b"request_workspace_access" =>
                {
                    Some(if outcome.ok {
                        "ok".into()
                    } else {
                        String::from_utf8_lossy(&outcome.code.bytes).into_owned()
                    })
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    fn idle(id: &str) -> bool {
        call::<SessionSnapshot>(id, &Request::GetSnapshot)
            .is_ok_and(|s| s.active_conversation_run.is_none())
    }

    fn exited(ids: &[&str]) {
        eventually("the session processes to exit", || {
            saved_sessions()
                .unwrap()
                .iter()
                .all(|s| !ids.contains(&s.session_id.as_str()) || !s.open)
        });
    }

    #[tokio::test]
    async fn only_sessions_covalent_started_here_with_reagent_can_be_viewed() {
        let Some(root) = isolated(
            "attach::tests::only_sessions_covalent_started_here_with_reagent_can_be_viewed",
        ) else {
            return;
        };
        let (app, chats, coding) = app(&root);
        let (started, begun) = coding
            .start(
                "me/proj",
                "fix-it",
                "FOLLOW_UP: hello",
                "gpt-6.1-sol",
                "high",
            )
            .unwrap();
        let id = started["session_id"].as_str().unwrap().to_owned();
        assert!(coding.ended(&begun).is_some());
        let folder = root.join("elsewhere");
        std::fs::create_dir(&folder).unwrap();
        let terminal = in_terminal(&folder);
        let chat = chats.create(None, None).unwrap().id;
        chats.send(&chat, "hello", "hello", false, &[]).unwrap();
        let mut chat_session = None;
        eventually("the chat's session to be saved", || {
            chat_session = saved_sessions()
                .unwrap()
                .into_iter()
                .find(|s| s.origin == "covalent")
                .map(|s| s.session_id);
            chat_session.is_some()
        });
        let chat_session = chat_session.unwrap();
        let approval = json!({"approval_id": "x", "deadline_at_ms": 0,
            "run": {"session": {"session_id": id, "instance_id": "i"}, "run_id": "r"}});
        for other in [
            chat_session.as_str(),
            "native-0123456789abcdef",
            &terminal,
            "0123456789abcdef",
            "0123456789ABCDEF",
        ] {
            let uri = format!("/api/coding-sessions/{other}/events");
            let response = app
                .clone()
                .oneshot(request("GET", &uri, Value::Null))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{other}");
            let (status, _) = post(
                &app,
                &format!("/api/coding-sessions/{other}/messages"),
                json!({"request_id": "r", "text": "hi"}),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
            let body = json!({"request_id": "r", "decision": "allow", "approval": approval});
            let (status, _) = post(
                &app,
                &format!("/api/coding-sessions/{other}/approvals/x"),
                body,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
        }
        let tab = Tab::open(&app, &id).await;
        assert_eq!(tab.first["type"], "snapshot");
        assert_eq!(
            (&tab.view["name"], &tab.view["repo"]),
            (&json!("fix-it"), &json!("me/proj"))
        );
        drop(tab);
        exited(&[&id, &terminal]);
    }

    #[tokio::test]
    async fn views_relay_exact_approvals_and_reagent_picks_one_winner() {
        let Some(root) =
            isolated("attach::tests::views_relay_exact_approvals_and_reagent_picks_one_winner")
        else {
            return;
        };
        let (app, _chats, coding) = app(&root);
        for folder in ["first", "second", "third", "fourth"] {
            std::fs::create_dir(root.join(folder)).unwrap();
        }
        // With no view open, the request is refused at once, as it always was.
        let (started, begun) = coding
            .start(
                "me/proj",
                "fix-it",
                "CONSENT_FIXTURE first",
                "gpt-6.1-sol",
                "high",
            )
            .unwrap();
        let id = started["session_id"].as_str().unwrap().to_owned();
        assert!(coding.ended(&begun).is_some());
        assert_eq!(last_access(&id), "permission_required");
        let nobody = json!({"approval_id": "x", "approval": {"approval_id": "x", "deadline_at_ms": 0,
            "run": {"session": {"session_id": id, "instance_id": "i"}, "run_id": "r"}}});
        let (status, body) = decide(&app, &id, &nobody, "nobody", "allow").await;
        assert_eq!(
            (status, &body["error"]),
            (StatusCode::CONFLICT, &json!("no_owner"))
        );

        let mut a = Tab::open(&app, &id).await;
        assert_eq!(a.first["type"], "snapshot");
        assert_eq!(a.view["approvals"]["available"], true, "{}", a.view);
        assert_eq!(
            say(&app, &id, "CONSENT_FIXTURE second").await["queued"],
            false
        );
        a.until("a pending request", |v| !v["consent"].is_null())
            .await;
        let consent = a.view["consent"].clone();
        let second = root.join("second").canonicalize().unwrap();
        assert_eq!(consent["path"], json!(second));
        assert_eq!(
            (&consent["missing"], &consent["plan"]),
            (&json!(false), &json!(false))
        );

        // A tab opened mid-run starts from the whole current state, the request included.
        let mut b = Tab::open(&app, &id).await;
        assert_eq!(b.first["type"], "snapshot");
        assert_eq!(b.view["consent"], consent);
        assert_eq!(b.view["run"]["activity"], "workspace_consent");
        assert_eq!(b.view["state"], "working");

        let (allow, deny) = tokio::join!(
            decide(&app, &id, &consent, "allow-from-a", "allow"),
            decide(&app, &id, &consent, "deny-from-b", "deny"),
        );
        let (winner, loser) = match (allow.0.is_success(), deny.0.is_success()) {
            (true, false) => ("allowed", deny),
            (false, true) => ("denied", allow),
            _ => panic!("expected one winner: {allow:?} {deny:?}"),
        };
        assert!(
            matches!(loser.0, StatusCode::CONFLICT | StatusCode::NOT_FOUND),
            "{loser:?}"
        );
        assert!(matches!(
            loser.1["error"].as_str(),
            Some("conflict" | "not_found")
        ));
        // Both tabs see the one outcome re:agent reported, whichever tab's answer won.
        for tab in [&mut a, &mut b] {
            tab.until("the winning decision", |v| {
                v["resolved"]["approval_id"] == consent["approval_id"]
                    && v["resolved"]["state"] == winner
            })
            .await;
            assert!(tab.view["consent"].is_null());
            tab.until("the turn to end", |v| v["state"] == "idle").await;
        }
        let granted = if winner == "allowed" {
            "ok"
        } else {
            "permission_denied"
        };
        assert_eq!(last_access(&id), granted);
        drop(b);

        // A stale reference cannot answer a newer request.
        say(&app, &id, "CONSENT_FIXTURE third").await;
        a.until("a newer request", |v| {
            !v["consent"].is_null() && v["consent"]["approval_id"] != consent["approval_id"]
        })
        .await;
        let newer = a.view["consent"].clone();
        let (status, body) = decide(&app, &id, &consent, "stale", "allow").await;
        assert_eq!(
            (status, &body["error"]),
            (StatusCode::CONFLICT, &json!("conflict"))
        );
        let (status, _) = decide(&app, &id, &newer, "deny-newer", "deny").await;
        assert_eq!(status, StatusCode::OK);
        a.until("the denial", |v| {
            v["resolved"]["approval_id"] == newer["approval_id"]
                && v["resolved"]["state"] == "denied"
        })
        .await;
        a.until("the turn to end", |v| v["state"] == "idle").await;
        assert_eq!(last_access(&id), "permission_denied");

        // The last tab leaving gives up the approvals, and the session refuses at once again.
        let cursor = call::<SessionSnapshot>(&id, &Request::GetSnapshot)
            .unwrap()
            .event_cursor;
        drop(a);
        let mut cursor = Some(cursor);
        while let Some(at) = cursor.take() {
            let read = Request::ReadEvents {
                cursor: at,
                limit: 100,
                wait_ms: 10_000,
            };
            let page = call::<EventPage>(&id, &read).unwrap();
            let released = page.events.iter().any(|e| {
                matches!(
                    e.change,
                    EventKind::WorkspaceConsentOwnerChanged { registered: false }
                )
            });
            if !released {
                cursor = Some(page.next_cursor);
            }
        }
        let (status, _) = decide(&app, &id, &newer, "after", "allow").await;
        assert_eq!(status, StatusCode::CONFLICT);
        say(&app, &id, "CONSENT_FIXTURE fourth").await;
        eventually("the unowned request to be refused", || {
            idle(&id) && last_access(&id) == "permission_required"
        });
        exited(&[&id]);
    }

    /// Open_over_tcp opens a session's event stream over a real connection, as a browser does,
    /// and returns it with the first event.
    fn open_over_tcp(address: std::net::SocketAddr, id: &str) -> (std::net::TcpStream, Value) {
        use std::io::{BufRead, BufReader, Write};
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        write!(
            stream,
            "GET /api/coding-sessions/{id}/events HTTP/1.1\r\nHost: {address}\r\n\
             Authorization: Bearer {TOKEN}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut status = String::new();
        reader.read_line(&mut status).unwrap();
        assert!(status.contains(" 200 "), "{status}");
        let mut line = String::new();
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0, "the stream ended");
            if let Some(data) = line.trim_end().strip_prefix("data: ") {
                return (stream, serde_json::from_str(data).unwrap());
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_closed_browser_connection_gives_up_the_sessions_approvals() {
        let Some(root) =
            isolated("attach::tests::a_closed_browser_connection_gives_up_the_sessions_approvals")
        else {
            return;
        };
        let (app, _chats, coding) = app(&root);
        std::fs::create_dir(root.join("gone")).unwrap();
        // A held turn keeps the process serving until the test lets the model answer.
        let (started, _) = coding
            .start("me/proj", "fix-it", "HOLD_ME please", "gpt-6.1-sol", "high")
            .unwrap();
        let id = started["session_id"].as_str().unwrap().to_owned();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = app.clone();
        tokio::spawn(async move { axum::serve(listener, server).await });

        let opened = {
            let id = id.clone();
            tokio::task::spawn_blocking(move || open_over_tcp(address, &id))
        };
        let (stream, first) = opened.await.unwrap();
        assert_eq!(first["type"], "snapshot");
        assert_eq!(first["view"]["live"], true, "{first}");
        assert_eq!(first["view"]["approvals"]["available"], true, "{first}");

        let cursor = call::<SessionSnapshot>(&id, &Request::GetSnapshot)
            .unwrap()
            .event_cursor;
        stream.shutdown(std::net::Shutdown::Both).unwrap();
        drop(stream);
        let closed = Instant::now();
        let released = {
            let id = id.clone();
            tokio::task::spawn_blocking(move || {
                let mut cursor = cursor;
                loop {
                    assert!(
                        closed.elapsed() < Duration::from_secs(60),
                        "the owner was never released"
                    );
                    let read = Request::ReadEvents {
                        cursor,
                        limit: 100,
                        wait_ms: 10_000,
                    };
                    let page = call::<EventPage>(&id, &read).unwrap();
                    if page.events.iter().any(|e| {
                        matches!(
                            e.change,
                            EventKind::WorkspaceConsentOwnerChanged { registered: false }
                        )
                    }) {
                        return closed.elapsed();
                    }
                    cursor = page.next_cursor;
                }
            })
        };
        let elapsed = released.await.unwrap();
        println!("owner released {elapsed:?} after the browser connection closed");
        assert!(
            elapsed < Duration::from_secs(5),
            "released only after {elapsed:?}"
        );

        std::fs::write(root.join("release-held-model"), b"").unwrap();
        say(&app, &id, "CONSENT_FIXTURE gone").await;
        let refused = {
            let id = id.clone();
            tokio::task::spawn_blocking(move || {
                eventually("the unowned request to be refused", || {
                    idle(&id) && last_access(&id) == "permission_required"
                })
            })
        };
        refused.await.unwrap();
        exited(&[&id]);
    }

    #[tokio::test]
    async fn a_view_shows_history_while_idle_and_follows_the_process_a_message_starts() {
        let Some(root) = isolated(
            "attach::tests::a_view_shows_history_while_idle_and_follows_the_process_a_message_starts",
        ) else {
            return;
        };
        let (app, _chats, coding) = app(&root);
        let (started, begun) = coding
            .start(
                "me/proj",
                "fix-it",
                "FOLLOW_UP: hello",
                "gpt-6.1-sol",
                "high",
            )
            .unwrap();
        let id = started["session_id"].as_str().unwrap().to_owned();
        assert!(coding.ended(&begun).is_some());
        exited(&[&id]);

        let mut a = Tab::open(&app, &id).await;
        assert_eq!(a.view["live"], false);
        assert_eq!(a.view["approvals"]["available"], false);
        let said = |v: &Value, role: &str, text: &str| {
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["role"] == role && r["text"].as_str().unwrap().contains(text))
                .count()
        };
        assert_eq!(said(&a.view, "user", "FOLLOW_UP: hello"), 1);
        assert_eq!(said(&a.view, "assistant", "Done."), 1);

        assert_eq!(say(&app, &id, "FOLLOW_UP: again").await["queued"], false);
        a.until("the started process", |v| v["live"] == true).await;
        assert_eq!(a.last, "snapshot");
        a.until("the second reply", |v| {
            said(v, "assistant", "Done.") == 2 && v["state"] == "idle"
        })
        .await;

        let b = Tab::open(&app, &id).await;
        assert_eq!(b.view["live"], true);
        assert_eq!(said(&b.view, "user", "FOLLOW_UP: again"), 1);
        assert_eq!(said(&b.view, "assistant", "Done."), 2);
        drop((a, b));
        exited(&[&id]);
    }
}
