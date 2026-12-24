//! Strict, declarative conversation questions. These are never tool or workspace approvals.
use reagent::session_api::HostToolOutcome;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value as Json};
use std::collections::BTreeSet;

pub const PROMPT: &str =
    "\n\nWhen an ordinary conversation question benefits from choices or a small form, use \
    show_widget once, after gathering information. Supply spoken text describing the question \
    and options, plus only the supported declarative components. Include all context needed \
    to answer. For text_input, use optional default_value for a sensible initial answer \
    supported by the conversation; omit it when unknown, and never use placeholder text. \
    Defaults remain editable and never submit or fill missing answers automatically. \
    Every input field is required. After success finish with exactly the returned \
    fallback_text and wait for the next user message. Requested follow-ups on an existing, \
    already-approved coding session do not need show_widget or a new read-back; execute \
    session_send, session_ask, session_status or session_read directly. New session starts \
    and user-requested stops still need confirmation. This is not a tool approval: never use \
    it for workspace, trust, or permission requests, and never execute a proposed action \
    before the user's answer.";

const MAX_BYTES: usize = 4096;
const MAX_ANSWER_BYTES: usize = 16384;
const MAX_TEXT_ANSWER_BYTES: usize = 2048;
const MAX_COMPONENTS: usize = 32;
const MAX_FIELDS: usize = 12;
const MAX_GROUP_DEPTH: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub spoken: String,
    pub components: Vec<Component>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Component {
    Text {
        text: String,
    },
    Buttons {
        id: String,
        label: String,
        options: Vec<ChoiceOption>,
    },
    SingleChoice {
        id: String,
        label: String,
        options: Vec<ChoiceOption>,
    },
    MultiChoice {
        id: String,
        label: String,
        options: Vec<ChoiceOption>,
    },
    TextInput {
        id: String,
        label: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "optional_string"
        )]
        default_value: Option<String>,
    },
    Group {
        label: String,
        components: Vec<Component>,
    },
}

// Missing defaults are allowed, but an explicitly supplied value must be a string,
// not null. Keep serde and the advertised optional-string schema in agreement.
fn optional_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceOption {
    pub value: String,
    pub label: String,
}

/// JSON Schema describes only the DSL, not presentation, actions, or arbitrary HTML.
/// Nesting is expanded finitely so no provider needs recursive-reference support.
pub fn schema() -> Json {
    fn string(limit: usize) -> Json {
        json!({"type":"string", "minLength":1, "maxLength":limit,
            "allOf":[{"pattern":r"\S"},
                {"pattern":r"^[^\u0000-\u0008\u000B-\u001F\u007F-\u009F]*$"}]})
    }
    fn id() -> Json {
        json!({"type":"string", "minLength":1, "maxLength":32,
            "pattern":"^[a-z][a-z0-9_-]{0,31}$"})
    }
    fn object(properties: Json, required: &[&str]) -> Json {
        json!({"type":"object", "properties":properties, "required":required,
            "additionalProperties":false})
    }
    fn component(depth: usize) -> Json {
        let option = object(
            json!({"value":id(), "label":string(256)}),
            &["value", "label"],
        );
        let mut variants = vec![object(
            json!({"type":{"const":"text"}, "text":string(1024)}),
            &["type", "text"],
        )];
        for kind in ["buttons", "single_choice", "multi_choice"] {
            variants.push(object(
                json!({"type":{"const":kind}, "id":id(), "label":string(256),
                "options":{"type":"array", "minItems":2, "maxItems":8, "items":option}}),
                &["type", "id", "label", "options"],
            ));
        }
        variants.push(object(
            json!({"type":{"const":"text_input"}, "id":id(), "label":string(256),
                "default_value":string(MAX_TEXT_ANSWER_BYTES)}),
            &["type", "id", "label"],
        ));
        if depth > 0 {
            variants.push(object(json!({"type":{"const":"group"}, "label":string(256),
                "components":{"type":"array", "minItems":1, "maxItems":32, "items":component(depth - 1)}}),
                &["type", "label", "components"]));
        }
        // The pinned re:agent decoder walks `properties` and `items`, not oneOf.
        // Give it a typed superset; oneOf and our validator still reject fields
        // that do not belong to the selected component. Keep nested schemas once.
        let mut properties = Map::new();
        for variant in &variants {
            properties.extend(variant["properties"].as_object().unwrap().clone());
        }
        properties.insert("type".into(), json!({"type":"string"}));
        for variant in &mut variants {
            if variant["properties"].get("components").is_some() {
                variant["properties"]["components"] = json!({});
            }
        }
        json!({"type":"object", "properties":properties, "required":["type"],
            "additionalProperties":false, "oneOf":variants})
    }
    object(
        json!({"spoken":string(2048),
        "components":{"type":"array", "minItems":1, "maxItems":32, "items":component(MAX_GROUP_DEPTH)}}),
        &["spoken", "components"],
    )
}

fn valid_string(value: &str, max: usize, name: &str) -> Result<(), String> {
    if value.trim().is_empty()
        || value.len() > max
        || value
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(format!("{name} must be nonblank, at most {max} UTF-8 bytes, with no controls except newline/tab"));
    }
    Ok(())
}
fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
fn folded(text: &str) -> String {
    text.trim().to_lowercase()
}
fn spoken_none(text: &str) -> bool {
    let text = text.trim();
    text.eq_ignore_ascii_case("none")
        || text
            .strip_suffix(['.', '!', '?'])
            .is_some_and(|text| text.eq_ignore_ascii_case("none"))
}

/// Enforce semantic and serialized-byte limits in addition to the strict serde shape.
pub fn validate(arguments: &Json) -> Result<Spec, String> {
    validate_impl(arguments, false)
}

/// Reopen an existing version-1 receipt without requiring its fallback to use the
/// current wording. New show_widget calls must still use `validate` so their
/// newly generated tool result always fits the current 4096-byte limit.
pub fn validate_stored(arguments: &Json) -> Result<Spec, String> {
    validate_impl(arguments, true)
}

