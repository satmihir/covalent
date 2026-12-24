use crate::common::{Covalent, Reply};
use serde_json::json;
use std::path::Path;
use std::process::Command;

#[test]
fn remote_branch_name_cannot_start_a_different_local_branch() {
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
    std::fs::write(source.path().join("common.txt"), "base").unwrap();
    git(source.path(), &["add", "common.txt"]);
    git(source.path(), &["commit", "-m", "initial"]);
    let parent = app.data().join("repos/me");
    std::fs::create_dir_all(&parent).unwrap();
    git(
        &parent,
        &["clone", source.path().to_str().unwrap(), "project"],
    );
    // Another machine creates a branch after Covalent cloned the repository.
    git(source.path(), &["checkout", "-b", "existing"]);
    std::fs::write(source.path().join("remote-work.txt"), "previous work").unwrap();
    git(source.path(), &["add", "remote-work.txt"]);
    git(source.path(), &["commit", "-m", "previous work"]);
    git(source.path(), &["checkout", "main"]);

    let start = || {
        Reply::call(
            "session_start",
            json!({"repo":"me/project", "name":"existing",
        "task":"Inspect the repository.", "model":"gpt-6-luna", "effort":"medium"}),
        )
    };
    app.model.push(start());
    app.model.push(Reply::text("Done."));
    let chat = app.chat();
    let body = app.say(&chat, "Start the approved session.");
    let worktree = app.data().join("worktrees/me/project/existing");
    // A start must not silently make a different branch of the same name from
    // main: that worktree would lack remote-work.txt and could not push safely.
    assert!(
        !worktree.exists(),
        "session started without the remote branch's previous work: {body}"
    );
    let action = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find(|a| a["tool"] == "session_start")
        .expect("missing session_start action");
    assert_eq!(action["state"], "failed", "{body}");
    let error = action["error"].as_str().unwrap();
    assert!(
        error.contains("remote branch") && error.contains("another"),
        "{error}"
    );
    let clone = parent.join("project");
    let local = Command::new("git")
        .current_dir(&clone)
        .args(["show-ref", "--verify", "--quiet", "refs/heads/existing"])
        .status()
        .unwrap();
    assert!(!local.success(), "failed start left a local branch");

    // Once the remote branch is deleted, the same name is available for a genuinely new
    // branch, which its stale tracking ref must not make look pushed. Another session's
    // merged and deleted branch keeps its tracking ref: it is how that work is known to be pushed.
    git(source.path(), &["branch", "merged"]);
    git(&clone, &["fetch", "origin"]);
    git(source.path(), &["branch", "-D", "existing", "merged"]);
    app.model.push(start());
    app.model.push(Reply::text("Started."));
    let retried = app.say(
        &chat,
        "Start the approved session now that the old branch is deleted.",
    );
    assert!(
        worktree.join("common.txt").exists(),
        "deleted remote branch still blocked the name: {retried}"
    );
    assert!(!worktree.join("remote-work.txt").exists());
    let tracked = |name: &str| {
        Command::new("git")
            .current_dir(&clone)
            .args(["show-ref", "--verify", "--quiet"])
            .arg(format!("refs/remotes/origin/{name}"))
            .status()
            .unwrap()
            .success()
    };
    assert!(!tracked("existing"), "the new branch looks pushed");
    assert!(
        tracked("merged"),
        "a merged session's branch looks unpushed"
    );
}
