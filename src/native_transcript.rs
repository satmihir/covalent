//! Reads the transcript Claude Code keeps for each session under `~/.claude/projects`.
//!
//! Claude Code documents this file as its own, so nothing here may assume a line's shape:
//! lines that do not read as expected are skipped, and a missing file is an empty transcript.

use serde::Deserialize;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Item is one thing that happened in a session, in order.
#[derive(Debug, PartialEq, Eq)]
pub enum Item {
    /// What the session was told: its task, or a later message.
    Prompt(String),
    /// Text Claude wrote.
    Reply(String),
    /// A tool Claude called, as `name(arguments)`.
    Tool(String),
    /// A tool call that failed.
    ToolFailed,
    /// Claude Code finished answering a prompt.
    TurnEnd,
}

/// Transcript is what one read of a session's file found.
#[derive(Debug, Default)]
pub struct Transcript {
    pub items: Vec<Item>,
    pub model: String,
    pub effort: String,
    /// Tokens the model read, counting each request's whole context.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub pull_requests: Vec<String>,
    /// Where the file ended, for reading only what comes later.
    pub end: u64,
}

impl Transcript {
    /// The last text Claude wrote here.
    pub fn reply(&self) -> Option<&str> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Reply(text) => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn turn_ended(&self) -> bool {
        self.items.contains(&Item::TurnEnd)
    }
}

/// Describe writes one item as a line of history the chat model can read.
pub fn describe(item: &Item) -> String {
    match item {
        Item::Prompt(text) => format!("user: {}", clip(text, 1500)),
        Item::Reply(text) => format!("assistant: {}", clip(text, 1500)),
        Item::Tool(call) => format!("tool call: {call}"),
        Item::ToolFailed => "tool result: failed".into(),
        Item::TurnEnd => String::new(),
    }
}

/// Find looks for the transcript of the session with this full ID. Claude Code names the
/// folder after the session's directory by a rule it may change, so every folder is looked in.
pub fn find(home: &Path, session_id: &str) -> Option<PathBuf> {
    let name = format!("{session_id}.jsonl");
    std::fs::read_dir(home.join(".claude").join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(&name))
        .find(|path| path.is_file())
}

/// Length is where a transcript ends now, so a later read can start there.
pub fn length(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

#[derive(Deserialize)]
struct Kind<'a> {
    #[serde(rename = "type", borrow)]
    kind: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    subtype: Option<String>,
    #[serde(default)]
    is_sidechain: bool,
    #[serde(default)]
    is_meta: bool,
    message: Option<Message>,
    effort: Option<String>,
    pr_url: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    #[serde(default)]
    content: Value,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

/// Read reads a transcript from byte `from` on. A line still being written is left for the
/// next read.
pub fn read(path: &Path, from: u64) -> Transcript {
    let mut found = Transcript {
        end: from,
        ..Default::default()
    };
    let Ok(mut file) = File::open(path) else {
        return found;
    };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return found;
    }
    let mut counted = String::new();
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(n) if n > 0 && line.ends_with('\n') => found.end += n as u64,
            _ => return found,
        }
        // Most of the file is request logs; only these four kinds are parsed in full.
        let kind = serde_json::from_str::<Kind>(&line)
            .ok()
            .and_then(|k| k.kind);
        if !matches!(kind, Some("user" | "assistant" | "system" | "pr-link")) {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else {
            continue;
        };
        // A subagent's messages are not the session's own conversation.
        if parsed.is_sidechain {
            continue;
        }
        match kind {
            Some("pr-link") => found.pull_requests.extend(parsed.pr_url),
            Some("system") if parsed.subtype.as_deref() == Some("turn_duration") => {
                found.items.push(Item::TurnEnd)
            }
            Some("user") if !parsed.is_meta => user(&mut found, parsed),
            Some("assistant") => assistant(&mut found, parsed, &mut counted),
            _ => {}
        }
    }
}

fn user(found: &mut Transcript, line: Line) {
    let Some(message) = line.message else {
        return;
    };
    if let Some(text) = message.content.as_str() {
        found.items.push(Item::Prompt(text.to_owned()));
        return;
    }
    for block in message.content.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => found
                .items
                .extend(block["text"].as_str().map(|t| Item::Prompt(t.to_owned()))),
            Some("tool_result") if block["is_error"] == true => found.items.push(Item::ToolFailed),
            _ => {}
        }
    }
}

