use crate::memory::SEARCH;
use reagent::session_api::{BlockView, ContentBytes, EntryContent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Action is one tool call a reply made, as the thread lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    /// call_id ties a call to its outcome.
    pub call_id: String,
    pub tool: String,
    /// target is the path or search text the call names, when it names one.
    pub target: Option<String>,
    /// targets lists files actually read or published by a multi-file operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// state is `working`, `done`, `failed`, or `stopped` when the reply ended first.
    pub state: String,
    /// operation is what a file tool reported doing, such as `create` or `update`.
    pub operation: Option<String>,
    /// error is a failed call's message.
    pub error: Option<String>,
    /// session is the re:agent Session a successful `session_start` or `session_send` reached,
    /// so the thread can link to its live view. Rows stored before it have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// memory is the ID of the fact a `remember` call pinned, so the thread can offer Undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<String>,
    /// Images are chat-owned media references, never the tool's raw result or a file path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::tool_images::Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_source: Option<crate::tool_images::Source>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_unavailable: bool,
}

/// Record adds a Run's new tool calls, and the outcomes of earlier ones, from one Entry.
/// It reports whether anything changed; an Entry seen twice changes nothing.
pub fn record(activity: &mut Vec<Action>, content: &EntryContent) -> bool {
    match content {
        EntryContent::Assistant { blocks, .. } => {
            let before = activity.len();
            for block in blocks {
                let BlockView::ToolCall {
                    call_id,
                    name,
                    arguments,
                } = block
                else {
                    continue;
                };
                let call_id = text(call_id);
                if activity.iter().any(|a| a.call_id == call_id) {
                    continue;
                }
                let tool = text(name);
                activity.push(Action {
                    target: target(&tool, &arguments.bytes),
                    targets: Vec::new(),
                    call_id,
                    tool,
                    state: "working".into(),
                    operation: None,
                    error: None,
                    session: None,
                    memory: None,
                    images: Vec::new(),
                    image_source: None,
                    image_unavailable: false,
                });
            }
            activity.len() > before
        }
        EntryContent::Tool {
            call_id, outcome, ..
        } => {
            let call_id = text(call_id);
            let Some(action) = activity
                .iter_mut()
                .find(|a| a.call_id == call_id && a.state == "working")
            else {
                return false;
            };
            action.state = if outcome.ok { "done" } else { "failed" }.into();
            if matches!(
                action.tool.as_str(),
                "mcp_list" | "mcp_describe" | "mcp_call"
            ) {
                // Don't project raw result data, review fields, or free-form errors here.
                // Chat capture handles admitted previews separately.
                if !outcome.ok {
                    action.error = Some(if outcome.effect_unknown {
                        "The server may have acted. Check it before trying again."
                    } else {
                        match outcome.code.bytes.as_slice() {
                            b"mcp_tool_error" => "The server reported an error and may have changed remote state.",
                            b"permission_denied" => "MCP access was not granted.",
                            b"not_executed" | b"cancelled" => "The MCP tool did not run.",
                            b"mcp_stale" => "The MCP tool description was out of date.",
                            _ => "The MCP tool failed.",
                        }
                    }.into());
                }
                return true;
            }
            // A file read's data holds the file and is cut short; only small results parse.
            let data: Value = serde_json::from_slice(&outcome.data.bytes).unwrap_or_default();
            if action.tool == "edit_file" {
                action.targets = edited_files(&outcome.data.bytes);
                if !action.targets.is_empty() {
                    action.target = None;
                }
            }
            let partial_multi_read = action.tool == "read_file"
                && outcome.ok
                && action.target.is_none()
                && outcome.data.omitted_bytes > 0;
            if action.tool == "read_file" && outcome.ok {
                action.targets = read_files(&outcome.data.bytes);
                if !action.targets.is_empty() {
                    action.target = None;
                }
                if let Some(failed) = read_errors(&outcome.data.bytes) {
                    action.state = "failed".into();
                    action.error = Some(failed);
                }
            }
            action.operation = if partial_multi_read {
                Some("partial_observation".into())
            } else {
                data["operation"].as_str().map(str::to_owned)
            };
            if action.target.is_none() || (action.tool == "render_pdf_page" && outcome.ok) {
                action.target = data["path"].as_str().map(str::to_owned);
            }
            if !outcome.ok {
                action.error = Some(
                    if outcome.code.bytes == b"not_executed"
                        && outcome.message.bytes == b"no_followup_step"
                    {
                        "The tool did not run because the reply reached its model request limit."
                            .into()
                    } else {
                        text(&outcome.message)
                    },
                );
            }
            let reached = matches!(action.tool.as_str(), "session_start" | "session_send");
            if outcome.ok
                && reached
                && data["backend"] == crate::coding::BACKEND
                && data["viewable"] != false
            {
                action.session = data["session_id"].as_str().map(str::to_owned);
            }
            if outcome.ok && action.tool == crate::memory::REMEMBER && data["saved"] == true {
                action.memory = data["id"].as_str().map(str::to_owned);
            }
            true
        }
        _ => false,
    }
}

