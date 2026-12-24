use crate::common::{Covalent, Reply};
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};

#[test]
fn coding_session_can_clone_and_start_with_relative_data_directory() {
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
    // A local repository and a fake gh stand in for GitHub without network access.
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-b", "main"]);
    git(remote.path(), &["config", "user.name", "Test"]);
    git(remote.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(remote.path().join("README.md"), "Version one\n").unwrap();
    git(remote.path(), &["add", "README.md"]);
    git(remote.path(), &["commit", "-m", "initial"]);
    let bin = tempfile::tempdir().unwrap();
    let gh = bin.path().join("gh");
    std::fs::write(&gh, format!("#!/bin/sh\nif [ \"$1 $2\" = 'repo clone' ]; then exec git clone --quiet '{}' \"$4\"; fi\nexit 1\n", remote.path().display())).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    let app = Covalent::with_env(vec![], &[("COVALENT_DATA_DIR", "data"), ("PATH", &path)]);
    app.model.push(Reply::call("session_start", json!({
        "repo": "me/project", "name": "alpha", "task": "Read README.md and report its contents.",
        "model": "gpt-6-luna", "effort": "medium"
    })));
    app.model.push(Reply::text("Started."));
    let chat = app.chat();
    let body = app.say(&chat, "Start the approved coding session.");
    // The session must actually exist at the data directory, not in a clone-relative
    // nested directory. Before the fix, the tool fails instead of starting it.
    let readme = app.data().join("worktrees/me/project/alpha/README.md");
    assert!(readme.exists(), "coding session did not start: {body}");
    assert_eq!(std::fs::read_to_string(readme).unwrap(), "Version one\n");
}
