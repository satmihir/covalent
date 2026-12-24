use crate::common::{Covalent, Reply};
use serde_json::json;
use std::path::Path;
use std::process::Command;

#[test]
fn new_session_uses_changed_remote_default_branch() {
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
    git(source.path(), &["init", "-b", "master"]);
    git(source.path(), &["config", "user.name", "Test"]);
    git(source.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(source.path().join("version"), "old").unwrap();
    git(source.path(), &["add", "version"]);
    git(source.path(), &["commit", "-m", "initial"]);

    // A clone already exists, as after an earlier coding session or repo_clone.
    let parent = app.data().join("repos/acme");
    std::fs::create_dir_all(&parent).unwrap();
    git(
        &parent,
        &["clone", source.path().to_str().unwrap(), "project"],
    );
    git(source.path(), &["checkout", "-b", "develop"]);
    std::fs::write(source.path().join("version"), "new").unwrap();
    git(source.path(), &["add", "version"]);
    git(source.path(), &["commit", "-m", "new default"]);

    // The scripted model starts the same session a user approved in the chat.
    app.model.push(Reply::call("session_start", json!({
        "repo": "acme/project", "name": "inspect-default", "task": "Report the version without editing files.",
        "model": "gpt-6-luna", "effort": "medium"
    })));
    app.model.push(Reply::text("Started."));
    let chat = app.chat();
    let body = app.say(&chat, "Start the approved coding session.");
    let version = app
        .data()
        .join("worktrees/acme/project/inspect-default/version");
    assert!(version.exists(), "session was not started: {body}");
    assert_eq!(
        std::fs::read_to_string(version).unwrap(),
        "new",
        "the session must start from the current remote default branch"
    );
}
