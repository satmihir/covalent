//! Incognito chats live only in this process: an in-memory re:agent Session for the model's
//! context and a list of messages for the thread, both gone when the chat ends, idles out, or
//! Covalent stops. Nothing of them goes to the store, to memory, to a title or to the disk, and
//! they never read personalization or memory. See docs/covalent-incognito-design.md.
//!
//! Requests reach these functions only through the HTTP layer, which sends every request about
//! an incognito ID here and refuses the rest. Nothing here falls back to a saved Session: an ID
//! that is not live is ended, and a request for it gets `410`, or `404` after a restart.

use super::{Chats, Event, Failure, Preview, Reply, PROMPT, SESSION_LIVE_RUNS, SPOKEN};
use crate::store::{Chat, Message};
use reagent::session_api::{
    self, PlanMode, PreviewCursor, RunKind, RunRef, SessionApi, SessionOptions,
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// IDLE is how long an incognito chat with no request and no reply in progress lives on.
const IDLE: Duration = Duration::from_secs(30 * 60);

/// ENDED bounds how many ended IDs are remembered, to answer them `410` rather than `404`.
const ENDED: usize = 4096;

/// MESSAGE_LIMIT bounds one incognito message; the thread lives in memory.
const MESSAGE_LIMIT: usize = 2 << 20;

/// INCOGNITO replaces the prompt's personalization, memory and files sections.
const INCOGNITO: &str = "# Incognito

This conversation is incognito. Covalent keeps it only in memory until it ends, and it is not \
saved, titled or searchable later. You know nothing about the user from personalization, \
pinned facts or earlier chats, and you cannot save anything for later chats. If the user asks \
you to remember something, say that an incognito chat can't, and that a regular chat can. You \
have no tools here except web search, if offered: no files, pictures or coding sessions. Don't \
claim to remember earlier conversations.

";

/// Ends_incognito reports whether spoken words ask to end the chat, as `endsIncognito` in the
/// web app does: "end incognito", "exit incognito mode", "please leave incognito chat".
pub(super) fn ends_incognito(text: &str) -> bool {
    let lower = text.to_lowercase();
    let cleaned: String = lower
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    let mut words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.first() == Some(&"please") {
        words.remove(0);
    }
    if words.last() == Some(&"please") {
        words.pop();
    }
    matches!(
        words.as_slice(),
        [verb, "incognito"] | [verb, "incognito", "mode" | "chat"]
            if ["end", "exit", "leave", "stop", "close", "quit"].contains(verb)
    )
}

/// Instructions are the regular prompt without what an incognito chat can't use.
pub(super) fn instructions() -> String {
    let start = PROMPT.find("# Personalization").unwrap_or(PROMPT.len());
    let end = PROMPT.find("# Guiding principle").unwrap_or(PROMPT.len());
    let mut text = PROMPT[..start].to_owned();
    text.push_str(INCOGNITO);
    if end > start {
        text.push_str(&PROMPT[end..]);
    }
    text.trim_end().to_owned()
}

/// Incognito holds the live incognito chats and remembers recently ended IDs.
pub(crate) struct Incognito {
    rooms: Mutex<HashMap<String, Arc<Room>>>,
    ended: Mutex<VecDeque<String>>,
    idle: Duration,
    sweeping: std::sync::Once,
}

impl Incognito {
    pub(crate) fn new() -> Self {
        // A test can shorten the idle time; nothing else should.
        let idle = std::env::var("COVALENT_INCOGNITO_IDLE_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis)
            .unwrap_or(IDLE);
        Self {
            rooms: Mutex::new(HashMap::new()),
            ended: Mutex::new(VecDeque::new()),
            idle,
            sweeping: std::sync::Once::new(),
        }
    }

    fn room(&self, id: &str) -> Option<Arc<Room>> {
        self.rooms.lock().unwrap().get(id).cloned()
    }

    fn remember_ended(&self, id: &str) {
        let mut ended = self.ended.lock().unwrap();
        if !ended.iter().any(|known| known == id) {
            ended.push_back(id.to_owned());
        }
        while ended.len() > ENDED {
            ended.pop_front();
        }
    }
}

/// Room is one incognito chat: its live Session and what its thread shows.
struct Room {
    api: SessionApi,
    state: Mutex<State>,
}

struct State {
    chat: Chat,
    messages: Vec<Message>,
    /// requests maps each admitted request ID to what it asked, for an identical retry.
    requests: HashMap<String, String>,
    seen: Instant,
}

impl Room {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn ended() -> Failure {
    Failure::new(
        410,
        "incognito_ended",
        "This incognito chat has ended. Nothing of it was saved.",
    )
}

fn unsupported() -> Failure {
    Failure::new(
        403,
        "incognito_unsupported",
        "Incognito chats take only typed or spoken messages.",
    )
}

impl Chats {
    /// Is_incognito reports whether `id` is a live incognito chat.
    pub fn is_incognito(&self, id: &str) -> bool {
        self.incognito.rooms.lock().unwrap().contains_key(id)
    }

    /// Incognito_known reports whether `id` is, or recently was, an incognito chat.
    pub fn incognito_known(&self, id: &str) -> bool {
        self.is_incognito(id) || self.incognito.ended.lock().unwrap().iter().any(|e| e == id)
    }

    /// Create_incognito opens an in-memory Session with no tools but web search, and nothing of
    /// the user's: no personalization, memory, folder, MCP servers or coding.
    pub fn create_incognito(
        self: &Arc<Self>,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<Chat, Failure> {
        if let Some(model) = model {
            super::offered(model, effort)?;
        } else if effort.is_some() {
            let mut config =
                serde_json::json!({"model": self.launch.model.as_deref().unwrap_or("")});
            reagent::provider::configure(&mut config)
                .map_err(|error| Failure::new(400, "invalid_argument", error))?;
            super::offered(config["model"].as_str().unwrap_or(""), effort)?;
        }
        let options = self.launch.incognito_options(model.map(|m| (m, effort)));
        let api = session_api::open_session(options).map_err(Failure::from)?;
        let snapshot = api.get_snapshot()?;
        let id = snapshot.session.session_id.clone();
        let now = super::now_ms();
        let chat = Chat {
            id: id.clone(),
            title: None,
            created_at_ms: now,
            updated_at_ms: now,
            model: Some(snapshot.model.clone()),
            effort: Some(snapshot.reasoning_effort.clone()),
            archived_at_ms: None,
            workspace: None,
            workspace_shared: false,
            mcp_disabled: vec![],
        };
        let room = Arc::new(Room {
            api,
            state: Mutex::new(State {
                chat: chat.clone(),
                messages: vec![],
                requests: HashMap::new(),
                seen: Instant::now(),
            }),
        });
        self.incognito.rooms.lock().unwrap().insert(id, room);
        self.sweep_incognito();
        Ok(chat)
    }

    /// Incognito_get returns an incognito chat and its messages, as `get` does for others.
    pub fn incognito_get(&self, id: &str) -> Result<(Chat, Vec<Message>), Failure> {
        let room = self.incognito.room(id).ok_or_else(ended)?;
        let mut state = room.lock();
        state.seen = Instant::now();
        Ok((state.chat.clone(), state.messages.clone()))
    }

    /// Send_incognito admits a typed or spoken message into an incognito chat. Exactly the
    /// user's words reach the model, with the spoken note for a spoken turn; an identical retry
    /// of an admitted request returns the thread without sending again.
    pub fn send_incognito(
        self: &Arc<Self>,
        id: &str,
        request_id: &str,
        text: &str,
        spoken: bool,
        attachments: &[String],
        target: &crate::confirmation::Target,
    ) -> Result<Vec<Message>, Failure> {
        use crate::confirmation::Target;
        if !attachments.is_empty() || matches!(target, Target::Id(_)) {
            return Err(unsupported());
        }
        if text.trim().is_empty() {
            return Err(Failure::new(400, "invalid_argument", "message is empty"));
        }
        if request_id.trim().is_empty() || request_id.len() > 128 {
            return Err(Failure::new(
                400,
                "invalid_argument",
                "request_id must be nonblank and at most 128 bytes",
            ));
        }
        if text.len() > MESSAGE_LIMIT {
            return Err(Failure::new(400, "invalid_argument", super::TEXT_TOO_LONG));
        }
        let room = self.incognito.room(id).ok_or_else(ended)?;
        // Saying "end incognito" ends the chat from any voice client, the iPhone app's too. The
        // words reach no model.
        if spoken && ends_incognito(text) {
            drop(room);
            self.end_incognito(id)?;
            return Err(Failure::new(
                410,
                "incognito_ended",
                "Incognito chat ended. Nothing of it was saved.",
            ));
        }
        // The state lock serializes admission in this chat, so a retry sees what came first.
        let mut state = room.lock();
        state.seen = Instant::now();
        let asked = serde_json::json!({"text": text, "spoken": spoken}).to_string();
        if let Some(recorded) = state.requests.get(request_id) {
            if *recorded != asked {
                return Err(Failure::new(
                    409,
                    "request_conflict",
                    "request_id is already in use",
                ));
            }
            return Ok(state.messages.clone());
        }
        if room.api.get_snapshot()?.live_runs.len() >= SESSION_LIVE_RUNS {
            return Err(Failure::new(
                409,
                "busy",
                "Too many replies are waiting. Wait for one to finish.",
            ));
        }
        let admitted = if spoken {
            room.api
                .send_message_with_note(request_id, text.as_bytes(), SPOKEN, PlanMode::Keep)
        } else {
            room.api
                .send_message(request_id, text.as_bytes(), PlanMode::Keep)
        };
        // An in-memory Session cannot be reopened; a full one ends the conversation's growth,
        // never falls back to a saved copy.
        let admitted = admitted.map_err(|error| {
            if error.code == "resource_exhausted" {
                Failure::new(
                    409,
                    "incognito_full",
                    "This incognito chat is too long to continue. Start a new one.",
                )
            } else {
                Failure::from(error)
            }
        })?;
        let run = admitted
            .run
            .ok_or_else(|| Failure::new(500, "internal", "message admitted without a Run"))?;
        let now = super::now_ms();
        let user = Message {
            id: request_id.into(),
            chat_id: id.into(),
            role: "user".into(),
            text: text.into(),
            status: "complete".into(),
            reason: None,
            created_at_ms: now,
            sources: vec![],
            images: vec![],
            activity: vec![],
            mcp_effect_unknown: false,
            attachments: vec![],
            has_coding_reply: false,
            widget: None,
            confirmation_response: None,
        };
        let reply = Message {
            id: run.run_id.clone(),
            role: "assistant".into(),
            text: String::new(),
            status: "pending".into(),
            ..user.clone()
        };
        state.requests.insert(request_id.into(), asked);
        state.messages.push(user.clone());
        state.messages.push(reply.clone());
        state.chat.updated_at_ms = now;
        let messages = state.messages.clone();
        self.previews
            .lock()
            .unwrap()
            .insert(run.run_id.clone(), (id.into(), Preview::default()));
        let _ = self.events.send(Event::Admitted {
            chat_id: id.into(),
            messages: vec![user, reply],
        });
        drop(state);
        let chats = self.clone();
        let (id, api) = (id.to_owned(), room.api.clone());
        std::thread::spawn(move || chats.await_incognito(&id, &api, &run));
        Ok(messages)
    }

    /// Await_incognito streams a reply's previews and records how it ended, in memory only.
    fn await_incognito(&self, id: &str, api: &SessionApi, run: &RunRef) {
        let mut cursor: Option<PreviewCursor> = None;
        while let Ok(page) = api.read_preview(run, cursor, 30_000, None) {
            if page.finished {
                break;
            }
            let before = cursor.map_or((false, false), |c| (c.searching, c.generating));
            let busy = before != (page.searching, page.generating);
            cursor = Some(page.next);
            if page.restarted || !page.text.is_empty() || busy {
                self.preview(id, &run.run_id, &page);
            }
        }
        let mut sources = vec![];
        let (text, status, reason) = match api.wait_run(run).map(|info| info.result) {
            Ok(Some(result)) => {
                let text = String::from_utf8_lossy(&result.reply).into_owned();
                sources = result.sources;
                match result.status.as_str() {
                    "completed" | "refused" => (text, "complete", None),
                    "cancelled" => (text, "cancelled", None),
                    status if result.reason.is_empty() => (text, "failed", Some(status.to_owned())),
                    _ => (text, "failed", Some(result.reason)),
                }
            }
            Ok(None) => (
                String::new(),
                "failed",
                Some("the Run ended without a result".into()),
            ),
            Err(error) => (String::new(), "failed", Some(error.message)),
        };
        self.previews.lock().unwrap().remove(&run.run_id);
        // A chat that ended meanwhile is gone, and so is what its reply said.
        let Some(room) = self.incognito.room(id) else {
            return;
        };
        let mut state = room.lock();
        let Some(reply) = state.messages.iter_mut().find(|m| m.id == run.run_id) else {
            return;
        };
        reply.text = text;
        reply.status = status.into();
        reply.reason = reason;
        reply.sources = sources;
        let message = reply.clone();
        state.seen = Instant::now();
        let _ = self.events.send(Event::Message { message });
    }

    /// Incognito_reply returns one of an incognito chat's replies for reading aloud, or None
    /// when `id` is not incognito at all.
    pub(super) fn incognito_reply(
        &self,
        id: &str,
        message_id: &str,
    ) -> Option<Result<Reply, Failure>> {
        if !self.incognito_known(id) {
            return None;
        }
        let Some(room) = self.incognito.room(id) else {
            return Some(Err(ended()));
        };
        // The state lock comes first, as in await_incognito, which removes the preview and
        // records the final text under it: a read sees one or the other.
        let mut state = room.lock();
        state.seen = Instant::now();
        let Some(message) = state
            .messages
            .iter()
            .find(|m| m.id == message_id && m.role == "assistant")
        else {
            return Some(Err(Failure::new(404, "not_found", "no such reply")));
        };
        Some(Ok(match message.status.as_str() {
            "pending" => Reply::Pending(
                self.previews
                    .lock()
                    .unwrap()
                    .get(message_id)
                    .map(|(_, p)| p.text.clone())
                    .unwrap_or_default(),
            ),
            "complete" => Reply::Complete(message.text.clone()),
            _ => Reply::Ended,
        }))
    }

    /// Cancel_incognito asks every unfinished Run of an incognito chat to stop.
    pub fn cancel_incognito(&self, id: &str) -> Result<(), Failure> {
        let room = self.incognito.room(id).ok_or_else(ended)?;
        room.lock().seen = Instant::now();
        for run in room.api.get_snapshot()?.live_runs {
            if run.kind == RunKind::Conversation {
                room.api.cancel_run(&run.run)?;
            }
        }
        Ok(())
    }

    /// End_incognito stops an incognito chat's replies and forgets it. Ending one that has
    /// already ended succeeds, so a retried request is harmless.
    pub fn end_incognito(&self, id: &str) -> Result<(), Failure> {
        let room = self.incognito.rooms.lock().unwrap().remove(id);
        self.incognito.remember_ended(id);
        let Some(room) = room else {
            return Ok(());
        };
        if let Ok(snapshot) = room.api.get_snapshot() {
            for run in snapshot.live_runs {
                let _ = room.api.cancel_run(&run.run);
            }
        }
        {
            let state = room.lock();
            let mut previews = self.previews.lock().unwrap();
            for message in &state.messages {
                previews.remove(&message.id);
            }
        }
        let _ = room.api.close();
        drop(room);
        let _ = self.events.send(Event::Deleted { chat_id: id.into() });
        Ok(())
    }

    /// Sweep_incognito starts, once, the thread that ends incognito chats left idle.
    fn sweep_incognito(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let idle = self.incognito.idle;
        self.incognito.sweeping.call_once(move || {
            let every = (idle / 4).clamp(Duration::from_millis(50), Duration::from_secs(60));
            std::thread::spawn(move || loop {
                std::thread::sleep(every);
                let Some(chats) = me.upgrade() else { return };
                let rooms: Vec<(String, Arc<Room>)> = chats
                    .incognito
                    .rooms
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(id, room)| (id.clone(), room.clone()))
                    .collect();
                for (id, room) in rooms {
                    let quiet = {
                        let state = room.lock();
                        state.seen.elapsed() >= idle
                            && !state.messages.iter().any(|m| m.status == "pending")
                    };
                    if quiet {
                        let _ = chats.end_incognito(&id);
                    }
                }
            });
        });
    }

    #[cfg(test)]
    pub(crate) fn incognito_session(&self, id: &str) -> Option<SessionApi> {
        self.incognito.room(id).map(|room| room.api.clone())
    }
}

impl super::Launch {
    /// Incognito_options returns the settings of an incognito chat's Session: in memory, so
    /// re:agent writes no checkpoint or trace; tool-free, so it has no folder, host tools or
    /// MCP; and with web search, which the provider runs.
    pub fn incognito_options(&self, chosen: Option<(&str, Option<&str>)>) -> SessionOptions {
        let (model, effort) = match chosen {
            Some((model, effort)) => (Some(model.to_owned()), effort.map(str::to_owned)),
            None => (self.model.clone(), self.effort.clone()),
        };
        SessionOptions {
            // Tool-free Sessions open no workspace; this path is never created.
            workspace: self.data.join("incognito-has-no-folder"),
            model,
            reasoning_effort: effort,
            scripted: self.scripted.clone(),
            instructions: Some(instructions()),
            in_memory: true,
            checkpoint: false,
            tool_free: true,
            agents: false,
            exec: false,
            web_search: true,
            image_generation: false,
            mcp_image_results: false,
            max_steps: super::MAX_STEPS,
            max_tool_calls: super::MAX_TOOL_CALLS,
            origin: Some("covalent-incognito".into()),
            ..SessionOptions::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_incognito_session_is_in_memory_tool_free_and_knows_nothing_of_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let launch = super::super::Launch {
            model: Some("gpt-6-luna".into()),
            effort: None,
            title_model: None,
            title_effort: None,
            scripted: None,
            data: dir.path().to_path_buf(),
            mcp_servers: vec!["lan".into()],
            google: None,
            images: true,
        };
        let options = launch.incognito_options(None);
        assert!(options.in_memory && !options.checkpoint && options.tool_free);
        assert!(
            options.host_tools.is_empty(),
            "no remember, search_memory or coding"
        );
        assert!(options.mcp_servers.is_empty() && options.mcp_host_servers.is_empty());
        assert!(!options.image_generation && !options.mcp_image_results && !options.exec);
        assert!(options.web_search);
        assert!(!options.workspace.exists(), "no folder is made for it");
        let text = options.instructions.unwrap();
        for absent in [
            "remember tool",
            "search_memory",
            "[Personalization]",
            "[Memory]",
            "own folder",
        ] {
            assert!(!text.contains(absent), "{absent}");
        }
        assert!(text.contains("This conversation is incognito."));
        assert!(text.contains("# Guiding principle"));
    }

    #[test]
    fn only_a_plain_request_to_end_incognito_ends_it() {
        for said in [
            "End incognito",
            "end incognito.",
            "Exit incognito mode!",
            "please leave incognito",
            "Stop incognito chat please",
        ] {
            assert!(ends_incognito(said), "{said}");
        }
        for said in [
            "incognito",
            "end the incognito chat about bread",
            "how do I end incognito",
            "end incognito and tell me a joke",
        ] {
            assert!(!ends_incognito(said), "{said}");
        }
    }
}
