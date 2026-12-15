//! Conversation answers are display metadata, never workspace or tool approvals.
use reagent::session_api::{BlockView, ContentBytes, EntryContent, HostToolOutcome};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

pub const PROMPT: &str = "\n\nWhen one ordinary Yes/No conversation answer is useful, use \
    show_confirmation once, after gathering information. Include all context the user must \
    agree to (including the complete coding read-back when applicable). Do not execute the \
    proposed action before their answer. After success finish with exactly the returned \
    fallback_text and wait for the next user message. Ask open-ended questions normally. \
    Requested follow-ups on an existing, already-approved coding session do not need \
    show_confirmation or a new read-back; execute session_send, session_ask, session_status \
    or session_read directly. New session starts and user-requested stops still need confirmation. \
    This is not a tool approval: never use it for workspace, trust, or permission requests.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    Yes,
    No,
}
impl Value {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::No => "no",
        }
    }
    pub fn text(self) -> &'static str {
        match self {
            Self::Yes => "Yes",
            Self::No => "No",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Button,
    Text,
    Voice,
}
impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Text => "text",
            Self::Voice => "voice",
        }
    }
}

/// Absence is legacy auto-binding; explicit null asserts no observed question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Absent,
    None,
    Id(String),
}
impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Option::<String>::deserialize(d).map(|v| v.map(Self::Id).unwrap_or(Self::None))
    }
}
impl Serialize for Target {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            // Serialization is used in durable fingerprints. No JSON scalar can
            // represent absence without colliding with null or a valid string ID.
            Self::Absent => json!({"absent": true}).serialize(s),
            Self::None => s.serialize_none(),
            Self::Id(id) => s.serialize_str(id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub request_id: String,
    pub value: Value,
    pub source: Source,
    pub user_message_id: Option<String>,
    pub reply_message_id: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub widget_id: String,
    pub value: Value,
    pub source: Source,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Widget {
    #[serde(rename = "type")]
    pub kind: String,
    pub version: u32,
    pub id: String,
    pub revision: u64,
    pub prompt: String,
    pub state: String,
    pub response: Option<Response>,
    pub reason: Option<String>,
    #[serde(skip)]
    pub message_id: String,
    #[serde(skip)]
    pub source_call_id: String,
}
#[derive(Clone, Debug)]
pub struct Receipt {
    pub widget: Widget,
    pub chat_id: String,
    pub fingerprint: String,
    pub message_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub call_id: String,
    pub prompt: String,
}

pub fn normalize(text: &str) -> Option<Value> {
    let text = text.trim();
    let text = text.strip_suffix(['.', '!', '?']).unwrap_or(text);
    if text.eq_ignore_ascii_case("yes") {
        Some(Value::Yes)
    } else if text.eq_ignore_ascii_case("no") {
        Some(Value::No)
    } else {
        None
    }
}
pub fn fallback(prompt: &str) -> String {
    format!("{prompt}\n\nReply Yes or No.")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    prompt: String,
}
fn prompt(arguments: &Json) -> Result<String, &'static str> {
    let args: Arguments = serde_json::from_value(arguments.clone())
        .map_err(|_| "show_confirmation requires exactly one string field: prompt")?;
    let prompt = args.prompt.trim();
    if prompt.is_empty()
        || prompt.len() > 2048
        || args
            .prompt
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err("prompt must be nonblank, at most 2048 UTF-8 bytes, with no controls except newline/tab");
    }
    Ok(prompt.to_owned())
}
pub fn answer(arguments: &Json) -> HostToolOutcome {
    match prompt(arguments) {
        Ok(prompt) => {
            let data = json!({
                "type":"confirmation", "version":1, "fallback_text":fallback(&prompt)
            });
            // Pinned re:agent observations.rs::capture caps EACH field at 4096
            // bytes, in addition to the 8192-byte entry budget. Avoid repeating
            // the question, and count JSON escaping; never publish partial data.
            // HostToolCall gives parsed JSON, so raw argument whitespace remains
            // protected by the collector's completeness checks, not this bound.
            if data.to_string().len() > 4096 || arguments.to_string().len() > 4096 {
                return HostToolOutcome {
                    ok: false,
                    message: "confirmation exceeds the complete tool-result observation limit; shorten the prompt or ask in ordinary text".into(),
                    data: Json::Null,
                };
            }
            HostToolOutcome {
                ok: true,
                message: String::new(),
                data,
            }
        }
        Err(message) => HostToolOutcome {
            ok: false,
            message: message.into(),
            data: Json::Null,
        },
    }
}
fn complete(bytes: &ContentBytes) -> bool {
    bytes.omitted_bytes == 0 && bytes.original_bytes == bytes.bytes.len() as u64
}
fn text(bytes: &ContentBytes) -> Option<&str> {
    complete(bytes)
        .then(|| std::str::from_utf8(&bytes.bytes).ok())
        .flatten()
}