fn validate_impl(arguments: &Json, allow_legacy: bool) -> Result<Spec, String> {
    if arguments.to_string().len() > MAX_BYTES {
        return Err("show_widget arguments exceed the 4096-byte complete observation limit; shorten the question".into());
    }
    let spec: Spec = serde_json::from_value(arguments.clone()).map_err(|e| {
        format!("invalid show_widget DSL (only spoken and supported components are allowed): {e}")
    })?;
    valid_string(&spec.spoken, 2048, "spoken")?;
    let mut count = 0;
    let mut ids = BTreeSet::new();
    fn walk(
        components: &[Component],
        depth: usize,
        count: &mut usize,
        ids: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if components.is_empty() {
            return Err("components must not be empty".into());
        }
        for component in components {
            *count += 1;
            if *count > MAX_COMPONENTS {
                return Err("a widget may contain at most 32 components in total".into());
            }
            match component {
                Component::Text { text } => valid_string(text, 1024, "text")?,
                Component::Group { label, components } => {
                    valid_string(label, 256, "group label")?;
                    if depth >= MAX_GROUP_DEPTH {
                        return Err("groups may be nested at most 3 levels deep".into());
                    }
                    walk(components, depth + 1, count, ids)?;
                }
                _ => {
                    let field = field(component).expect("input component");
                    if !valid_id(field.id) {
                        return Err("field ids must start with a lowercase ASCII letter and contain only lowercase letters, digits, underscore or hyphen (at most 32 bytes)".into());
                    }
                    if !ids.insert(field.id.to_owned()) {
                        return Err(format!("duplicate field id: {}", field.id));
                    }
                    if ids.len() > MAX_FIELDS {
                        return Err("a widget may contain at most 12 input fields".into());
                    }
                    valid_string(field.label, 256, "field label")?;
                    if let Component::TextInput {
                        default_value: Some(value),
                        ..
                    } = component
                    {
                        valid_string(value, MAX_TEXT_ANSWER_BYTES, "text input default_value")?;
                    }
                    if let Some(options) = field.options {
                        if !(2..=8).contains(&options.len()) {
                            return Err(format!("field {} must have 2 to 8 options", field.id));
                        }
                        let mut values = BTreeSet::new();
                        let mut labels = BTreeSet::new();
                        for option in options {
                            if !valid_id(&option.value) {
                                return Err(format!("option values for {} must be lowercase ASCII identifiers of at most 32 bytes", field.id));
                            }
                            valid_string(&option.label, 256, "option label")?;
                            if field.multi && (option.value == "none" || spoken_none(&option.label))
                            {
                                return Err(format!("multi-choice field {} reserves option value 'none' and labels 'none' with optional terminal punctuation (.!?) for an empty selection", field.id));
                            }
                            if !values.insert(&option.value) {
                                return Err(format!("duplicate option value in {}", field.id));
                            }
                            if !labels.insert(folded(&option.label)) {
                                return Err(format!(
                                    "ambiguous duplicate option label in {}",
                                    field.id
                                ));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    walk(&spec.components, 0, &mut count, &mut ids)?;
    if ids.is_empty() {
        return Err("a widget must contain at least one input field".into());
    }
    if outcome_data(&spec).to_string().len() > MAX_BYTES
        && !(allow_legacy
            && json!({"type":"widget", "version":1, "fallback_text":legacy_fallback(&spec)})
                .to_string()
                .len()
                <= MAX_BYTES)
    {
        return Err("widget fallback exceeds the 4096-byte complete tool-result limit; shorten spoken text, labels, or options".into());
    }
    Ok(spec)
}

#[derive(Clone, Copy)]
struct Field<'a> {
    id: &'a str,
    label: &'a str,
    options: Option<&'a [ChoiceOption]>,
    multi: bool,
}
fn field(component: &Component) -> Option<Field<'_>> {
    match component {
        Component::Buttons { id, label, options }
        | Component::SingleChoice { id, label, options } => Some(Field {
            id,
            label,
            options: Some(options),
            multi: false,
        }),
        Component::MultiChoice { id, label, options } => Some(Field {
            id,
            label,
            options: Some(options),
            multi: true,
        }),
        Component::TextInput { id, label, .. } => Some(Field {
            id,
            label,
            options: None,
            multi: false,
        }),
        _ => None,
    }
}
fn fields(spec: &Spec) -> Vec<Field<'_>> {
    fn collect<'a>(components: &'a [Component], result: &mut Vec<Field<'a>>) {
        for component in components {
            if let Component::Group { components, .. } = component {
                collect(components, result);
            } else if let Some(field) = field(component) {
                result.push(field);
            }
        }
    }
    let mut result = Vec::new();
    collect(&spec.components, &mut result);
    result
}

/// Always append the canonical question content; never trust spoken to name the options.
pub fn fallback(spec: &Spec) -> String {
    fn append(components: &[Component], output: &mut String, position: &mut usize) {
        for component in components {
            match component {
                Component::Text { text } => {
                    output.push_str(text);
                    output.push('\n');
                }
                Component::Group { label, components } => {
                    output.push_str(label);
                    output.push_str(":\n");
                    append(components, output, position);
                }
                _ => {
                    let field = field(component).expect("input component");
                    const ORDINALS: [&str; MAX_FIELDS] = [
                        "First", "Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh",
                        "Eighth", "Ninth", "Tenth", "Eleventh", "Twelfth",
                    ];
                    output.push_str(ORDINALS.get(*position).copied().unwrap_or("Next"));
                    *position += 1;
                    output.push_str(", ");
                    output.push_str(field.label);
                    output.push_str(": ");
                    if let Some(options) = field.options {
                        for (index, option) in options.iter().enumerate() {
                            if index > 0 {
                                output.push_str("; ");
                            }
                            output.push_str(&format!("{}. ", index + 1));
                            output.push_str(&option.label);
                            output.push_str(" (");
                            output.push_str(&option.value);
                            output.push(')');
                        }
                        output.push_str(if field.multi {
                            ". Select any; separate spoken choices with commas, or say none."
                        } else {
                            ". Choose one label, value, or position."
                        });
                    } else {
                        output.push_str("Enter or say your answer.");
                    }
                    output.push('\n');
                }
            }
        }
    }
    let mut output = format!("{}\n\n", spec.spoken);
    let mut position = 0;
    append(&spec.components, &mut output, &mut position);
    output.push_str("You can answer naturally, or give answers in this field order: ");
    output.push_str(
        &fields(spec)
            .iter()
            .map(|field| field.label)
            .collect::<Vec<_>>()
            .join(", "),
    );
    output.push_str(". All fields are required.");
    output
}
/// The original version-1 fallback is part of persisted receipts. Preserve its
/// exact bytes, including field IDs and the original single/multiple-field tail.
pub fn legacy_fallback(spec: &Spec) -> String {
    fn append(components: &[Component], output: &mut String) {
        for component in components {
            match component {
                Component::Text { text } => {
                    output.push_str(text);
                    output.push('\n');
                }
                Component::Group { label, components } => {
                    output.push_str(label);
                    output.push_str(":\n");
                    append(components, output);
                }
                _ => {
                    let field = field(component).expect("input component");
                    output.push_str(field.label);
                    output.push_str(" (");
                    output.push_str(field.id);
                    output.push_str("): ");
                    if let Some(options) = field.options {
                        for (index, option) in options.iter().enumerate() {
                            if index > 0 {
                                output.push_str("; ");
                            }
                            output.push_str(&option.label);
                            output.push_str(" (");
                            output.push_str(&option.value);
                            output.push(')');
                        }
                        output.push_str(if field.multi {
                            ". Select any; separate spoken choices with commas, or say none."
                        } else {
                            ". Choose one label or value."
                        });
                    } else {
                        output.push_str("Enter or say your answer.");
                    }
                    output.push('\n');
                }
            }
        }
    }
    let mut output = format!("{}\n\n", spec.spoken);
    append(&spec.components, &mut output);
    if fields(spec).len() == 1 {
        output.push_str("Reply with your answer. All fields are required.");
    } else {
        output.push_str("Answer every field as field_id: answer; field_id: answer. Use the field IDs shown in parentheses. All fields are required.");
    }
    output
}

/// Exact version-1 receipt recognition, not fuzzy matching or whitespace cleanup.
pub fn matches_fallback(spec: &Spec, text: &str) -> bool {
    text == fallback(spec) || text == legacy_fallback(spec)
}

fn outcome_data(spec: &Spec) -> Json {
    json!({"type":"widget", "version":1, "fallback_text":fallback(spec)})
}
pub fn answer(arguments: &Json) -> HostToolOutcome {
    match validate(arguments) {
        Ok(spec) => HostToolOutcome {
            ok: true,
            message: String::new(),
            data: outcome_data(&spec),
        },
        Err(message) => HostToolOutcome {
            ok: false,
            message,
            data: Json::Null,
        },
    }
}

/// Accept only a complete, exact object keyed by declared field IDs. Canonicalize
/// multi-choice arrays to option order so retries have a stable fingerprint.
pub fn validate_values(spec: &Spec, values: &Json) -> Result<Json, String> {
    if values.to_string().len() > MAX_ANSWER_BYTES {
        return Err("widget values exceed the 16384-byte complete answer limit".into());
    }
    let values = values
        .as_object()
        .ok_or("widget values must be an object")?;
    let fields = fields(spec);
    if values.len() != fields.len() || values.keys().any(|id| !fields.iter().any(|f| f.id == id)) {
        return Err(
            "widget values must contain every field exactly once and no unknown fields".into(),
        );
    }
    let mut canonical = Map::new();
    for field in fields {
        let value = values
            .get(field.id)
            .ok_or_else(|| format!("missing required field: {}", field.id))?;
        let value = if let Some(options) = field.options {
            if field.multi {
                let selected = value
                    .as_array()
                    .ok_or_else(|| format!("{} must be an array of option values", field.id))?;
                if selected.len() > options.len() {
                    return Err(format!("too many selected options for {}", field.id));
                }
                let mut seen = BTreeSet::new();
                for item in selected {
                    let item = item.as_str().ok_or_else(|| {
                        format!("{} must contain only option value strings", field.id)
                    })?;
                    if !options.iter().any(|option| option.value == item) || !seen.insert(item) {
                        return Err(format!(
                            "unknown or duplicate option value for {}",
                            field.id
                        ));
                    }
                }
                Json::Array(
                    options
                        .iter()
                        .filter(|o| seen.contains(o.value.as_str()))
                        .map(|o| Json::String(o.value.clone()))
                        .collect(),
                )
            } else {
                let selected = value
                    .as_str()
                    .ok_or_else(|| format!("{} must be an option value string", field.id))?;
                if !options.iter().any(|option| option.value == selected) {
                    return Err(format!("unknown option value for {}", field.id));
                }
                Json::String(selected.to_owned())
            }
        } else {
            let text = value
                .as_str()
                .ok_or_else(|| format!("{} must be a string", field.id))?;
            valid_string(text, MAX_TEXT_ANSWER_BYTES, "text answer")?;
            Json::String(text.trim().to_owned())
        };
        canonical.insert(field.id.to_owned(), value);
    }
    Ok(Json::Object(canonical))
}

fn choice_value<'a>(
    options: &'a [ChoiceOption],
    text: &str,
    terminal: bool,
    reject_ambiguous: bool,
) -> Option<&'a str> {
    fn exact<'a>(
        options: &'a [ChoiceOption],
        text: &str,
        reject_ambiguous: bool,
    ) -> Result<Option<&'a str>, ()> {
        // Old receipts used value priority. New answers cannot guess when a
        // visible label denotes a different choice from the matching value.
        if let Some(option) = options
            .iter()
            .find(|option| option.value.eq_ignore_ascii_case(text))
        {
            if reject_ambiguous
                && options.iter().any(|other| {
                    other.value != option.value && folded(&other.label) == text.to_lowercase()
                })
            {
                return Err(());
            }
            return Ok(Some(&option.value));
        }
        let mut matches = options
            .iter()
            .filter(|option| folded(&option.label) == text.to_lowercase());
        let value = matches.next();
        if matches.next().is_some() {
            return Err(());
        }
        Ok(value.map(|option| option.value.as_str()))
    }
    let text = text.trim();
    let bare = terminal
        .then(|| text.strip_suffix(['.', '!', '?']))
        .flatten();
    let unambiguous = |value: &'a str| {
        let ordinal = position(text, options.len())
            .or_else(|| bare.and_then(|bare| position(bare, options.len())))
            .and_then(|index| options.get(index));
        let visible_label = options.iter().any(|option| {
            option.value == value
                && (folded(&option.label) == folded(text)
                    || bare.is_some_and(|bare| folded(&option.label) == folded(bare)))
        });
        let competing_value = visible_label
            && bare.is_some_and(|bare| {
                options
                    .iter()
                    .any(|option| option.value != value && option.value.eq_ignore_ascii_case(bare))
            });
        if reject_ambiguous
            && (competing_value
                || (!visible_label && ordinal.is_some_and(|option| option.value != value)))
        {
            None
        } else {
            Some(value)
        }
    };
    match exact(options, text, reject_ambiguous) {
        Ok(Some(value)) => return unambiguous(value),
        Err(()) => return None,
        Ok(None) => {}
    }
    if let Some(bare) = bare {
        match exact(options, bare, reject_ambiguous) {
            Ok(Some(value)) => return unambiguous(value),
            Err(()) => return None,
            Ok(None) => {}
        }
    }
    fn position(text: &str, count: usize) -> Option<usize> {
        let text = text.to_ascii_lowercase();
        let text = text.strip_prefix("the ").unwrap_or(&text);
        let text = text
            .strip_suffix(" one")
            .or_else(|| text.strip_suffix(" option"))
            .or_else(|| text.strip_suffix(" choice"))
            .unwrap_or(text);
        match text {
            "first" | "1" | "1st" => Some(0),
            "second" | "2" | "2nd" => Some(1),
            "third" | "3" | "3rd" => Some(2),
            "fourth" | "4" | "4th" => Some(3),
            "fifth" | "5" | "5th" => Some(4),
            "sixth" | "6" | "6th" => Some(5),
            "seventh" | "7" | "7th" => Some(6),
            "eighth" | "8" | "8th" => Some(7),
            "last" => count.checked_sub(1),
            _ => None,
        }
    }
    let index = position(text, options.len())
        .or_else(|| bare.and_then(|bare| position(bare, options.len())))?;
    options.get(index).map(|option| option.value.as_str())
}
fn normalize_field(field: Field<'_>, text: &str, reject_ambiguous: bool) -> Option<Json> {
    if field.options.is_none() {
        valid_string(text, 2048, "text answer").ok()?;
    }
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(options) = field.options {
        if field.multi {
            if reject_ambiguous
                && text.contains(',')
                && options.iter().any(|option| {
                    folded(&option.label) == folded(text)
                        || text
                            .strip_suffix(['.', '!', '?'])
                            .is_some_and(|bare| folded(&option.label) == folded(bare))
                })
            {
                return None;
            }
            if spoken_none(text) {
                return Some(Json::Array(Vec::new()));
            }
            // Preserve the historical comma-list meaning, even if a different
            // option's full label happens to contain the same comma-separated text.
            // Otherwise previously persisted answer receipts would change meaning.
            // Strip terminal punctuation only from the final item, not each list item.
            let pieces: Vec<_> = text.split(',').collect();
            let last = pieces.len() - 1;
            let mut values = Vec::new();
            for (index, piece) in pieces.into_iter().enumerate() {
                values.push(Json::String(
                    choice_value(options, piece, index == last, reject_ambiguous)?.to_owned(),
                ));
            }
            Some(Json::Array(values))
        } else {
            Some(Json::String(
                choice_value(options, text, true, reject_ambiguous)?.to_owned(),
            ))
        }
    } else {
        Some(Json::String(text.to_owned()))
    }
}

