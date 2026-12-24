use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn blank_side_question_is_rejected_without_calling_the_coding_model() {
    // A fake Claude Code reports its side-question launches without using a provider.
    let fixture = tempfile::tempdir().unwrap();
    let claude = fixture.path().join("claude");
    std::fs::write(&claude, r##"#!/bin/sh
root=$(dirname "$0")
case "$*" in
 *--version*) echo '2.1.357 (Claude Code)'; exit;;
 'agents --json') echo '[]'; exit;;
 *--no-session-persistence*) echo ask >> "$root/asks"; echo '{"type":"result","is_error":false,"result":"Side answer","modelUsage":{}}'; exit;;
esac
while IFS= read -r line; do
 case "$line" in
 *'"type":"user"'*)
 echo '{"type":"system","subtype":"init","model":"claude-opus-test"}'
 echo '{"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","role":"assistant","model":"claude-opus-test","content":[{"type":"text","text":"Done."}],"usage":{"input_tokens":5,"output_tokens":3}}}'
 echo '{"type":"result","subtype":"success","is_error":false,"result":"Done.","modelUsage":{}}';;
 esac
done
"##).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = Covalent::with_env(
        vec![],
        &[("COVALENT_CLAUDE_CODE", claude.to_str().unwrap())],
    );
    let repo = app.data().join("repos/me/proj");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    std::fs::write(repo.join("README.md"), "hello").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-m", "initial"]);
    git(&["remote", "add", "origin", repo.to_str().unwrap()]);
    git(&["fetch", "origin"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let chat = app.chat();
    app.model.push(Reply::call(
        "session_start",
        json!({"repo":"me/proj", "name":"alpha",
        "task":"Read README", "model":"gpt-6-luna", "effort":"medium"}),
    ));
    app.say(&chat, "Start the approved coding session.");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });

    // Each chat turn needs two chat-model requests (the tool call and the
    // final reply); a third request would be the separate coding model's ask.
    for args in [
        json!({"session":"alpha"}),
        json!({"session":"alpha", "question":" \n\t "}),
    ] {
        let before = app.model.requests().len();
        app.model.push(Reply::call("session_ask", args));
        let body = app.say(&chat, "Ask the coding agent.");
        let count = app.model.requests().len() - before;
        assert_eq!(
            count, 2,
            "blank question must not incur a coding-model request: {body}"
        );
        let reply = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .unwrap();
        let action = &reply["activity"][0];
        assert_eq!(action["tool"], "session_ask", "{reply}");
        assert_eq!(action["state"], "failed", "{reply}");
        assert!(
            action["error"].as_str().is_some_and(|s| !s.is_empty()),
            "{reply}"
        );
    }
    // A genuine question still makes the side request and returns its answer.
    let before = app.model.requests().len();
    app.model.push(Reply::call(
        "session_ask",
        json!({"session":"alpha", "question":"What did you find?"}),
    ));
    let body = app.say(&chat, "Ask what it found.");
    assert_eq!(app.model.requests().len() - before, 3, "{body}");
    let reply = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(reply["activity"][0]["state"], "done", "{reply}");
    let requests = app.model.requests();
    let input = requests.last().unwrap()["input"].as_array().unwrap();
    let output = input
        .iter()
        .rev()
        .find(|v| v["type"] == "function_call_output")
        .unwrap();
    let result: Value = serde_json::from_str(output["output"].as_str().unwrap()).unwrap();
    assert_eq!(result["ok"], true, "{result}");
    assert!(
        !result["data"]["answer"].as_str().unwrap_or("").is_empty(),
        "{result}"
    );

    // The same guard applies to Claude Code before it launches a separate
    // question process; a real question still launches it and succeeds.
    app.model.push(Reply::call(
        "session_start",
        json!({"repo":"me/proj", "name":"beta", "task":"Read README", "backend":"claude-code"}),
    ));
    app.say(&chat, "Start the approved Claude Code session.");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "notice")
            .count()
            >= 2
    });
    app.model.push(Reply::call(
        "session_ask",
        json!({"session":"beta", "question":"  "}),
    ));
    let body = app.say(&chat, "Ask Claude Code.");
    let reply = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(reply["activity"][0]["state"], "failed", "{reply}");
    assert!(
        !fixture.path().join("asks").exists(),
        "empty question launched Claude Code"
    );
    app.model.push(Reply::call(
        "session_ask",
        json!({"session":"beta", "question":"What did you find?"}),
    ));
    let body = app.say(&chat, "Ask Claude Code what it found.");
    let reply = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(reply["activity"][0]["state"], "done", "{reply}");
    assert_eq!(
        std::fs::read_to_string(fixture.path().join("asks"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}
