use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

#[test]
fn detached_session_does_not_claim_its_head_is_pushed() {
    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let app = Covalent::start(vec![]);
    let source = tempfile::tempdir().unwrap();
    git(source.path(), &["init", "-b", "main"]);
    git(source.path(), &["config", "user.name", "Test"]);
    git(source.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(source.path().join("version"), "original").unwrap();
    git(source.path(), &["add", "version"]);
    git(source.path(), &["commit", "-m", "initial"]);
    let parent = app.data().join("repos/acme");
    std::fs::create_dir_all(&parent).unwrap();
    git(
        &parent,
        &["clone", source.path().to_str().unwrap(), "project"],
    );

    app.model.push(Reply::call(
        "session_start",
        json!({
            "repo":"acme/project", "name":"inspect", "task":"Report the version without editing.",
            "model":"gpt-6-luna", "effort":"medium"
        }),
    ));
    app.model.push(Reply::text("Started."));
    let chat = app.chat();
    let started = app.say(&chat, "Start the approved session.");
    let worktree = app.data().join("worktrees/acme/project/inspect");
    assert!(worktree.exists(), "session did not start: {started}");
    git(&worktree, &["config", "user.name", "Test"]);
    git(&worktree, &["config", "user.email", "test@example.com"]);
    git(&worktree, &["checkout", "--detach"]);
    std::fs::write(worktree.join("version"), "changed").unwrap();
    git(&worktree, &["add", "version"]);
    git(&worktree, &["commit", "-m", "local"]);

    app.model
        .push(Reply::call("session_status", json!({"session":"inspect"})));
    app.model.push(Reply::text("Checked."));
    app.say(&chat, "What is the git status?");
    // Inspect the actual session_status result sent to the chat model, rather
    // than trusting its scripted final words.
    let requests = app.model.requests();
    let input = requests.last().unwrap()["input"].as_array().unwrap();
    let output = input
        .iter()
        .rev()
        .find(|item| item["type"] == "function_call_output")
        .unwrap();
    let result: Value = serde_json::from_str(output["output"].as_str().unwrap()).unwrap();
    assert_eq!(result["ok"], true, "{result}");
    let facts = &result["data"]["git"];
    assert_eq!(facts["commits_ahead_of_default_branch"], 1, "{facts}");
    assert_eq!(facts["uncommitted_files"], 0, "{facts}");
    for key in ["branch", "pushed", "commits_not_pushed", "pull_request"] {
        assert_eq!(facts.get(key), Some(&Value::Null), "{facts}");
    }
}