/// Speech/text is data, not an instruction language. Reject partial, ambiguous,
/// or conversational answers rather than guessing a user's selections.
pub fn normalize(spec: &Spec, text: &str) -> Option<Json> {
    normalize_impl(spec, text, false)
}

/// Reject ambiguous new answers while preserving historical receipt validation.
pub fn normalize_unambiguous(spec: &Spec, text: &str) -> Option<Json> {
    normalize_impl(spec, text, true)
}

/// Free text can also be a request for help. Preserve explicit field answers
/// and short, name-like values as the offline fast path for voice.
pub fn voice_direct(spec: &Spec, text: &str) -> bool {
    fn short_value(text: &str, max_words: usize) -> bool {
        let text = text.trim().trim_end_matches('.');
        let words: Vec<_> = text.split_whitespace().collect();
        !words.is_empty()
            && words.len() <= max_words
            && text.len() <= 64
            && text.chars().any(char::is_alphanumeric)
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '\'' | '-' | '&'))
            && words.iter().all(|word| {
                !matches!(
                    word.to_lowercase().as_str(),
                    "yes"
                        | "no"
                        | "what"
                        | "why"
                        | "how"
                        | "who"
                        | "when"
                        | "where"
                        | "which"
                        | "huh"
                        | "help"
                        | "explain"
                        | "clarify"
                        | "please"
                        | "repeat"
                        | "again"
                        | "skip"
                        | "pass"
                        | "pardon"
                        | "unknown"
                        | "unsure"
                        | "none"
                        | "cancel"
                        | "stop"
                        | "idk"
                        | "dunno"
                        | "maybe"
                        | "perhaps"
                        | "wait"
                        | "sorry"
                        | "say"
                        | "mean"
                        | "know"
                        | "don't"
                        | "dont"
                )
            })
    }
    let fields = fields(spec);
    if fields.iter().all(|field| field.options.is_some()) {
        return true;
    }
    if fields.len() > 1 {
        if normalize_unambiguous(spec, text).is_none() {
            return false;
        }
        if text.contains(':') {
            return true;
        }
        // The established ordered grammar uses semicolons, so each segment is
        // intentionally a field. Do not accept a conversational free-text segment.
        let segments: Vec<_> = text.split(';').collect();
        return segments.len() == fields.len()
            && fields
                .iter()
                .zip(segments)
                .all(|(field, segment)| field.options.is_some() || short_value(segment, 3));
    }
    short_value(text, 1)
}

