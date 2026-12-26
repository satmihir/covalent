//! Notes are taken of chats that went quiet, in the background. Chats look them up with
//! `search_memory`, and the Memory screen shows them.

use super::{now_ms, Chats, Failure, Said};
use crate::memory::{around, speaker};
use distill::{Note, READ};
use reagent::session_api::SessionOptions;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// PAUSE is how long to wait once every quiet chat was read, and TROUBLE after a model failed.
const PAUSE: Duration = Duration::from_secs(60);
const TROUBLE: Duration = Duration::from_secs(60 * 60);

/// TRIES is how often a model may answer with something else than notes before a chat is passed over.
const TRIES: usize = 3;

/// EXCERPT bounds in bytes how much of a message is shown with a note.
const EXCERPT: usize = 400;

/// Noted is a note with the messages it rests on.
#[derive(Clone, Debug, Serialize)]
pub struct Noted {
    pub id: String,
    pub topic: String,
    pub text: String,
    /// date is the day it was last said, as YYYY-MM-DD.
    pub date: String,
    pub said: Vec<Said>,
}

impl Chats {
    /// Take_notes has a model read each chat that goes quiet, in a thread of its own.
    pub fn take_notes(self: &Arc<Self>, model: String, effort: Option<String>) {
        let options = SessionOptions {
            model: Some(model),
            reasoning_effort: effort,
            instructions: Some(READ.into()),
            ..self.launch.title_options()
        };
        let chats = self.clone();
        std::thread::spawn(move || loop {
            let pause = match chats.note_next(&options) {
                Ok(true) => continue,
                Ok(false) => PAUSE,
                Err(error) => {
                    eprintln!("covalent: take notes of a chat: {error}");
                    TROUBLE
                }
            };
            std::thread::sleep(pause);
        });
    }

    /// Note_next takes notes of one chat, and says whether there was one to read.
    fn note_next(&self, options: &SessionOptions) -> Result<bool, String> {
        let day = |at_ms| self.store.lock().unwrap().day(at_ms).unwrap_or_default();
        let unread = self.memory.unread(now_ms(), day);
        let Some(reading) = unread.map_err(|e| e.to_string())? else {
            return Ok(false);
        };
        for _ in 0..TRIES {
            let reply = crate::evidence::ask(options.clone(), &reading.question)?;
            match self.memory.note(&reading, &reply) {
                Ok(()) => return Ok(true),
                Err(distill::Error::Refused(reason)) => eprintln!("covalent: notes: {reason}"),
                Err(error) => return Err(error.to_string()),
            }
        }
        eprintln!("covalent: a chat is passed over, as no answer was notes");
        let passed_over = self.memory.note(&reading, "{}");
        passed_over.map(|()| true).map_err(|e| e.to_string())
    }

    /// Notes lists what was noted, the latest first.
    pub fn notes(&self) -> Result<Vec<Noted>, Failure> {
        let notes = self.memory.notes();
        let store = self.store.lock().unwrap();
        notes
            .into_iter()
            .map(|note| {
                let mut said = Vec::new();
                for origin in note.said() {
                    // Its chat may have been deleted since the notes were listed.
                    let Some(message) = store.message(&origin.turn)? else {
                        continue;
                    };
                    said.push(Said {
                        chat: store.chat(&origin.session)?.and_then(|chat| chat.title),
                        date: store.day(origin.at_ms)?,
                        speaker: if message.role == "user" {
                            speaker(distill::Role::User)
                        } else {
                            speaker(distill::Role::Assistant)
                        },
                        chat_id: origin.session.clone(),
                        id: message.id,
                        text: around(&message.text, &note.text, EXCERPT),
                    });
                }
                Ok(Noted {
                    date: store.day(note.at_ms())?,
                    id: note.id,
                    topic: note.topic,
                    text: note.text,
                    said,
                })
            })
            .collect()
    }

    /// Dated writes notes as a chat is given them.
    pub(super) fn dated(&self, notes: Vec<Note>) -> Result<Vec<Value>, Failure> {
        let store = self.store.lock().unwrap();
        notes
            .into_iter()
            .map(|note| {
                let date = store.day(note.at_ms())?;
                Ok(json!({"date": date, "topic": note.topic, "note": note.text}))
            })
            .collect()
    }

    /// Remove_note deletes a note that is wrong. The messages it came from stay.
    pub fn remove_note(&self, id: &str) -> Result<(), Failure> {
        self.memory.remove_note(id)
    }
}
