use crate::common::{Covalent, Reply};
use serde_json::json;
use std::process::Command;

#[test]
fn a_missing_or_blank_followup_does_not_start_a_coding_turn() {
    let app = Covalent::start(vec![]);
    let repo = app.data().join("repos/me/proj");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let result = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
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

    let chat = app.chat();
    app.model.push(Reply::call("session_start", json!({"repo":"me/proj", "name":"alpha", "task":"Read README", "model":"gpt-6-luna", "effort":"medium"})));
    app.say(&chat, "Start the approved coding task.");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });

    // A weak chat model can omit the instruction or emit whitespace. Neither is a
    // follow-up: returning success would send only Covalent's standing work/commit note.
    for args in [
        json!({"session":"alpha"}),
        json!({"session":"alpha", "message":"  \n  "}),
    ] {
        app.model.push(Reply::call("session_send", args));
        let body = app.say(&chat, "Send my follow-up to the coding session.");
        let reply = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m["role"] == "assistant")
            .unwrap();
        let action = &reply["activity"][0];
        assert_eq!(action["tool"], "session_send", "{reply}");
        assert_eq!(action["state"], "failed", "{reply}");
        assert!(
            action["error"].as_str().is_some_and(|s| !s.is_empty()),
            "{reply}"
        );
        assert!(action["session"].is_null(), "{reply}");
    }

    // An actual instruction still starts work and produces a second completion notice.
    app.model.push(Reply::call(
        "session_send",
        json!({"session":"alpha", "message":"Summarize the result."}),
    ));
    let body = app.say(&chat, "Ask it to summarize.");
    let reply = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(reply["activity"][0]["state"], "done", "{reply}");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "notice")
            .count()
            == 2
    });
}
