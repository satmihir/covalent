use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

#[test]
fn a_failed_coding_notice_omitted_from_one_turn_is_offered_later() {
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
    // A fake Claude Code sends an actual failed coding turn, with a long error. The
    // first voice turn has ten long attachment names, leaving too little note space.
    let tools = tempfile::tempdir().unwrap();
    let claude = tools.path().join("claude");
    std::fs::write(&claude, format!("#!/bin/sh\ncase \"$*\" in *--version*) echo '2.1.357 (Claude Code)'; exit;; 'agents --json') echo '[]'; exit;; esac\nwhile IFS= read -r line; do\n case \"$line\" in *'\"type\":\"user\"'*)\n echo '{{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"claude-opus-test\"}}'\n echo '{{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"result\":\"IMPORTANT_CODING_FAILURE {}\",\"modelUsage\":{{}}}}';; esac\ndone\n", "x".repeat(1300))).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = Covalent::with_env(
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
    app.model.push(Reply::call(
        "session_start",
        json!({"repo":"me/proj","name":"badturn","task":"Read README.md","backend":"claude-code"}),
    ));
    app.model.push(Reply::text("Started."));
    let chat = app.chat();
    app.say(&chat, "Start the approved coding session.");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
        if body["messages"].as_array().unwrap().iter().any(|m| {
            m["role"] == "notice"
                && m["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("IMPORTANT_CODING_FAILURE")
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "no failed coding notice: {body}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let attachments: Vec<String> = (0..10)
        .map(|i| app.upload(&chat, &format!("{}{i}.txt", "a".repeat(230)), b"x"))
        .collect();
    let request_count = app.model.requests().len();
    let (status, body) = app.api("POST", &format!("/api/chats/{chat}/messages"), json!({"request_id":"crowded","text":"What happened?","spoken":true,"attachments":attachments}));
    assert_eq!(status, 200, "{body}");
    app.settled(&chat);
    let first = app.model.requests()[request_count].to_string();
    assert!(
        !first.contains("IMPORTANT_CODING_FAILURE"),
        "notice must not fit the first request"
    );
    // An omitted notice must remain pending across a server restart.
    app.restart();
    app.say(&chat, "And now what happened?");
    let requests = app.model.requests();
    let next = requests.last().unwrap().to_string();
    assert!(
        next.contains("IMPORTANT_CODING_FAILURE"),
        "the omitted failure was never offered to the next request"
    );
    app.say(&chat, "What next?");
    let later = app.model.requests().last().unwrap().to_string();
    assert_eq!(
        later.matches("IMPORTANT_CODING_FAILURE").count(),
        1,
        "the offered notice must not be newly offered twice"
    );
}