/// Stop marks calls that never reported an outcome, because the reply ended first.
pub fn stop(activity: &mut [Action]) {
    for action in activity.iter_mut().filter(|a| a.state == "working") {
        action.state = "stopped".into();
    }
}

/// Extract complete published entries even when the observation cuts a long result short.
/// An incomplete entry is never guessed: a failed edit can have published only a prefix.
fn edited_files(bytes: &[u8]) -> Vec<String> {
    let prefix = match std::str::from_utf8(bytes) {
        Ok(prefix) => prefix,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
    };
    let Some(mut rest) = prefix.strip_prefix("{\"files\":[") else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    loop {
        let mut entries = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        let Some(Ok(entry)) = entries.next() else {
            break;
        };
        if let Some(path) = entry["path"].as_str() {
            paths.push(path.to_owned());
        }
        rest = &rest[entries.byte_offset()..];
        let Some(next) = rest.strip_prefix(',') else {
            break;
        };
        rest = next;
    }
    paths
}

/// A multi-read reports per-file errors inside an otherwise successful outcome.
/// Capture only complete error entries, even when later file content is truncated.
fn read_errors(bytes: &[u8]) -> Option<String> {
    let prefix = match std::str::from_utf8(bytes) {
        Ok(prefix) => prefix,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?,
    };
    let mut rest = prefix.trim_start().strip_prefix('{')?;
    loop {
        let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let key = keys.next()?.ok()?;
        rest = rest[keys.byte_offset()..]
            .trim_start()
            .strip_prefix(':')?
            .trim_start();
        if key == "errors" {
            let mut entries = rest.strip_prefix('[')?;
            let mut paths = Vec::new();
            loop {
                let mut values = serde_json::Deserializer::from_str(entries).into_iter::<Value>();
                let Some(Ok(entry)) = values.next() else {
                    break;
                };
                if let Some(path) = entry["path"].as_str() {
                    paths.push(path.to_owned());
                }
                entries = entries[values.byte_offset()..].trim_start();
                let Some(next) = entries.strip_prefix(',') else {
                    break;
                };
                entries = next.trim_start();
            }
            return (!paths.is_empty()).then(|| format!("Could not read: {}", paths.join(", ")));
        }
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        values.next()?.ok()?;
        rest = rest[values.byte_offset()..]
            .trim_start()
            .strip_prefix(',')?
            .trim_start();
    }
}

/// Extract only complete file entries from a multi-read result. The observation can
/// end in the middle of the JSON, and errors or omitted paths are not reads.
fn read_files(bytes: &[u8]) -> Vec<String> {
    let prefix = match std::str::from_utf8(bytes) {
        Ok(prefix) => prefix,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
    };
    let Some(mut rest) = prefix.trim_start().strip_prefix('{') else {
        return Vec::new();
    };
    loop {
        let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let Some(Ok(key)) = keys.next() else {
            return Vec::new();
        };
        rest = &rest[keys.byte_offset()..];
        let Some(value) = rest.trim_start().strip_prefix(':') else {
            return Vec::new();
        };
        rest = value.trim_start();
        if key == "files" {
            let Some(mut entries) = rest.strip_prefix('[') else {
                return Vec::new();
            };
            let mut paths = Vec::new();
            loop {
                let mut values = serde_json::Deserializer::from_str(entries).into_iter::<Value>();
                let Some(Ok(entry)) = values.next() else {
                    break;
                };
                if let Some(path) = entry["path"].as_str() {
                    paths.push(path.to_owned());
                }
                entries = entries[values.byte_offset()..].trim_start();
                let Some(next) = entries.strip_prefix(',') else {
                    break;
                };
                entries = next;
            }
            return paths;
        }
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        if !matches!(values.next(), Some(Ok(_))) {
            return Vec::new();
        }
        rest = rest[values.byte_offset()..].trim_start();
        let Some(next) = rest.strip_prefix(',') else {
            return Vec::new();
        };
        rest = next.trim_start();
    }
}

