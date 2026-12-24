use crate::common::{Covalent, Reply};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[test]
fn an_empty_repository_can_be_used_after_its_first_commit() {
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
    let fixture = tempfile::tempdir().unwrap();
    let remote = fixture.path().join("remote");
    let bin = fixture.path().join("bin");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    git(&remote, &["init", "-b", "main"]);
    git(&remote, &["config", "user.name", "Tester"]);
    git(&remote, &["config", "user.email", "tester@example.com"]);
    let gh = bin.join("gh");
    std::fs::write(&gh, "#!/bin/sh\nif [ \"$1 $2\" = 'repo clone' ]; then exec git clone \"$TEST_REMOTE\" \"$4\"; fi\necho '[]'\n").unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let app = Covalent::with_env(
        vec![],
        &[("PATH", &path), ("TEST_REMOTE", remote.to_str().unwrap())],
    );
    let chat = app.chat();

    // Git permits cloning an empty remote, but it cannot yet resolve origin/HEAD.
    app.model
        .push(Reply::call("repo_clone", json!({"repo":"me/empty"})));
    let first = app.say(&chat, "Clone my empty repository.");
    let action = first["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap()["activity"][0]
        .clone();
    assert_eq!(action["state"], "failed", "{first}");
    assert!(app.data().join("repos/me/empty/.git").exists());
    // Preserve existing local material; recovery must not delete the clone.
    std::fs::write(app.data().join("repos/me/empty/local-note"), "keep").unwrap();

    std::fs::write(remote.join("README.md"), "first commit\n").unwrap();
    git(&remote, &["add", "README.md"]);
    git(&remote, &["commit", "-m", "first commit"]);
    app.model
        .push(Reply::call("repo_clone", json!({"repo":"me/empty"})));
    let second = app.say(
        &chat,
        "The repository now has its first commit; retry the clone.",
    );
    let action = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap()["activity"][0]
        .clone();
    assert_eq!(action["state"], "done", "retry failed: {second}");
    assert_eq!(
        std::fs::read_to_string(app.data().join("repos/me/empty/local-note")).unwrap(),
        "keep"
    );

    app.model.push(Reply::call("session_start", json!({"repo":"me/empty", "name":"first-task", "task":"Read README.md", "model":"gpt-6-luna", "effort":"medium"})));
    let started = app.say(&chat, "Start the approved session now.");
    let file = app.data().join("worktrees/me/empty/first-task/README.md");
    assert!(file.exists(), "session did not start: {started}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "first commit\n");
}
