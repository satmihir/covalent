use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[test]
fn only_attachable_sessions_receive_live_view_links() {
    let mut app = Covalent::start(vec![]);
    // Create an ordinary terminal re:agent session. The session is later adopted by
    // Covalent, but its original workspace remains outside Covalent's worktrees.
    let terminal = app.home().join("terminal-project");
    std::fs::create_dir_all(&terminal).unwrap();
    fn run_terminal(app: &Covalent, folder: &Path) {
        let mut child = app
            .command(&[
                "reagent",
                "chat",
                "--model",
                "gpt-6-luna",
                "--workspace",
                folder.to_str().unwrap(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"Remember the word teapot.\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "terminal session: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    run_terminal(&app, &terminal);
    let chat = app.chat();
    app.model.push(Reply::call(
        "session_send",
        json!({"session":"terminal-project", "message":"What was the word?"}),
    ));
    let body = app.say(&chat, "Ask the terminal session for the word.");
    let terminal_action = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find(|a| a["tool"] == "session_send")
        .unwrap();
    assert_eq!(terminal_action["state"], "done", "{body}");
    assert!(
        terminal_action["session"].is_null(),
        "a terminal session is not viewable: {terminal_action}"
    );
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });
    app.restart();
    let (_, reloaded) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    let action = reloaded["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find(|a| a["tool"] == "session_send")
        .unwrap();
    assert!(
        action["session"].is_null(),
        "reload must not restore a broken link: {action}"
    );

    // A Covalent-created session is still linkable both at start and on follow-up.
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
    git(&["config", "user.name", "Tester"]);
    git(&["config", "user.email", "tester@example.com"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-m", "initial"]);
    git(&["remote", "add", "origin", repo.to_str().unwrap()]);
    git(&["fetch", "origin"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    app.model.push(Reply::call("session_start", json!({"repo":"me/proj", "name":"owned", "task":"Read README", "model":"gpt-6-luna", "effort":"medium"})));
    let started = app.say(&chat, "Start my approved session.");
    let created = started["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find(|a| a["tool"] == "session_start")
        .unwrap()["session"]
        .as_str()
        .expect("Covalent-started session link")
        .to_owned();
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
        "session_send",
        json!({"session":"owned", "message":"Continue."}),
    ));
    let sent = app.say(&chat, "Continue the owned session.");
    let send_action = sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .filter(|a| a["tool"] == "session_send")
        .last()
        .unwrap();
    assert_eq!(send_action["session"], created, "{send_action}");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "notice")
            .count()
            >= 3
    });

    // A saved session in Covalent's worktree area that reactor must adopt obeys the
    // same attachable rule, rather than being classified by whether reach adopted it.
    let adopted = app.data().join("worktrees/me/proj/adopted");
    std::fs::create_dir_all(&adopted).unwrap();
    run_terminal(&app, &adopted);
    app.model.push(Reply::call(
        "session_send",
        json!({"session":"adopted", "message":"Continue."}),
    ));
    let sent = app.say(&chat, "Continue the adopted session.");
    let action = sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .filter(|a| a["tool"] == "session_send")
        .last()
        .unwrap();
    let id = action["session"]
        .as_str()
        .expect("attachable adopted session link");
    let response = app
        .request("GET", &format!("/api/coding-sessions/{id}/events"))
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 200, "adopted link must open");
}