fn text(bytes: &ContentBytes) -> String {
    String::from_utf8_lossy(&bytes.bytes).into_owned()
}

/// Target reads the argument a row names: a search's text or topic, an image's path, a repository,
/// a coding Session's name, or a file's path.
fn target(tool: &str, arguments: &[u8]) -> Option<String> {
    let key = match tool {
        "mcp_list" | "mcp_describe" | "mcp_call" => return None,
        "search_text" | "repo_find" | SEARCH => "query",
        "generate_image" => "output_path",
        "repo_clone" => "repo",
        crate::memory::REMEMBER => "fact",
        "session_start" => "name",
        tool if tool.starts_with("session_") => "session",
        _ => "path",
    };
    if let Ok(arguments) = serde_json::from_slice::<Value>(arguments) {
        let named = arguments[key].as_str().filter(|target| !target.is_empty());
        let topic = || arguments["topic"].as_str().filter(|_| tool == SEARCH);
        return named.or_else(topic).map(str::to_owned);
    }
    // Long arguments, such as a whole file's text, arrive cut short; the path usually comes first.
    let arguments = String::from_utf8_lossy(arguments);
    let start = arguments.find(&format!("\"{key}\":"))? + key.len() + 3;
    let mut value = serde_json::Deserializer::from_str(arguments[start..].trim_start());
    String::deserialize(&mut value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bytes(text: &str) -> Value {
        json!({"bytes": text.as_bytes(), "original_bytes": text.len(), "omitted_bytes": 0})
    }

    /// Outcome records one call of `tool` and its outcome, and returns the Session it links.
    fn outcome(tool: &str, ok: bool, data: Value) -> Option<String> {
        let call = json!({"kind": "assistant", "omitted_blocks": 0, "native_bytes_omitted": 0,
            "blocks": [{"kind": "tool_call", "call_id": bytes("a"), "name": bytes(tool),
                "arguments": bytes(r#"{"session":"fix-it"}"#)}]});
        let result = json!({"kind": "tool", "call_id": bytes("a"), "name": bytes(tool),
            "outcome": {"ok": ok, "code": bytes(""), "message": bytes(""),
                "data": bytes(&data.to_string()), "workspace": bytes(""), "truncated": false,
                "effect": bytes(""), "effect_unknown": false}});
        let mut activity = vec![];
        for entry in [call, result] {
            assert!(record(
                &mut activity,
                &serde_json::from_value(entry).unwrap()
            ));
        }
        activity.pop().unwrap().session
    }

    #[test]
    fn only_a_reagent_session_a_tool_reached_is_linked() {
        let reached = json!({"backend": "re:agent", "session_id": "0123456789abcdef"});
        for tool in ["session_start", "session_send"] {
            assert_eq!(
                outcome(tool, true, reached.clone()).as_deref(),
                Some("0123456789abcdef")
            );
        }
        let native = json!({"backend": "claude-code", "session_id": "native-1"});
        assert_eq!(outcome("session_start", true, native), None);
        assert_eq!(outcome("session_start", false, reached.clone()), None);
        assert_eq!(outcome("session_status", true, reached), None);
        assert_eq!(
            outcome("session_send", true, json!({"name": "fix-it"})),
            None
        );
    }

    #[test]
    fn mcp_review_arguments_do_not_enter_activity() {
        let malformed = br#"{"server":"home","path":"private""#;
        assert_eq!(target("mcp_call", malformed), None);
    }

    #[test]
    fn an_action_stored_before_sessions_were_linked_still_reads() {
        let old = json!({"call_id": "a", "tool": "session_start", "target": "fix-it", "state": "done", "operation": null, "error": null});
        let action: Action = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(action.session, None);
        assert_eq!(serde_json::to_value(&action).unwrap(), old);
    }
}