/// Feed only entries attributed to the exact Run, before lossy activity projection.
/// A gap or incomplete projection fails closed; duplicate observations are harmless.
#[derive(Default)]
pub struct Collector {
    calls: BTreeMap<String, String>,
    outcomes: BTreeMap<String, Json>,
    invalid: bool,
}
impl Collector {
    pub fn record(&mut self, entry: &EntryContent) {
        match entry {
            EntryContent::Assistant {
                blocks,
                omitted_blocks,
                ..
            } => {
                // Provider-native metadata and hidden reasoning are not tool payloads.
                // Omitted visible blocks could conceal a second successful candidate.
                if *omitted_blocks != 0 {
                    self.invalid = true;
                }
                for block in blocks {
                    match block {
                        BlockView::Omitted {
                            reason: reagent::session_api::OmissionReason::UnknownKind,
                            ..
                        } => self.invalid = true,
                        BlockView::ToolCall {
                            call_id,
                            name,
                            arguments,
                        } => {
                            let Some(name) = text(name) else {
                                self.invalid = true;
                                continue;
                            };
                            if name != "show_confirmation" {
                                continue;
                            }
                            let Some(id) = text(call_id).filter(|id| !id.is_empty()) else {
                                self.invalid = true;
                                continue;
                            };
                            if !complete(arguments) {
                                self.invalid = true;
                                continue;
                            }
                            let Ok(args) = serde_json::from_slice::<Json>(&arguments.bytes) else {
                                continue;
                            };
                            let Ok(prompt) = prompt(&args) else {
                                continue;
                            };
                            if self.calls.get(id).is_some_and(|old| old != &prompt) {
                                self.invalid = true;
                            }
                            self.calls.insert(id.into(), prompt);
                        }
                        _ => {}
                    }
                }
            }
            EntryContent::Tool {
                call_id,
                name,
                outcome,
            } => {
                let Some(name) = text(name) else {
                    self.invalid = true;
                    return;
                };
                if name != "show_confirmation" {
                    return;
                }
                let Some(id) = text(call_id).filter(|id| !id.is_empty()) else {
                    self.invalid = true;
                    return;
                };
                if outcome.effect_unknown
                    || outcome.truncated
                    || [
                        &outcome.code,
                        &outcome.message,
                        &outcome.data,
                        &outcome.workspace,
                        &outcome.effect,
                    ]
                    .iter()
                    .any(|b| !complete(b))
                {
                    self.invalid = true;
                    return;
                }
                if !outcome.ok {
                    return;
                }
                let Ok(data) = serde_json::from_slice::<Json>(&outcome.data.bytes) else {
                    self.invalid = true;
                    return;
                };
                if self.outcomes.get(id).is_some_and(|old| old != &data) {
                    self.invalid = true;
                }
                self.outcomes.insert(id.into(), data);
            }
            EntryContent::Omitted { .. } => self.invalid = true,
            _ => {}
        }
    }
    pub fn finish(&self, final_text: &str) -> Option<Candidate> {
        if self.invalid {
            return None;
        }
        let mut candidates = Vec::new();
        for (id, data) in &self.outcomes {
            let Some(prompt) = self.calls.get(id) else {
                return None;
            };
            if *data != answer(&json!({"prompt":prompt})).data {
                return None;
            }
            candidates.push(Candidate {
                call_id: id.clone(),
                prompt: prompt.clone(),
            });
        }
        if candidates.len() != 1 {
            return None;
        }
        let candidate = candidates.pop()?;
        (final_text.trim() == fallback(&candidate.prompt)).then_some(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(text: &str) -> Json {
        json!({"bytes":text.as_bytes(), "original_bytes":text.len(), "omitted_bytes":0})
    }
    fn entries(id: &str, args: Json) -> [EntryContent; 2] {
        let outcome = answer(&args);
        [serde_json::from_value(json!({"kind":"assistant", "omitted_blocks":0, "native_bytes_omitted":0,
            "blocks":[{"kind":"tool_call", "call_id":bytes(id), "name":bytes("show_confirmation"), "arguments":bytes(&args.to_string())}]})).unwrap(),
         serde_json::from_value(json!({"kind":"tool", "call_id":bytes(id), "name":bytes("show_confirmation"),
            "outcome":{"ok":outcome.ok, "code":bytes("ok"), "message":bytes(&outcome.message), "data":bytes(&outcome.data.to_string()),
            "workspace":bytes(""), "truncated":false, "effect":bytes("none"), "effect_unknown":false}})).unwrap()]
    }
    #[test]
    fn strict_arguments_and_utf8_byte_bound() {
        for args in [
            json!({}),
            json!({"prompt":null}),
            json!({"prompt":"?","action":"run"}),
            json!({"prompt":" \n\t"}),
            json!({"prompt":"bad\u{0}"}),
            json!({"prompt":"bad\r"}),
            json!({"prompt":"é".repeat(1025)}),
        ] {
            assert!(!answer(&args).ok, "{args}");
        }
        // The raw UTF-8 limit and the dependency's encoded-result limit are separate.
        assert!(prompt(&json!({"prompt":"é".repeat(1024)})).is_ok());
        assert!(answer(&json!({"prompt":"é".repeat(1024)})).ok);
        assert!(answer(&json!({"prompt":"é".repeat(900)})).ok);
        assert_eq!(
            answer(&json!({"prompt":" \nQuestion?\t "})).data["fallback_text"],
            fallback("Question?")
        );
    }
    #[test]
    fn encoded_outcomes_fit_the_pinned_dependency_field_limit() {
        for unit in ["a", "é", "\"", "\\", "a\n", "a\t"] {
            for count in [100, 900, 1000, 1024, 1500, 2048] {
                let output = answer(&json!({"prompt":unit.repeat(count)}));
                if output.ok {
                    assert!(output.data.to_string().len() <= 4096);
                }
            }
        }
        let args = json!({"prompt":"\"".repeat(2048)});
        assert!(prompt(&args).is_ok());
        assert!(!answer(&args).ok);
        let mut collector = Collector::default();
        for entry in entries("oversized", args) {
            collector.record(&entry);
        }
        assert!(collector.finish(&fallback(&"\"".repeat(2048))).is_none());
        // Trimming cannot hide an oversized argument observation.
        assert!(!answer(&json!({"prompt":format!("{}Question?", " ".repeat(4096))})).ok);
    }

    #[test]
    fn exact_normalization_and_presence() {
        assert_ne!(
            serde_json::to_value(Target::Absent).unwrap(),
            serde_json::to_value(Target::None).unwrap()
        );
        assert_ne!(
            serde_json::to_value(Target::Absent).unwrap(),
            serde_json::to_value(Target::Id("absent".into())).unwrap()
        );
        for s in [" YES ", "Yes!", "yes?", "yes.", "\u{2003}yes\u{2003}"] {
            assert_eq!(normalize(s), Some(Value::Yes));
        }
        for s in ["No", " NO. "] {
            assert_eq!(normalize(s), Some(Value::No));
        }
        for s in [
            "y",
            "sure",
            "yes please",
            "yes, but not yet",
            "`yes`",
            "\"yes\"",
            "yes!!",
            "yes !",
        ] {
            assert_eq!(normalize(s), None);
        }
        #[derive(Deserialize)]
        struct Body {
            #[serde(default)]
            confirmation_id: Target,
        }
        assert_eq!(
            serde_json::from_value::<Body>(json!({}))
                .unwrap()
                .confirmation_id,
            Target::Absent
        );
        assert_eq!(
            serde_json::from_value::<Body>(json!({"confirmation_id":null}))
                .unwrap()
                .confirmation_id,
            Target::None
        );
        assert_eq!(
            serde_json::from_value::<Body>(json!({"confirmation_id":"id"}))
                .unwrap()
                .confirmation_id,
            Target::Id("id".into())
        );
        assert!(serde_json::from_value::<Body>(json!({"confirmation_id":true})).is_err());
    }
    #[test]
    fn matched_complete_candidate_only() {
        let entries = entries("a", json!({"prompt":"Question?"}));
        let mut collector = Collector::default();
        for entry in &entries {
            collector.record(entry);
            collector.record(entry);
        }
        assert_eq!(
            collector.finish(&fallback("Question?")).unwrap().call_id,
            "a"
        );
        assert!(collector.finish("Changed question?").is_none());
        for entry in self::entries("b", json!({"prompt":"Question?"})) {
            collector.record(&entry);
        }
        assert!(collector.finish(&fallback("Question?")).is_none());
        for mutate in 0..5 {
            let mut entries = entries.clone();
            if let EntryContent::Tool { name, outcome, .. } = &mut entries[1] {
                match mutate {
                    0 => outcome.effect_unknown = true,
                    1 => outcome.truncated = true,
                    2 => outcome.data.omitted_bytes = 1,
                    3 => name.bytes = b"other".to_vec(),
                    _ => outcome.data.bytes = b"{}".to_vec(),
                }
            }
            let mut collector = Collector::default();
            for entry in entries {
                collector.record(&entry);
            }
            assert!(collector.finish(&fallback("Question?")).is_none());
        }
    }
    #[test]
    fn corrected_failure_can_succeed_but_unmatched_success_cannot() {
        let mut collector = Collector::default();
        for entry in entries("bad", json!({"prompt":""}))
            .into_iter()
            .chain(entries("good", json!({"prompt":"Question?"})))
        {
            collector.record(&entry);
        }
        assert!(collector.finish(&fallback("Question?")).is_some());
        let mut collector = Collector::default();
        collector.record(&entries("a", json!({"prompt":"Question?"}))[1]);
        assert!(collector.finish(&fallback("Question?")).is_none());
    }
}