fn assistant(found: &mut Transcript, line: Line, counted: &mut String) {
    let Some(message) = line.message else {
        return;
    };
    found.effort = line.effort.unwrap_or(std::mem::take(&mut found.effort));
    found.model = message.model.unwrap_or(std::mem::take(&mut found.model));
    // One response is written as a line for each of its blocks, each repeating its usage.
    let id = message.id.unwrap_or_default();
    if let Some(usage) = message.usage.filter(|_| id != *counted) {
        found.input_tokens +=
            usage.input_tokens + usage.cache_creation_input_tokens + usage.cache_read_input_tokens;
        found.output_tokens += usage.output_tokens;
        *counted = id;
    }
    for block in message.content.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or("");
                if !text.trim().is_empty() {
                    found.items.push(Item::Reply(text.to_owned()));
                }
            }
            Some("tool_use") => found.items.push(Item::Tool(format!(
                "{}({})",
                block["name"].as_str().unwrap_or("tool"),
                clip(&block["input"].to_string(), 120)
            ))),
            _ => {}
        }
    }
}

/// Clip shortens text to `limit` bytes at a character boundary.
pub fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = concat!(
        r#"{"type":"api-request","params":{"type":"user"},"message":"not ours"}"#,
        "\n",
        r#"{"type":"user","message":{"role":"user","content":"Fix the bug"},"isSidechain":false}"#,
        "\n",
        r#"{"type":"assistant","effort":"high","message":{"id":"m1","model":"claude-opus-5-5","content":[{"type":"text","text":"Looking."}],"usage":{"input_tokens":2,"cache_read_input_tokens":98,"output_tokens":10}}}"#,
        "\n",
        r#"{"type":"assistant","effort":"high","message":{"id":"m1","model":"claude-opus-5-5","content":[{"type":"tool_use","name":"Bash","input":{"command":"ls"}}],"usage":{"input_tokens":2,"cache_read_input_tokens":98,"output_tokens":10}}}"#,
        "\n",
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","is_error":true,"content":"no"}]}}"#,
        "\n",
        r#"{"type":"assistant","isSidechain":true,"message":{"id":"s1","content":[{"type":"text","text":"subagent"}]}}"#,
        "\n",
        "not json\n",
        r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"Done.\nPR opened."}],"usage":{"input_tokens":5,"output_tokens":7}}}"#,
        "\n",
        r#"{"type":"pr-link","prUrl":"https://example.invalid/pull/1"}"#,
        "\n",
        r#"{"type":"system","subtype":"turn_duration","durationMs":5}"#,
        "\n",
    );

    #[test]
    fn a_transcript_reads_as_prompts_replies_tool_calls_and_turn_ends() {
        let dir = tempfile::tempdir().unwrap();
        let id = "11111111-2222-3333-4444-555555555555";
        let project = dir.path().join(".claude/projects/-some-folder");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{id}.jsonl")), LINES).unwrap();
        let path = find(dir.path(), id).unwrap();
        let read_all = read(&path, 0);
        assert_eq!(
            read_all.items,
            [
                Item::Prompt("Fix the bug".into()),
                Item::Reply("Looking.".into()),
                Item::Tool(r#"Bash({"command":"ls"})"#.into()),
                Item::ToolFailed,
                Item::Reply("Done.\nPR opened.".into()),
                Item::TurnEnd,
            ]
        );
        assert_eq!(
            (read_all.model.as_str(), read_all.effort.as_str()),
            ("claude-opus-5-5", "high")
        );
        assert_eq!((read_all.input_tokens, read_all.output_tokens), (105, 17));
        assert_eq!(read_all.pull_requests, ["https://example.invalid/pull/1"]);
        assert_eq!(read_all.reply(), Some("Done.\nPR opened."));
        assert_eq!(read_all.end, LINES.len() as u64);
        assert!(find(dir.path(), "00000000-0000-0000-0000-000000000000").is_none());
    }

    #[test]
    fn a_later_read_sees_only_what_was_written_since_and_waits_for_whole_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        std::fs::write(&path, LINES).unwrap();
        let from = length(&path);
        assert!(read(&path, from).items.is_empty());
        let next = r#"{"type":"user","message":{"content":"Now add a test"}}"#;
        std::fs::write(&path, format!("{LINES}{next}")).unwrap();
        let partial = read(&path, from);
        assert!(partial.items.is_empty() && partial.end == from);
        std::fs::write(&path, format!("{LINES}{next}\n")).unwrap();
        let whole = read(&path, from);
        assert_eq!(whole.items, [Item::Prompt("Now add a test".into())]);
        assert!(!whole.turn_ended() && whole.reply().is_none());
        assert!(read(&dir.path().join("missing"), 0).items.is_empty());
    }
}
