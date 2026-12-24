use crate::common::{Covalent, Reply};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn canceling_while_cloning_does_not_start_session_and_name_can_be_reused() {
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
    let fixture = tempfile::tempdir_in("/tmp").unwrap();
    let source = fixture.path().join("source");
    let bin = fixture.path().join("bin");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    git(&source, &["init", "-b", "main"]);
    git(&source, &["config", "user.name", "Test"]);
    git(&source, &["config", "user.email", "test@example.com"]);
    std::fs::write(source.join("file"), "content").unwrap();
    git(&source, &["add", "file"]);
    git(&source, &["commit", "-m", "initial"]);

    // Pause gh before cloning so cancellation occurs while session_start is in flight.
    let gh = bin.join("gh");
    std::fs::write(&gh, "#!/bin/sh\nif [ \"$1 $2\" = 'repo clone' ]; then\n  touch \"$TEST_STARTED\"\n  while [ ! -e \"$TEST_RELEASE\" ]; do sleep .02; done\n  exec git clone \"$TEST_SOURCE\" \"$4\"\nfi\nexit 1\n").unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let started = fixture.path().join("started");
    let release = fixture.path().join("release");
    let app = Covalent::with_env(
        vec![],
        &[
            ("PATH", &path),
            ("TEST_STARTED", started.to_str().unwrap()),
            ("TEST_RELEASE", release.to_str().unwrap()),
            ("TEST_SOURCE", source.to_str().unwrap()),
        ],
    );
    let start = || {
        Reply::call(
            "session_start",
            json!({"repo":"acme/project", "name":"delayed",
        "task":"Read file without making changes.", "model":"gpt-6-luna", "effort":"medium"}),
        )
    };
    app.model.push(start());
    let chat = app.chat();
    app.send(&chat, "Start the approved coding session.");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !started.exists() {
        assert!(Instant::now() < deadline, "clone was not reached");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (status, _) = app.api("POST", &format!("/api/chats/{chat}/cancel"), json!({}));
    assert_eq!(status, 200);
    std::fs::write(&release, "go").unwrap();
    let canceled = app.settled(&chat);
    assert_eq!(canceled["messages"][1]["status"], "cancelled", "{canceled}");
    let worktree = app.data().join("worktrees/acme/project/delayed");
    assert!(!worktree.exists(), "canceled start left a session worktree");
    let clone = app.data().join("repos/acme/project");
    let branch = Command::new("git")
        .current_dir(&clone)
        .args(["show-ref", "--verify", "--quiet", "refs/heads/delayed"])
        .status()
        .unwrap();
    assert!(!branch.success(), "canceled start left its branch");

    // A fresh request with the same session name must succeed.
    app.model.push(start());
    app.model.push(Reply::text("Started."));
    let retried = app.say(&chat, "Start the approved session again.");
    assert!(
        worktree.join("file").exists(),
        "retry could not start: {retried}"
    );
}
