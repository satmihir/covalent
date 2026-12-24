use crate::common::{Covalent, Reply};
use serde_json::json;
use std::process::Command;

#[test]
fn moved_workspace_does_not_accept_new_coding_work() {
    let app = Covalent::start(vec![]);
    let repo = app.data().join("repos/me/proj");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    std::fs::write(repo.join("README.md"), "original").unwrap();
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
    let started = app.say(&chat, "Start the approved session.");
    let id = started["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find_map(|a| a["session"].as_str())
        .expect("session started")
        .to_owned();
    app.until(&chat, |b| {
        b["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });

    // The owner moves the worktree after the first turn. A follow-up from a
    // different chat must not be accepted as work in the missing folder.
    let path = app.data().join("worktrees/me/proj/alpha");
    let moved = app.data().join("worktrees/me/proj/moved");
    std::fs::rename(&path, &moved).unwrap();
    let other = app.chat();
    app.model.push(Reply::call(
        "session_send",
        json!({"session":id, "message":"Read README again."}),
    ));
    let body = app.say(&other, "Send the approved follow-up.");
    let reply = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(
        reply["activity"][0]["state"], "failed",
        "work was accepted in a missing workspace: {reply}"
    );
    assert!(
        reply["activity"][0]["error"]
            .as_str()
            .is_some_and(|e| e.contains("workspace")),
        "{reply}"
    );
    let (status, result) = app.api(
        "POST",
        &format!("/api/coding-sessions/{id}/messages"),
        json!({"request_id":"missing", "text":"Read README again."}),
    );
    assert_ne!(
        status, 200,
        "live view also accepted the missing workspace: {result}"
    );

    // Restoring the same worktree makes the existing session usable again.
    std::fs::rename(&moved, &path).unwrap();
    app.model.push(Reply::call(
        "session_send",
        json!({"session":id, "message":"Read README again."}),
    ));
    let body = app.say(&other, "Send the follow-up now.");
    let reply = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(
        reply["activity"][0]["state"], "done",
        "restored worktree was refused: {reply}"
    );
}
