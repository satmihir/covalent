use crate::chats::Failure;
use distill::{Error, Fact, Pinned, Source};
use reagent::session_api::{HostTool, HostToolCall, HostToolOutcome};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

/// REMEMBER names the tool a chat pins facts with.
pub const REMEMBER: &str = "remember";

/// Memory is what every chat knows about the user from earlier chats.
pub struct Memory {
    /// The lock keeps two chats from saving over each other.
    pinned: Mutex<Pinned>,
}

impl Memory {
    /// Open keeps memory in its own folder of Covalent's data.
    pub fn open(data: &Path) -> Self {
        Self {
            pinned: Mutex::new(Pinned::new(data.join("memory"))),
        }
    }

    /// Context is what a chat is told, or None before anything was pinned. A memory that cannot
    /// be read is left out rather than stopping the chat.
    pub fn context(&self) -> Option<String> {
        self.pinned.lock().unwrap().context().unwrap_or_else(|e| {
            eprintln!("covalent: {e}");
            None
        })
    }

    /// List returns the pinned facts, oldest first.
    pub fn list(&self) -> Result<Vec<Fact>, Failure> {
        Ok(self.pinned.lock().unwrap().facts()?)
    }

    pub fn edit(&self, id: &str, text: &str, now_ms: i64) -> Result<Fact, Failure> {
        Ok(self.pinned.lock().unwrap().edit(id, text, now_ms)?)
    }

    pub fn remove(&self, id: &str) -> Result<(), Failure> {
        Ok(self.pinned.lock().unwrap().remove(id)?)
    }

    pub fn undo(&self, id: &str) -> Result<(), Failure> {
        Ok(self.pinned.lock().unwrap().undo(id)?)
    }

    /// Answer saves the fact a `remember` call carries.
    pub fn answer(&self, call: &HostToolCall, source: Source, now_ms: i64) -> HostToolOutcome {
        let text = call.arguments["fact"].as_str().unwrap_or("");
        // Models fill an optional ID they have no use for with an empty string.
        let replaces = call.arguments["replaces"]
            .as_str()
            .filter(|id| !id.is_empty());
        let saved = self
            .pinned
            .lock()
            .unwrap()
            .remember(text, replaces, Some(source), now_ms);
        match saved {
            Ok(saved) => HostToolOutcome {
                ok: true,
                message: String::new(),
                data: json!({"id": saved.fact.id, "saved": saved.new,
                    "note": if saved.new { "The user is shown what you saved." } else { "This was pinned already." }}),
            },
            Err(error) => HostToolOutcome {
                ok: false,
                message: error.to_string(),
                data: Value::Null,
            },
        }
    }
}

/// Tool declares `remember` to a new chat.
pub fn tool() -> HostTool {
    HostTool {
        name: REMEMBER.into(),
        description: distill::REMEMBER.into(),
        input_schema: distill::remember_schema(),
        read_only: false,
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let (status, code) = match error {
            Error::NotFound(_) => (404, "not_found"),
            Error::Full(_) | Error::Refused(_) => (400, "invalid_argument"),
            Error::Io(_) | Error::Store(_) => (500, "memory"),
        };
        Self::new(status, code, error.to_string())
    }
}