fn normalize_impl(spec: &Spec, text: &str, reject_ambiguous: bool) -> Option<Json> {
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return None;
    }
    let fields = fields(spec);
    let mut values = Map::new();
    if fields.len() == 1 {
        values.insert(
            fields[0].id.to_owned(),
            normalize_field(fields[0], text, reject_ambiguous)?,
        );
    } else if text.contains(':') {
        // Explicit IDs/labels are an optional escape hatch, not a requirement.
        // Never reinterpret a malformed explicit answer as positional free text.
        for segment in text.split(';') {
            let (label, answer) = segment.split_once(':')?;
            let name = folded(label);
            let field = if let Some(field) = fields.iter().find(|field| field.id == name) {
                if reject_ambiguous
                    && fields
                        .iter()
                        .any(|other| other.id != field.id && folded(other.label) == name)
                {
                    return None;
                }
                *field
            } else {
                let mut matches = fields.iter().filter(|field| folded(field.label) == name);
                let field = *matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                field
            };
            if values.contains_key(field.id) {
                return None;
            }
            values.insert(
                field.id.to_owned(),
                normalize_field(field, answer, reject_ambiguous)?,
            );
        }
    } else {
        // This is the same depth-first traversal used by the spoken fallback.
        // Commas separate only single-choice fields: otherwise a hedge such as
        // "staging, I guess" could silently become an invented free-text answer.
        let segments: Vec<_> = if text.contains(';') {
            text.split(';').collect()
        } else if fields
            .iter()
            .all(|field| field.options.is_some() && !field.multi)
        {
            text.split(',').collect()
        } else {
            return None;
        };
        if segments.len() != fields.len() {
            return None;
        }
        for (field, answer) in fields.iter().zip(segments) {
            values.insert(
                field.id.to_owned(),
                normalize_field(*field, answer, reject_ambiguous)?,
            );
        }
    }
    validate_values(spec, &Json::Object(values)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirmation::{Candidate, Collector};
    use reagent::session_api::{BlockView, EntryContent};

    fn choice(kind: &str) -> Json {
        json!({"type":kind, "id":"color", "label":"Color", "options":[
            {"value":"red", "label":"Red"}, {"value":"blue", "label":"Blue"}]})
    }
    fn arguments(components: Vec<Json>) -> Json {
        json!({"spoken":"Please answer the question.", "components":components})
    }
    fn spec(components: Vec<Json>) -> Spec {
        validate(&arguments(components)).unwrap()
    }
    fn input(id: &str, label: &str) -> Json {
        json!({"type":"text_input", "id":id, "label":label})
    }
    fn bytes(text: &str) -> Json {
        json!({"bytes":text.as_bytes(), "original_bytes":text.len(), "omitted_bytes":0})
    }
    fn entries(id: &str, args: Json) -> [EntryContent; 2] {
        let outcome = answer(&args);
        [serde_json::from_value(json!({"kind":"assistant", "omitted_blocks":0, "native_bytes_omitted":0,
            "blocks":[{"kind":"tool_call", "call_id":bytes(id), "name":bytes("show_widget"), "arguments":bytes(&args.to_string())}]})).unwrap(),
         serde_json::from_value(json!({"kind":"tool", "call_id":bytes(id), "name":bytes("show_widget"),
            "outcome":{"ok":outcome.ok, "code":bytes("ok"), "message":bytes(&outcome.message), "data":bytes(&outcome.data.to_string()),
            "workspace":bytes(""), "truncated":false, "effect":bytes("none"), "effect_unknown":false}})).unwrap()]
    }
    fn collected(entries: &[EntryContent], fallback: &str) -> Option<Candidate> {
        let mut collector = Collector::default();
        for entry in entries {
            collector.record(entry);
        }
        collector.finish(fallback)
    }

    #[test]
    fn all_component_shapes_round_trip_without_presentation_or_actions() {
        let args = arguments(vec![
            json!({"type":"text", "text":"Context"}),
            json!({"type":"group", "label":"Questions", "components":[choice("buttons")]}),
            {
                let mut v = choice("single_choice");
                v["id"] = json!("second");
                v
            },
            {
                let mut v = choice("multi_choice");
                v["id"] = json!("third");
                v
            },
            input("notes", "Notes"),
        ]);
        let spec = validate(&args).unwrap();
        assert_eq!(serde_json::to_value(&spec).unwrap(), args);
        assert!(answer(&args).ok);
        assert_eq!(answer(&args).data["type"], "widget");
        assert_eq!(answer(&args).data["version"], 1);
        for key in [
            "html", "css", "style", "layout", "url", "on_click", "action", "script", "required",
        ] {
            let mut hostile = args.clone();
            hostile[key] = json!("attack");
            assert!(validate(&hostile).is_err(), "top level {key}");
            let mut hostile = args.clone();
            hostile["components"][1][key] = json!("attack");
            assert!(validate(&hostile).is_err(), "group {key}");
            let mut hostile = args.clone();
            hostile["components"][2][key] = json!("attack");
            assert!(validate(&hostile).is_err(), "field {key}");
            let mut hostile = args.clone();
            hostile["components"][2]["options"][0][key] = json!("attack");
            assert!(validate(&hostile).is_err(), "option {key}");
        }
    }

    #[test]
    fn missing_wrong_unknown_and_empty_shapes_are_errors() {
        for args in [
            Json::Null,
            json!({}),
            json!({"spoken":"?"}),
            json!({"spoken":"?", "components":null}),
            json!({"spoken":true, "components":[]}),
            arguments(vec![]),
            arguments(vec![json!({"type":"text", "text":"No field"})]),
            arguments(vec![json!({"type":"slider", "id":"x", "label":"X"})]),
            arguments(vec![json!({"type":"text_input", "id":"x"})]),
            arguments(vec![json!({"type":"buttons", "id":"x", "label":"X"})]),
            arguments(vec![
                json!({"type":"group", "label":"Empty", "components":[]}),
            ]),
        ] {
            assert!(validate(&args).is_err(), "{args}");
            let outcome = answer(&args);
            assert!(!outcome.ok);
            assert!(outcome.data.is_null());
            assert!(!outcome.message.is_empty());
        }
    }

    #[test]
    fn string_limits_count_utf8_and_reject_controls() {
        for bad in ["", " \n\t", "x\0", "x\r", "x\u{7f}", "x\u{85}"] {
            let mut args = arguments(vec![input("x", "X")]);
            args["spoken"] = json!(bad);
            assert!(validate(&args).is_err(), "spoken {bad:?}");
            let mut args = arguments(vec![input("x", bad)]);
            assert!(validate(&args).is_err(), "label {bad:?}");
            args = arguments(vec![json!({"type":"text", "text":bad}), input("x", "X")]);
            assert!(validate(&args).is_err(), "text {bad:?}");
            let mut c = choice("buttons");
            c["options"][0]["label"] = json!(bad);
            assert!(validate(&arguments(vec![c])).is_err(), "option {bad:?}");
        }
        assert!(validate(&arguments(vec![input("x", &"é".repeat(128))])).is_ok());
        assert!(validate(&arguments(vec![input("x", &"é".repeat(129))])).is_err());
        assert!(validate(&arguments(vec![
            json!({"type":"text", "text":"é".repeat(512)}),
            input("x", "X")
        ]))
        .is_ok());
        assert!(validate(&arguments(vec![
            json!({"type":"text", "text":"é".repeat(513)}),
            input("x", "X")
        ]))
        .is_err());
        let mut args = arguments(vec![input("x", "X")]);
        args["spoken"] = json!("é".repeat(1024));
        assert!(validate(&args).is_ok());
        args["spoken"] = json!("é".repeat(1025));
        assert!(validate(&args).is_err());
        assert!(validate(&arguments(vec![input("x", "Line\nwith\ttab")])).is_ok());
    }

    #[test]
    fn text_input_defaults_are_optional_strings_and_preserve_legacy_receipts() {
        let legacy = arguments(vec![input("topic", "Topic")]);
        let legacy_spec = validate(&legacy).unwrap();
        assert_eq!(serde_json::to_value(&legacy_spec).unwrap(), legacy);
        assert_eq!(validate_stored(&legacy).unwrap(), legacy_spec);
        let mut args = legacy.clone();
        args["components"][0]["default_value"] = json!("  Rust & café\nwith\ttabs  ");
        let s = validate(&args).unwrap();
        assert_eq!(serde_json::to_value(&s).unwrap(), args);
        assert_eq!(validate_stored(&args).unwrap(), s);
        assert_eq!(fallback(&s), fallback(&legacy_spec));
        assert_eq!(legacy_fallback(&s), legacy_fallback(&legacy_spec));
        assert_eq!(answer(&args).data, answer(&legacy).data);
        let candidate = collected(&entries("default", args), &fallback(&s)).unwrap();
        assert_eq!(candidate.spec, Some(s.clone()));
        assert!(validate_values(&s, &json!({})).is_err());
        assert!(validate_values(&s, &json!({"topic":""})).is_err());
        assert_eq!(normalize(&s, ""), None);
        assert_eq!(
            validate_values(&s, &json!({"topic":"An edited answer"})),
            Ok(json!({"topic":"An edited answer"}))
        );
        assert_eq!(
            normalize(&s, "Spoken answer"),
            Some(json!({"topic":"Spoken answer"}))
        );
        let mut nested = input("topic", "Topic");
        nested["default_value"] = json!("Rust");
        for depth in 0..=MAX_GROUP_DEPTH {
            let args = arguments(vec![nested.clone()]);
            assert_eq!(
                serde_json::to_value(validate(&args).unwrap()).unwrap(),
                args,
                "depth {depth}"
            );
            nested = json!({"type":"group", "label":"Details", "components":[nested]});
        }
        let mut topic = input("topic", "Topic");
        topic["default_value"] = json!("Rust");
        let form = spec(vec![choice("single_choice"), topic]);
        assert!(validate_values(&form, &json!({"color":"red"})).is_err());
        for incomplete in ["red", "color: red", "red;", "color: red; topic:"] {
            assert_eq!(normalize(&form, incomplete), None, "{incomplete}");
        }
    }

    #[test]
    fn text_input_defaults_obey_text_answer_bounds_and_strict_shapes() {
        for value in ["x".repeat(2048), "é".repeat(1024), "  A\nB\tC  ".into()] {
            let mut component = input("x", "X");
            component["default_value"] = json!(value);
            let args = arguments(vec![component]);
            let s = validate(&args).unwrap();
            assert_eq!(serde_json::to_value(&s).unwrap(), args);
            assert!(validate_values(&s, &json!({"x":value})).is_ok());
        }
        for value in [
            "".into(),
            " \n\t".into(),
            "x\0".into(),
            "x\r".into(),
            "x\u{7f}".into(),
            "x\u{85}".into(),
            "x".repeat(2049),
            "é".repeat(1025),
        ] {
            let mut component = input("x", "X");
            component["default_value"] = json!(value);
            let args = arguments(vec![component]);
            assert!(
                validate(&args).unwrap_err().contains("default_value"),
                "{value:?}"
            );
            assert!(validate_stored(&args).is_err());
        }
        for value in [Json::Null, json!(false), json!(42), json!([]), json!({})] {
            let mut component = input("x", "X");
            component["default_value"] = value;
            assert!(serde_json::from_value::<Component>(component.clone()).is_err());
            assert!(validate(&arguments(vec![component])).is_err());
        }
        for mut component in [
            json!({"type":"text", "text":"Context"}),
            choice("buttons"),
            choice("single_choice"),
            choice("multi_choice"),
            json!({"type":"group", "label":"Details", "components":[input("x", "X")]}),
        ] {
            component["default_value"] = json!("Not a text input");
            assert!(serde_json::from_value::<Component>(component.clone()).is_err());
            assert!(validate(&arguments(vec![component])).is_err());
        }
        let mut top_level = arguments(vec![input("x", "X")]);
        top_level["default_value"] = json!("Not a component");
        assert!(validate(&top_level).is_err());
        let mut option = choice("buttons");
        option["options"][0]["default_value"] = json!("Not a component");
        assert!(validate(&arguments(vec![option])).is_err());

        // Defaults count toward the existing complete serialized-argument cap.
        let mut args = arguments(vec![input("x", "X"), input("y", "Y")]);
        for index in [0, 1] {
            args["components"][index]["default_value"] = json!("x".repeat(2048));
        }
        assert!(validate(&args).unwrap_err().contains("4096-byte"));
        let mut escaped = arguments(vec![input("x", "X")]);
        escaped["components"][0]["default_value"] = json!("\\".repeat(2048));
        assert!(validate(&escaped).unwrap_err().contains("4096-byte"));
    }

    #[test]
    fn identifiers_and_options_are_strict_and_globally_unique() {
        for id in ["", "A", "1abc", "_abc", "a.b", "a b", "é", &"a".repeat(33)] {
            assert!(validate(&arguments(vec![input(id, "X")])).is_err(), "{id}");
            let mut c = choice("buttons");
            c["options"][0]["value"] = json!(id);
            assert!(validate(&arguments(vec![c])).is_err(), "{id}");
        }
        assert!(validate(&arguments(vec![
            input(&"a".repeat(32), "X"),
            input("a_1-2", "Y")
        ]))
        .is_ok());
        assert!(validate(&arguments(vec![
            input("same", "X"),
            json!({"type":"group", "label":"G", "components":[input("same", "Y")]})
        ]))
        .is_err());
        for key in ["value", "label"] {
            let mut c = choice("buttons");
            c["options"][1][key] = c["options"][0][key].clone();
            assert!(validate(&arguments(vec![c])).is_err());
        }
        let mut c = choice("buttons");
        c["options"][1]["label"] = json!(" rED ");
        assert!(validate(&arguments(vec![c])).is_err());
        let mut c = choice("buttons");
        c["options"][0]["label"] = json!("É");
        c["options"][1]["label"] = json!("é");
        assert!(validate(&arguments(vec![c])).is_err());
        for count in [0, 1, 9] {
            let mut c = choice("buttons");
            c["options"] = json!((0..count)
                .map(|i| json!({"value":format!("o{i}"), "label":format!("Option {i}")}))
                .collect::<Vec<_>>());
            assert!(validate(&arguments(vec![c])).is_err());
        }
        let mut c = choice("buttons");
        c["options"] = json!((0..8)
            .map(|i| json!({"value":format!("o{i}"), "label":format!("Option {i}")}))
            .collect::<Vec<_>>());
        assert!(validate(&arguments(vec![c])).is_ok());
    }

    #[test]
    fn total_component_field_and_group_depth_limits() {
        let mut components = vec![input("x", "X")];
        components.extend((0..31).map(|_| json!({"type":"text", "text":"T"})));
        assert!(validate(&arguments(components.clone())).is_ok());
        components.push(json!({"type":"text", "text":"T"}));
        assert!(validate(&arguments(components)).is_err());
        assert!(validate(&arguments(
            (0..12)
                .map(|i| input(&format!("f{i}"), &format!("F{i}")))
                .collect()
        ))
        .is_ok());
        assert!(validate(&arguments(
            (0..13)
                .map(|i| input(&format!("f{i}"), &format!("F{i}")))
                .collect()
        ))
        .is_err());
        let mut nested = input("x", "X");
        for depth in 1..=4 {
            nested = json!({"type":"group", "label":"G", "components":[nested]});
            assert_eq!(
                validate(&arguments(vec![nested.clone()])).is_ok(),
                depth <= 3
            );
        }
        // Group containers themselves count toward the total.
        let components = vec![json!({"type":"group", "label":"G", "components":
            (0..32).map(|i| if i == 0 { input("x", "X") } else { json!({"type":"text", "text":"T"}) }).collect::<Vec<_>>()})];
        assert!(validate(&arguments(components)).is_err());
    }

    #[test]
    fn legacy_fallback_preserves_committed_single_and_grouped_form_receipts() {
        let single = spec(vec![choice("buttons")]);
        assert_eq!(legacy_fallback(&single), "Please answer the question.\n\nColor (color): Red (red); Blue (blue). Choose one label or value.\nReply with your answer. All fields are required.");
        let form = spec(vec![
            json!({"type":"text", "text":"Context"}),
            json!({"type":"group", "label":"Questions", "components":[choice("multi_choice"), input("notes", "Notes")]}),
        ]);
        assert_eq!(legacy_fallback(&form), "Please answer the question.\n\nContext\nQuestions:\nColor (color): Red (red); Blue (blue). Select any; separate spoken choices with commas, or say none.\nNotes (notes): Enter or say your answer.\nAnswer every field as field_id: answer; field_id: answer. Use the field IDs shown in parentheses. All fields are required.");
        for spec in [&single, &form] {
            let current = fallback(spec);
            let legacy = legacy_fallback(spec);
            assert_ne!(current, legacy);
            assert!(matches_fallback(spec, &current));
            assert!(matches_fallback(spec, &legacy));
            for changed in [
                format!("{legacy}\n"),
                legacy.replace("Red (red)", "Green (green)"),
                legacy.replace("Please answer", "Please do not answer"),
                current.replace("All fields are required.", "Some fields are optional."),
            ] {
                assert!(!matches_fallback(spec, &changed), "{changed}");
            }
        }
    }

    #[test]
    fn stored_legacy_specs_survive_when_new_wording_exceeds_current_result_limit() {
        let args = json!({"spoken":"p".repeat(1800), "components":(0..12)
            .map(|index| input(&format!("f{index}"), &"L".repeat(100)))
            .collect::<Vec<_>>()});
        assert!(args.to_string().len() <= MAX_BYTES);
        let spec = validate_stored(&args).expect("the exact original receipt was bounded");
        let old_result =
            json!({"type":"widget", "version":1, "fallback_text":legacy_fallback(&spec)});
        assert!(old_result.to_string().len() <= MAX_BYTES);
        assert!(outcome_data(&spec).to_string().len() > MAX_BYTES);
        assert!(matches_fallback(
            &spec,
            old_result["fallback_text"].as_str().unwrap()
        ));
        // Reopening is compatible, but new observations may never exceed 4096 bytes.
        assert!(validate(&args).is_err());
        assert!(!answer(&args).ok);
        assert_eq!(
            validate_stored(&serde_json::to_value(&spec).unwrap()).unwrap(),
            spec
        );
        let mut malformed = args.clone();
        malformed["action"] = json!("execute");
        assert!(validate_stored(&malformed).is_err());
        let mut malformed = args;
        malformed["components"][1]["id"] = malformed["components"][0]["id"].clone();
        assert!(validate_stored(&malformed).is_err());
    }

    #[test]
    fn complete_fallback_always_appends_content_and_instructions() {
        let s = spec(vec![
            json!({"type":"text", "text":"Important context"}),
            json!({"type":"group", "label":"Details", "components":[choice("multi_choice"), input("notes", "Notes")]}),
        ]);
        let fallback = fallback(&s);
        for required in [
            "Please answer the question.",
            "Important context",
            "Details",
            "First, Color:",
            "1. Red (red)",
            "2. Blue (blue)",
            "Select any; separate spoken choices with commas, or say none.",
            "Second, Notes:",
            "You can answer naturally, or give answers in this field order: Color, Notes.",
            "All fields are required",
        ] {
            assert!(fallback.contains(required), "missing {required}");
        }
    }

    #[test]
    fn escaped_arguments_and_results_never_exceed_observation_cap() {
        for unit in ["a", "é", "\"", "\\", "a\n", "a\t"] {
            for count in [10, 900, 1000, 1024, 1500, 2048] {
                let mut args = arguments(vec![input("x", "X")]);
                args["spoken"] = json!(unit.repeat(count));
                let output = answer(&args);
                if output.ok {
                    assert!(args.to_string().len() <= MAX_BYTES);
                    assert!(output.data.to_string().len() <= MAX_BYTES);
                }
            }
        }
        // The arguments fit but appending canonical labels can push the result over the cap.
        let mut args = arguments(vec![input("x", &"\"".repeat(256))]);
        args["spoken"] = json!("\"".repeat(1740));
        assert!(args.to_string().len() <= MAX_BYTES);
        assert!(validate(&args).unwrap_err().contains("tool-result"));
        args["spoken"] = json!(" ".repeat(4096));
        assert!(!answer(&args).ok);
    }

    #[test]
    fn submitted_values_are_complete_exact_typed_and_canonical() {
        let s = spec(vec![choice("multi_choice"), input("name", "Name"), {
            let mut c = choice("single_choice");
            c["id"] = json!("second");
            c
        }]);
        assert_eq!(
            validate_values(
                &s,
                &json!({"color":["blue", "red"], "name":" Ada ", "second":"blue"})
            )
            .unwrap(),
            json!({"color":["red", "blue"], "name":"Ada", "second":"blue"})
        );
        assert!(validate_values(&s, &json!({"color":[], "name":"Ada", "second":"red"})).is_ok());
        for bad in [
            Json::Null,
            json!([]),
            json!({}),
            json!({"color":[], "name":"Ada"}),
            json!({"color":[], "name":"Ada", "second":"red", "action":"run"}),
            json!({"color":["red", "red"], "name":"Ada", "second":"red"}),
            json!({"color":["unknown"], "name":"Ada", "second":"red"}),
            json!({"color":[true], "name":"Ada", "second":"red"}),
            json!({"color":"red", "name":"Ada", "second":"red"}),
            json!({"color":[], "name":5, "second":"red"}),
            json!({"color":[], "name":" ", "second":"red"}),
            json!({"color":[], "name":"bad\r", "second":"red"}),
            json!({"color":[], "name":"Ada", "second":"Red"}),
            json!({"color":[], "name":"Ada", "second":["red"]}),
        ] {
            assert!(validate_values(&s, &bad).is_err(), "{bad}");
        }
        let s = spec(vec![input("x", "X")]);
        assert!(validate_values(&s, &json!({"x":"é".repeat(1024)})).is_ok());
        assert!(validate_values(&s, &json!({"x":"é".repeat(1025)})).is_err());
    }

    #[test]
    fn complete_answer_limit_counts_serialized_bytes_and_normalization_obeys_it() {
        let s = spec(
            (0..8)
                .map(|i| input(&format!("f{i}"), &format!("F{i}")))
                .collect(),
        );
        let mut values = Map::new();
        for i in 0..8 {
            values.insert(
                format!("f{i}"),
                json!("a".repeat(if i == 7 { 1983 } else { 2048 })),
            );
        }
        let at_limit = Json::Object(values.clone());
        assert_eq!(at_limit.to_string().len(), MAX_ANSWER_BYTES);
        assert_eq!(validate_values(&s, &at_limit), Ok(at_limit.clone()));
        let spoken = values
            .iter()
            .map(|(id, value)| format!("{id}:{}", value.as_str().unwrap()))
            .collect::<Vec<_>>()
            .join("; ");
        assert_eq!(normalize(&s, &spoken), Some(at_limit));
        values.insert("f7".into(), json!("a".repeat(1984)));
        let over_limit = Json::Object(values);
        assert_eq!(over_limit.to_string().len(), MAX_ANSWER_BYTES + 1);
        assert!(validate_values(&s, &over_limit)
            .unwrap_err()
            .contains("16384-byte"));
        assert_eq!(normalize(&s, &format!("{spoken}a")), None);
        // Do not trim away bytes from the final field before enforcing its text limit.
        let text_fields = spec(vec![input("a", "A"), input("b", "B")]);
        let text = format!("a:x; b:{}", "a".repeat(2048));
        assert!(normalize(&text_fields, &text).is_some());
        assert_eq!(normalize(&text_fields, &format!("{text} ")), None);

        let s = spec(
            (0..4)
                .map(|i| input(&format!("f{i}"), &format!("F{i}")))
                .collect(),
        );
        let escaped = Json::Object(
            (0..4)
                .map(|i| (format!("f{i}"), json!("\\".repeat(2048))))
                .collect(),
        );
        assert!(escaped.to_string().len() > MAX_ANSWER_BYTES);
        assert!(validate_values(&s, &escaped).is_err());
        let spoken = (0..4)
            .map(|i| format!("f{i}:{}", "\\".repeat(2048)))
            .collect::<Vec<_>>()
            .join("; ");
        assert_eq!(normalize(&s, &spoken), None);
    }

    #[test]
    fn empty_multi_choice_has_a_reserved_spoken_answer() {
        let s = spec(vec![choice("multi_choice")]);
        for text in ["none", " NONE ", "None.", "none!", "none?"] {
            assert_eq!(normalize(&s, text), Some(json!({"color":[]})), "{text}");
        }
        for text in [
            "none!!",
            "none !",
            "none, red",
            "none please",
            "none\r",
            "none\0",
        ] {
            assert_eq!(normalize(&s, text), None, "{text:?}");
        }
        assert_eq!(
            validate_values(&s, &json!({"color":[]})),
            Ok(json!({"color":[]}))
        );
        let s = spec(vec![choice("multi_choice"), input("notes", "Notes")]);
        assert_eq!(
            normalize(&s, "color: none; notes: none!"),
            Some(json!({"color":[], "notes":"none!"}))
        );
        for key in ["value", "label"] {
            let mut c = choice("multi_choice");
            c["options"][0][key] = json!(if key == "label" { " NoNe " } else { "none" });
            assert!(validate(&arguments(vec![c]))
                .unwrap_err()
                .contains("reserves"));
        }
        for label in ["None!", "None.", "None?", " \tNoNe!\n "] {
            let mut c = choice("multi_choice");
            c["options"][0]["label"] = json!(label);
            assert!(
                validate(&arguments(vec![c]))
                    .unwrap_err()
                    .contains("reserves"),
                "{label:?}"
            );
        }
        for label in ["None!!", "None !", "None of these"] {
            let mut c = choice("multi_choice");
            c["options"][0]["label"] = json!(label);
            let s = spec(vec![c]);
            assert_eq!(
                normalize(&s, label),
                Some(json!({"color":["red"]})),
                "{label}"
            );
        }
        // A single-selection control can offer an actual "none" option.
        for kind in ["buttons", "single_choice"] {
            let mut c = choice(kind);
            c["options"][0] = json!({"value":"none", "label":"None"});
            let s = spec(vec![c]);
            assert_eq!(normalize(&s, "none!"), Some(json!({"color":"none"})));
            assert!(validate_values(&s, &json!({"color":[]})).is_err());
        }
    }

    #[test]
    fn normalization_matches_only_complete_choice_labels_or_values() {
        for kind in ["buttons", "single_choice"] {
            let s = spec(vec![choice(kind)]);
            for text in ["red", " RED ", "Red.", "red!", "red?"] {
                assert_eq!(normalize(&s, text), Some(json!({"color":"red"})), "{text}");
            }
            for text in [
                "r",
                "red please",
                "red or blue",
                "red, blue",
                "red!!",
                "\"red\"",
                "",
                "red !",
            ] {
                assert_eq!(normalize(&s, text), None, "{text}");
            }
        }
        let mut c = choice("single_choice");
        c["options"][0]["label"] = json!("Bright Red");
        let s = spec(vec![c]);
        assert_eq!(normalize(&s, "bright red!"), Some(json!({"color":"red"})));
        assert_eq!(normalize(&s, "red"), Some(json!({"color":"red"})));
        let s = spec(vec![choice("multi_choice")]);
        assert_eq!(
            normalize(&s, "BLUE, Red."),
            Some(json!({"color":["red","blue"]}))
        );
        assert_eq!(normalize(&s, "blue"), Some(json!({"color":["blue"]})));
        for text in [
            "red and blue",
            "red, red",
            "red,",
            "red, unknown",
            ",red",
            "red!, blue",
        ] {
            assert_eq!(normalize(&s, text), None, "{text}");
        }
    }

    #[test]
    fn ordinal_choice_references_are_bounded_exact_and_not_fuzzy() {
        let options: Vec<_> = (1..=8)
            .map(|index| json!({"value":format!("v{index}"), "label":format!("Option {index}")}))
            .collect();
        let s = spec(vec![
            json!({"type":"single_choice", "id":"pick", "label":"Pick", "options":options}),
        ]);
        for (position, ordinal) in [
            "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth",
        ]
        .iter()
        .enumerate()
        {
            for answer in [
                ordinal.to_string(),
                format!("the {ordinal} one"),
                format!("{}", position + 1),
                format!("the {ordinal} option!"),
            ] {
                assert_eq!(
                    normalize(&s, &answer),
                    Some(json!({"pick":format!("v{}", position + 1)})),
                    "{answer}"
                );
            }
        }
        for answer in ["last", "the last one", "LAST.", "8th"] {
            assert_eq!(
                normalize(&s, answer),
                Some(json!({"pick":"v8"})),
                "{answer}"
            );
        }
        for answer in [
            "0",
            "9",
            "ninth",
            "first or second",
            "second, I guess",
            "the last one please",
            "first!!",
            "first !",
            "the second one and third",
        ] {
            assert_eq!(normalize(&s, answer), None, "{answer}");
        }
        let short = spec(vec![choice("buttons")]);
        assert_eq!(normalize(&short, "third"), None);
        assert_eq!(normalize(&short, "8"), None);
        assert_eq!(normalize(&short, "staging, I guess"), None);
        let text = spec(vec![input("notes", "Notes")]);
        assert_eq!(
            normalize(&text, "the second one"),
            Some(json!({"notes":"the second one"}))
        );
    }

    #[test]
    fn exact_choice_labels_and_ids_win_over_ordinals() {
        let s = spec(vec![
            json!({"type":"buttons", "id":"pick", "label":"Pick", "options":[
                {"value":"alpha", "label":"Second!"},
                {"value":"last", "label":"First"},
                {"value":"gamma", "label":"Gamma"}
            ]}),
        ]);
        for (answer, expected) in [
            ("first", "last"),
            ("first.", "last"),
            ("second!", "alpha"),
            ("last", "last"),
            ("the last one", "gamma"),
            ("the first one", "alpha"),
        ] {
            assert_eq!(
                normalize(&s, answer),
                Some(json!({"pick":expected})),
                "{answer}"
            );
        }
        let mut c = choice("multi_choice");
        c["options"][0]["label"] = json!("Red, or blue");
        let s = spec(vec![c]);
        // A comma-bearing label is not a new deterministic shortcut: preserve
        // old comma-list receipt semantics and let the interpreter clarify it.
        assert_eq!(normalize(&s, "Red, or blue"), None);
        assert_eq!(normalize(&s, "red"), Some(json!({"color":["red"]})));
    }

    #[test]
    fn multi_choice_ordinals_are_complete_unique_and_canonical() {
        let s = spec(vec![choice("multi_choice")]);
        for answer in ["second, first", "the last one, the first one.", "2, 1"] {
            assert_eq!(
                normalize(&s, answer),
                Some(json!({"color":["red","blue"]})),
                "{answer}"
            );
        }
        for answer in [
            "first, first",
            "first, red",
            "first, third",
            "second, I guess",
            "first or last",
            "first!, last",
        ] {
            assert_eq!(normalize(&s, answer), None, "{answer}");
        }
    }

    #[test]
    fn positional_field_answers_follow_spoken_traversal_without_partial_binding() {
        let mut second = choice("buttons");
        second["id"] = json!("tone");
        second["label"] = json!("Tone");
        let s = spec(vec![
            json!({"type":"text", "text":"Read this context."}),
            json!({"type":"group", "label":"Preferences", "components":[
                choice("single_choice"),
                {"type":"group", "label":"More", "components":[second, input("topic", "Topic")]}
            ]}),
        ]);
        let expected = json!({"color":"blue", "tone":"red", "topic":"Rust"});
        for answer in ["second; first; Rust", "blue; red; Rust"] {
            assert_eq!(normalize(&s, answer), Some(expected.clone()), "{answer}");
        }
        for answer in [
            "second; first",
            "second, first, Rust",
            "second; first; Rust; extra",
            "second; ; Rust",
            "second; first;",
            "second; first, Rust",
            "second; tone: first; Rust",
            "second or first; first; Rust",
        ] {
            assert_eq!(normalize(&s, answer), None, "{answer}");
        }
        assert_eq!(
            normalize(&s, "tone: first; topic: Rust; color: second"),
            Some(expected)
        );
        let fallback = fallback(&s);
        assert!(fallback.contains("First, Color:"));
        assert!(fallback.contains("Second, Tone:"));
        assert!(fallback.contains("Third, Topic:"));
        assert!(fallback.ends_with("You can answer naturally, or give answers in this field order: Color, Tone, Topic. All fields are required."));
        assert!(!fallback.contains("field_id"));
        assert!(!fallback.contains("(color)"));
    }

    #[test]
    fn positional_multichoice_fields_require_semicolons_not_ambiguous_commas() {
        let s = spec(vec![choice("multi_choice"), input("topic", "Topic")]);
        assert_eq!(
            normalize(&s, "second, first; Rust"),
            Some(json!({"color":["red","blue"], "topic":"Rust"}))
        );
        assert_eq!(
            normalize(&s, "none; Rust, ownership"),
            Some(json!({"color":[], "topic":"Rust, ownership"}))
        );
        for answer in [
            "first, Rust",
            "first, second, Rust",
            "none, Rust",
            "first; Rust; extra",
        ] {
            assert_eq!(normalize(&s, answer), None, "{answer}");
        }
        let s = spec(vec![choice("single_choice"), input("topic", "Topic")]);
        assert_eq!(normalize(&s, "second, Rust, ownership"), None);
        assert_eq!(
            normalize(&s, "second; Rust, ownership"),
            Some(json!({"color":"blue", "topic":"Rust, ownership"}))
        );
    }

    #[test]
    fn comma_order_requires_every_field_to_be_single_choice_not_free_text() {
        let environment = json!({"type":"single_choice", "id":"environment", "label":"Environment", "options":[
            {"value":"production", "label":"Production"},
            {"value":"staging", "label":"Staging"}
        ]});
        let with_notes = spec(vec![environment.clone(), input("notes", "Notes")]);
        for answer in [
            "staging, I guess",
            "second, I guess",
            "staging, Rust",
            "second, first",
        ] {
            assert_eq!(normalize(&with_notes, answer), None, "{answer}");
        }
        assert_eq!(
            normalize(&with_notes, "staging; I guess"),
            Some(json!({"environment":"staging", "notes":"I guess"}))
        );
        let all_choices = spec(vec![environment, choice("buttons")]);
        for answer in [
            "staging, red",
            "second, first",
            "the last one, the first one",
        ] {
            assert_eq!(
                normalize(&all_choices, answer),
                Some(json!({"environment":"staging", "color":"red"})),
                "{answer}"
            );
        }
        assert_eq!(normalize(&all_choices, "staging, I guess"), None);
        let all_text = spec(vec![input("first", "First"), input("second", "Second")]);
        assert_eq!(normalize(&all_text, "one, two"), None);
        assert_eq!(
            normalize(&all_text, "one; two"),
            Some(json!({"first":"one", "second":"two"}))
        );
    }

    #[test]
    fn normalization_prioritizes_values_then_exact_labels_before_punctuation() {
        for kind in ["buttons", "single_choice", "multi_choice"] {
            let mut c = choice(kind);
            c["options"][0]["label"] = json!("blue");
            c["options"][1]["label"] = json!("red");
            let s = spec(vec![c]);
            for (text, value) in [("BLUE", "blue"), ("red", "red"), ("blue!", "blue")] {
                let value = if kind == "multi_choice" {
                    json!([value])
                } else {
                    json!(value)
                };
                assert_eq!(
                    normalize(&s, text),
                    Some(json!({"color":value})),
                    "{kind}: {text}"
                );
            }
        }
        let mut c = choice("buttons");
        c["options"][0]["label"] = json!("Blue!");
        let s = spec(vec![c]);
        assert_eq!(normalize(&s, "Blue!"), Some(json!({"color":"red"})));
        assert_eq!(normalize(&s, "Blue?"), Some(json!({"color":"blue"})));
        // Even a malformed in-memory spec cannot turn duplicate labels into a guess.
        let mut s = spec(vec![choice("buttons")]);
        if let Component::Buttons { options, .. } = &mut s.components[0] {
            options[0].label = "Same".into();
            options[1].label = "same".into();
        }
        assert_eq!(normalize(&s, "same"), None);
        assert_eq!(normalize(&s, "same!"), None);
        assert_eq!(normalize(&s, "red"), Some(json!({"color":"red"})));
    }

    #[test]
    fn field_ids_escape_duplicate_labels_delimiters_and_cross_aliases() {
        let s = spec(vec![input("a", "Same"), input("b", "same")]);
        assert_eq!(normalize(&s, "Same: one; same: two"), None);
        assert_eq!(
            normalize(&s, "A: one; b: two"),
            Some(json!({"a":"one", "b":"two"}))
        );
        let s = spec(vec![input("a", "Name: first; last"), input("b", "a")]);
        assert_eq!(
            normalize(&s, "a: Ada; b: Lovelace"),
            Some(json!({"a":"Ada", "b":"Lovelace"}))
        );
        assert!(fallback(&s).contains("First, Name: first; last:"));
        assert!(fallback(&s).contains("Second, a:"));
        let s = spec(vec![input("a", "b"), input("b", "a")]);
        assert_eq!(
            normalize(&s, "a: one; b: two"),
            Some(json!({"a":"one", "b":"two"}))
        );
    }

    #[test]
    fn normalization_handles_required_multifield_answers_without_partial_binding() {
        let s = spec(vec![choice("single_choice"), input("notes", "Notes")]);
        let expected = json!({"color":"blue", "notes":"Keep punctuation!"});
        assert_eq!(
            normalize(&s, "Notes: Keep punctuation!; Color: BLUE."),
            Some(expected.clone())
        );
        assert_eq!(validate_values(&s, &expected), Ok(expected));
        for text in [
            "blue",
            "Color: blue",
            "Notes: hi",
            "Color: blue; Unknown: hi",
            "Color: blue; Color: red",
            "Color: blue; Notes: ",
            "Color: blue; Notes: hi;",
            "Color: blue; Notes: hi; Notes: again",
        ] {
            assert_eq!(normalize(&s, text), None, "{text}");
        }
        let s = spec(vec![input("text", "Text")]);
        assert_eq!(
            normalize(&s, "  A whole utterance: keep; punctuation!  "),
            Some(json!({"text":"A whole utterance: keep; punctuation!"}))
        );
        assert_eq!(normalize(&s, " \n\t"), None);
        assert_eq!(normalize(&s, "bad\rcontrol"), None);
        assert_eq!(normalize(&s, "answer\r"), None);
        assert_eq!(normalize(&s, &format!("{}answer", " ".repeat(2048))), None);
    }

    #[test]
    fn schema_is_strict_finite_and_has_the_same_group_bound() {
        let schema = schema();
        assert_eq!(schema["additionalProperties"], false);
        assert!(!schema.to_string().contains("$ref"));
        let mut component = &schema["properties"]["components"]["items"];
        for depth in 0..=MAX_GROUP_DEPTH {
            // A real host call must survive the pinned decoder's typed-property walk.
            assert_eq!(component["type"], "object");
            assert_eq!(component["properties"]["type"]["type"], "string");
            assert_eq!(component["additionalProperties"], false);
            let variants = component["oneOf"].as_array().unwrap();
            assert!(variants.iter().all(|v| v["additionalProperties"] == false));
            let default = &component["properties"]["default_value"];
            assert_eq!(default["type"], "string");
            assert_eq!(default["minLength"], 1);
            assert_eq!(default["maxLength"], MAX_TEXT_ANSWER_BYTES);
            assert_eq!(default["allOf"][0]["pattern"], r"\S");
            assert_eq!(
                default["allOf"][1]["pattern"],
                r"^[^\u0000-\u0008\u000B-\u001F\u007F-\u009F]*$"
            );
            assert!(!component["required"]
                .as_array()
                .unwrap()
                .contains(&json!("default_value")));
            for variant in variants {
                let is_text_input = variant["properties"]["type"]["const"] == "text_input";
                assert_eq!(
                    variant["properties"].get("default_value").is_some(),
                    is_text_input
                );
                assert!(!variant["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("default_value")));
                if is_text_input {
                    assert_eq!(&variant["properties"]["default_value"], default);
                }
            }
            assert_eq!(
                variants
                    .iter()
                    .any(|v| v["properties"]["type"]["const"] == "group"),
                depth < MAX_GROUP_DEPTH
            );
            if depth < MAX_GROUP_DEPTH {
                component = &component["properties"]["components"]["items"];
            } else {
                assert!(component["properties"].get("components").is_none());
            }
        }
        assert_eq!(schema["properties"]["components"]["maxItems"], 32);
        assert!(schema.to_string().len() < 40000);
    }

    #[test]
    fn collector_pairs_success_and_deduplicates_observations() {
        let args = arguments(vec![choice("buttons")]);
        let s = validate(&args).unwrap();
        let fallback = fallback(&s);
        let entries = entries("a", args);
        let mut collector = Collector::default();
        for entry in &entries {
            collector.record(entry);
            collector.record(entry);
        }
        assert_eq!(
            collector.finish(&fallback),
            Some(Candidate {
                call_id: "a".into(),
                prompt: fallback.clone(),
                spec: Some(s)
            })
        );
        assert_eq!(collector.finish("changed").unwrap().call_id, "a");
        assert_eq!(
            collector.finish(&format!(" {fallback}")).unwrap().call_id,
            "a"
        );
        assert_eq!(
            collector.finish(&format!("{fallback}\n")).unwrap().call_id,
            "a"
        );
        assert!(collected(&entries[..1], &fallback).is_none());
        assert!(collected(&entries[1..], &fallback).is_none());
        for entry in self::entries("b", arguments(vec![choice("buttons")])) {
            collector.record(&entry);
        }
        assert_eq!(collector.finish(&fallback).unwrap().call_id, "b");
    }

    #[test]
    fn collector_rejects_forgery_truncation_and_incomplete_projections() {
        let args = arguments(vec![choice("buttons")]);
        let fallback = fallback(&validate(&args).unwrap());
        for mutate in 0..16 {
            let mut entries = entries("a", args.clone());
            if let EntryContent::Tool {
                call_id,
                name,
                outcome,
            } = &mut entries[1]
            {
                match mutate {
                    0 => outcome.effect_unknown = true,
                    1 => outcome.truncated = true,
                    2 => outcome.data.omitted_bytes = 1,
                    3 => outcome.data.original_bytes += 1,
                    4 => {
                        outcome.data.bytes = b"{}".to_vec();
                        outcome.data.original_bytes = 2;
                    }
                    5 => outcome.ok = false,
                    6 => name.bytes = b"other".to_vec(),
                    7 => call_id.bytes = b"b".to_vec(),
                    8 => outcome.workspace.omitted_bytes = 1,
                    9 => outcome.message.omitted_bytes = 1,
                    10 => outcome.code.omitted_bytes = 1,
                    11 => outcome.effect.omitted_bytes = 1,
                    12 => {
                        outcome.message.bytes = b"forged".to_vec();
                        outcome.message.original_bytes = 6;
                    }
                    _ => {}
                }
            }
            if let EntryContent::Assistant {
                omitted_blocks,
                blocks,
                ..
            } = &mut entries[0]
            {
                if mutate == 13 {
                    *omitted_blocks = 1;
                }
                if let BlockView::ToolCall {
                    arguments, name, ..
                } = &mut blocks[0]
                {
                    if mutate == 14 {
                        arguments.omitted_bytes = 1;
                    }
                    if mutate == 15 {
                        name.original_bytes += 1;
                    }
                }
            }
            assert!(
                collected(&entries, &fallback).is_none(),
                "mutation {mutate}"
            );
        }
    }

    #[test]
    fn collector_ignores_failed_attempts_but_rejects_conflicting_ids_and_raw_oversize() {
        let args = arguments(vec![choice("buttons")]);
        let fallback = fallback(&validate(&args).unwrap());
        let mut collector = Collector::default();
        for entry in entries("bad", arguments(vec![]))
            .into_iter()
            .chain(entries("good", args.clone()))
        {
            collector.record(&entry);
        }
        assert!(collector.finish(&fallback).is_some());
        let mut conflicting = args.clone();
        conflicting["spoken"] = json!("Changed");
        for entry in entries("good", conflicting) {
            collector.record(&entry);
        }
        assert!(collector.finish(&fallback).is_none());
        // Even an invalid attempt cannot reuse the successful call's identity.
        for failed_first in [true, false] {
            let mut collector = Collector::default();
            let failed = entries("same", arguments(vec![]));
            let good = entries("same", args.clone());
            let ordered = if failed_first {
                [failed, good]
            } else {
                [good, failed]
            };
            for entry in ordered.into_iter().flatten() {
                collector.record(&entry);
            }
            assert!(collector.finish(&fallback).is_none());
        }
        // A failed outcome cannot contradict a successful result under the same ID.
        let mut duplicate = entries("duplicate", args.clone());
        let mut collector = Collector::default();
        for entry in &duplicate {
            collector.record(entry);
        }
        if let EntryContent::Tool { outcome, .. } = &mut duplicate[1] {
            outcome.ok = false;
        }
        collector.record(&duplicate[1]);
        assert!(collector.finish(&fallback).is_none());
        let mut entries = entries("raw", args);
        if let EntryContent::Assistant { blocks, .. } = &mut entries[0] {
            if let BlockView::ToolCall { arguments, .. } = &mut blocks[0] {
                arguments.bytes.extend(vec![b' '; MAX_BYTES]);
                arguments.original_bytes = arguments.bytes.len() as u64;
            }
        }
        assert!(collected(&entries, &fallback).is_none());
    }
}
