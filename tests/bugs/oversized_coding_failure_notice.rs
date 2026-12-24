use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

#[test]
fn a_long_failure_is_offered_without_losing_the_full_notice() {
    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // A fake Claude Code produces one overlong UTF-8/escaped failure and one
    // short failure. Both are real coding notices in the same chat.
    let long = format!("IMPORTANT_LONG_FAILURE {}", "é💬\t\\\"".repeat(1200));
    let result = |reason: &str| {
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":reason,"modelUsage":{}}).to_string()
    };
    let tools = tempfile::tempdir().unwrap();
    let claude = tools.path().join("claude");
    std::fs::write(&claude, format!("#!/bin/sh\ncase \"$*\" in *--version*) echo '2.1.357 (Claude Code)'; exit;; 'agents --json') echo '[]'; exit;; esac\nwhile IFS= read -r line; do\n case \"$line\" in *'\"type\":\"user\"'*)\n echo '{{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-opus-test\"}}'\n case \"$line\" in *SHORT_TASK_MAGIC*) printf '%s\\n' '{}';; *) printf '%s\\n' '{}';; esac;; esac\ndone\n", result("SHORT_FAILURE_MARKER"), result(&long))).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = Covalent::with_env(
        vec![],
        &[("COVALENT_CLAUDE_CODE", claude.to_str().unwrap())],
    );
    let source = tempfile::tempdir().unwrap();
    git(source.path(), &["init", "-b", "main"]);
    git(source.path(), &["config", "user.name", "Test"]);
    git(source.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(source.path().join("README.md"), "repo\n").unwrap();
    git(source.path(), &["add", "README.md"]);
    git(source.path(), &["commit", "-m", "initial"]);
    let parent = app.data().join("repos/me");
    std::fs::create_dir_all(&parent).unwrap();
    git(&parent, &["clone", source.path().to_str().unwrap(), "proj"]);
    app.model.push(Reply::Calls(vec![
        ("session_start".into(), json!({"repo":"me/proj","name":"longbad","task":"Investigate failure","backend":"claude-code"})),
        ("session_start".into(), json!({"repo":"me/proj","name":"shortbad","task":"SHORT_TASK_MAGIC","backend":"claude-code"})),
    ]));
    app.model.push(Reply::text("Started."));
    let chat = app.chat();
    app.say(&chat, "Start the approved coding sessions.");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
        let notices: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "notice")
            .collect();
        if notices.len() >= 2 {
            let full = notices
                .iter()
                .find(|m| {
                    m["text"]
                        .as_str()
                        .unwrap_or("")
                        .contains("IMPORTANT_LONG_FAILURE")
                })
                .unwrap()["text"]
                .as_str()
                .unwrap();
            assert!(full.contains(&long), "owner must see the complete failure");
            break;
        }
        assert!(Instant::now() < deadline, "notices did not arrive: {body}");
        std::thread::sleep(Duration::from_millis(20));
    }
    app.say(&chat, "What happened to the coding sessions?");
    // Either notice may arrive first. Any one that did not fit must be offered
    // on the next turn, while already offered notices are not reoffered.
    app.say(&chat, "And the other session?");
    let request = app.model.requests().last().unwrap().clone();
    let input = request["input"].to_string();
    assert!(
        input.contains("SHORT_FAILURE_MARKER"),
        "short failure was lost: {input}"
    );
    assert_eq!(
        input.matches("IMPORTANT_LONG_FAILURE").count(),
        1,
        "the long failure must be offered exactly once: {input}"
    );
    let mut found = false;
    for message in request["input"].as_array().unwrap() {
        for content in message["content"].as_array().into_iter().flatten() {
            let text = content["text"].as_str().unwrap_or("");
            if let Some(note) =
                text.strip_prefix("Note from the application this message was sent through:\n")
            {
                assert!(note.len() <= 3000, "notice budget exceeded: {}", note.len());
                for line in note.lines().filter_map(|line| line.strip_prefix("- ")) {
                    let offered: String =
                        serde_json::from_str(line).expect("notice must be valid JSON and UTF-8");
                    if offered.contains("IMPORTANT_LONG_FAILURE") {
                        let prefix = offered
                            .strip_suffix(" [Notice shortened; full notice is in the chat thread.]")
                            .expect("model must know the notice was cut");
                        assert!(prefix.contains("IMPORTANT_LONG_FAILURE"));
                        assert!(prefix.len() < long.len());
                        found = true;
                    }
                }
            }
        }
    }
    assert!(found, "the overlong notice was never delivered");
}
