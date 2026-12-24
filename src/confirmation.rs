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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Yes,
    No,
    Fields(Json),
}
impl Value {
    /// Durable legacy strings or the complete canonical field object as JSON.
    pub fn as_str(&self) -> String {
        match self {
            Self::Yes => "yes".into(),
            Self::No => "no".into(),
            Self::Fields(fields) => fields.to_string(),
        }
    }
    pub fn text(&self) -> String {
        match self {
            Self::Yes => "Yes".into(),
            Self::No => "No".into(),
            Self::Fields(fields) => fields.to_string(),
        }
    }
}
impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Yes => s.serialize_str("yes"),
            Self::No => s.serialize_str("no"),
            Self::Fields(fields) if fields.is_object() => fields.serialize(s),
            Self::Fields(_) => Err(serde::ser::Error::custom("widget answers must be objects")),
        }
    }
}
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Json::deserialize(d)? {
            Json::String(value) if value == "yes" => Ok(Self::Yes),
            Json::String(value) if value == "no" => Ok(Self::No),
            value @ Json::Object(_) => Ok(Self::Fields(value)),
            _ => Err(serde::de::Error::custom(
                "expected yes, no, or a widget field object",
            )),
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<crate::widget::Spec>,
    pub state: String,
    pub response: Option<Response>,
    pub reason: Option<String>,
    #[serde(skip)]
    pub message_id: String,
    #[serde(skip)]
    pub source_call_id: String,
}
impl Widget {
    pub fn normalize(&self, text: &str) -> Option<Value> {
        match &self.spec {
            Some(spec) if self.kind == "widget" => {
                crate::widget::normalize(spec, text).map(Value::Fields)
            }
            None if self.kind == "confirmation" => normalize(text),
            _ => None,
        }
    }
    pub fn validate_value(&self, value: &Value) -> Result<Value, String> {
        match (&self.spec, value) {
            (Some(spec), Value::Fields(fields)) if self.kind == "widget" => {
                crate::widget::validate_values(spec, fields).map(Value::Fields)
            }
            (None, Value::Yes | Value::No) if self.kind == "confirmation" => Ok(value.clone()),
            _ => Err("answer does not match the question".into()),
        }
    }
    pub fn fallback(&self) -> String {
        match &self.spec {
            // Generic prompts already contain the validated full fallback. Preserve
            // the wording recorded with old receipts across voice-guidance changes.
            Some(_) => self.prompt.clone(),
            None => fallback(&self.prompt),
        }
    }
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
    pub spec: Option<crate::widget::Spec>,
}
impl Candidate {
    pub fn fallback(&self) -> String {
        self.spec
            .as_ref()
            .map(crate::widget::fallback)
            .unwrap_or_else(|| fallback(&self.prompt))
    }
    fn outcome(&self) -> HostToolOutcome {
        match &self.spec {
            Some(spec) => crate::widget::answer(
                &serde_json::to_value(spec).expect("serializable widget spec"),
            ),
            None => answer(&json!({"prompt": self.prompt})),
        }
    }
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

/// A question may retain the model's closing words before its canonical fallback.
pub fn has_fallback(text: &str, fallback: &str) -> bool {
    text == fallback
        || text.strip_suffix(fallback).is_some_and(|prefix| {
            prefix
                .strip_suffix("\n\n")
                .is_some_and(|words| !words.is_empty())
        })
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
    calls: BTreeMap<String, Candidate>,
    all_calls: BTreeMap<String, String>,
    last_call: Option<String>,
    seen_calls: BTreeMap<String, (String, Vec<u8>)>,
    statuses: BTreeMap<String, (String, bool)>,
    outcomes: BTreeMap<String, (String, Json)>,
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
                        // Provider-hosted searches are tools too: a later search
                        // means an earlier question was not the final action.
                        BlockView::WebSearch { .. } => self.last_call = None,
                        BlockView::ToolCall {
                            call_id,
                            name,
                            arguments,
                        } => {
                            let Some(name) = text(name) else {
                                self.invalid = true;
                                continue;
                            };
                            let Some(id) = text(call_id).filter(|id| !id.is_empty()) else {
                                self.invalid = true;
                                continue;
                            };
                            match self.all_calls.get(id) {
                                Some(old)
                                    if old != name || self.last_call.as_deref() != Some(id) =>
                                {
                                    // A reused ID after another invocation cannot be ordered safely.
                                    self.invalid = true;
                                }
                                Some(_) => {} // Duplicate observation, not a later call.
                                None => {
                                    self.all_calls.insert(id.into(), name.into());
                                    self.last_call = Some(id.into());
                                }
                            }
                            if !matches!(name, "show_confirmation" | "show_widget") {
                                continue;
                            }
                            if !complete(arguments) || arguments.bytes.len() > 4096 {
                                self.invalid = true;
                                continue;
                            }
                            let identity = (name.to_owned(), arguments.bytes.clone());
                            if self.seen_calls.get(id).is_some_and(|old| old != &identity) {
                                self.invalid = true;
                            }
                            self.seen_calls.insert(id.into(), identity);
                            let Ok(args) = serde_json::from_slice::<Json>(&arguments.bytes) else {
                                continue;
                            };
                            let candidate = if name == "show_widget" {
                                let Ok(spec) = crate::widget::validate(&args) else {
                                    continue;
                                };
                                Candidate {
                                    call_id: id.into(),
                                    prompt: crate::widget::fallback(&spec),
                                    spec: Some(spec),
                                }
                            } else {
                                let Ok(prompt) = prompt(&args) else {
                                    continue;
                                };
                                Candidate {
                                    call_id: id.into(),
                                    prompt,
                                    spec: None,
                                }
                            };
                            if self.calls.get(id).is_some_and(|old| old != &candidate) {
                                self.invalid = true;
                            }
                            self.calls.insert(id.into(), candidate);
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
                if !matches!(name, "show_confirmation" | "show_widget") {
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
                let status = (name.to_owned(), outcome.ok);
                if self.statuses.get(id).is_some_and(|old| old != &status) {
                    self.invalid = true;
                }
                self.statuses.insert(id.into(), status);
                if !outcome.ok {
                    return;
                }
                if !outcome.message.bytes.is_empty() || outcome.data.bytes.len() > 4096 {
                    self.invalid = true;
                    return;
                }
                let Ok(data) = serde_json::from_slice::<Json>(&outcome.data.bytes) else {
                    self.invalid = true;
                    return;
                };
                let observed = (name.to_owned(), data);
                if self.outcomes.get(id).is_some_and(|old| old != &observed) {
                    self.invalid = true;
                }
                self.outcomes.insert(id.into(), observed);
            }
            EntryContent::Omitted { .. } => self.invalid = true,
            _ => {}
        }
    }
    pub fn finish(&self, _final_text: &str) -> Option<Candidate> {
        if self.invalid
            || self
                .seen_calls
                .keys()
                .any(|id| !self.statuses.contains_key(id))
            || self
                .statuses
                .keys()
                .any(|id| !self.seen_calls.contains_key(id))
        {
            return None;
        }
        for (id, (name, data)) in &self.outcomes {
            let candidate = self.calls.get(id)?;
            let output = candidate.outcome();
            let expected_name = if candidate.spec.is_some() {
                "show_widget"
            } else {
                "show_confirmation"
            };
            if name != expected_name || !output.ok || *data != output.data {
                return None;
            }
        }
        // Only the last tool invocation can remain the current question. A later
        // failed question or unrelated action makes an earlier one ineligible.
        let id = self.last_call.as_ref()?;
        self.outcomes.get(id)?;
        self.calls.get(id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(text: &str) -> Json {
        json!({"bytes":text.as_bytes(), "original_bytes":text.len(), "omitted_bytes":0})
    }
    fn entries(id: &str, args: Json) -> [EntryContent; 2] {
        named_entries("show_confirmation", id, args)
    }
    fn named_entries(name: &str, id: &str, args: Json) -> [EntryContent; 2] {
        let outcome = if name == "show_widget" {
            crate::widget::answer(&args)
        } else {
            answer(&args)
        };
        [serde_json::from_value(json!({"kind":"assistant", "omitted_blocks":0, "native_bytes_omitted":0,
            "blocks":[{"kind":"tool_call", "call_id":bytes(id), "name":bytes(name), "arguments":bytes(&args.to_string())}]})).unwrap(),
         serde_json::from_value(json!({"kind":"tool", "call_id":bytes(id), "name":bytes(name),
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
    fn answer_wire_preserves_legacy_strings_and_rejects_nonobject_fields() {
        for (value, json) in [
            (Value::Yes, json!("yes")),
            (Value::No, json!("no")),
            (
                Value::Fields(json!({"choice":"one"})),
                json!({"choice":"one"}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&value).unwrap(), json);
            assert_eq!(serde_json::from_value::<Value>(json).unwrap(), value);
        }
        for json in [
            Json::Null,
            json!(true),
            json!(3),
            json!([]),
            json!("unknown"),
            json!("{\"choice\":\"one\"}"),
        ] {
            assert!(serde_json::from_value::<Value>(json).is_err());
        }
        assert!(serde_json::to_value(Value::Fields(Json::Null)).is_err());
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
    fn generic_collector_requires_complete_match_and_uses_last_question() {
        let args = json!({"spoken":"Choose a format.","components":[{
            "type":"single_choice","id":"length","label":"Length",
            "options":[{"value":"short","label":"Short"},{"value":"long","label":"Long"}]
        }]});
        let spec = crate::widget::validate(&args).unwrap();
        let fallback = crate::widget::fallback(&spec);
        let entries = named_entries("show_widget", "generic", args);
        let mut collector = Collector::default();
        for entry in &entries {
            collector.record(entry);
            collector.record(entry);
        }
        let candidate = collector.finish(&fallback).unwrap();
        assert_eq!(candidate.spec, Some(spec));
        assert_eq!(candidate.prompt, fallback);
        assert_eq!(
            collector.finish("Choose a format.").unwrap().call_id,
            "generic"
        );
        for entry in self::entries("legacy", json!({"prompt":"Question?"})) {
            collector.record(&entry);
        }
        assert_eq!(collector.finish(&fallback).unwrap().call_id, "legacy");
        for mutate in 0..3 {
            let mut entries = entries.clone();
            if let EntryContent::Tool { outcome, .. } = &mut entries[1] {
                match mutate {
                    0 => outcome.truncated = true,
                    1 => outcome.data.omitted_bytes = 1,
                    _ => outcome.data.bytes = b"{}".to_vec(),
                }
            }
            let mut collector = Collector::default();
            for entry in entries {
                collector.record(&entry);
            }
            assert!(collector.finish(&fallback).is_none());
        }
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
        assert_eq!(collector.finish("Changed question?").unwrap().call_id, "a");
        for entry in self::entries("b", json!({"prompt":"Question?"})) {
            collector.record(&entry);
        }
        assert_eq!(
            collector.finish(&fallback("Question?")).unwrap().call_id,
            "b"
        );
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
