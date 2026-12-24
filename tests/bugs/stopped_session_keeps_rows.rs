use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn stopping_a_long_session_keeps_the_visible_live_transcript() {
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
    fn snapshot(app: &Covalent, id: &str) -> Value {
        let path = format!("/api/coding-sessions/{id}/events");
        let response = app.request("GET", &path).send().unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let mut input = BufReader::new(response);
        loop {
            let mut line = String::new();
            assert!(
                input.read_line(&mut line).unwrap() > 0,
                "stream ended before snapshot"
            );
            if let Some(data) = line.strip_prefix("data: ") {
                let event: Value = serde_json::from_str(data).unwrap();
                if event["type"] == "snapshot" {
                    return event["view"].clone();
                }
            }
        }
    }
    fn wait_for(app: &Covalent, id: &str, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let view = snapshot(app, id);
            if condition(&view) {
                return view;
            }
            assert!(
                Instant::now() < deadline,
                "view did not reach expected state: {view}"
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    let app = Covalent::start(vec![]);
    let source = tempfile::tempdir().unwrap();
    git(source.path(), &["init", "-b", "main"]);
    git(source.path(), &["config", "user.name", "Test"]);
    git(source.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(source.path().join("file"), "original").unwrap();
    git(source.path(), &["add", "file"]);
    git(source.path(), &["commit", "-m", "initial"]);
    let parent = app.data().join("repos/acme");
    std::fs::create_dir_all(&parent).unwrap();
    git(
        &parent,
        &["clone", source.path().to_str().unwrap(), "project"],
    );
    app.model.push(Reply::call(
        "session_start",
        json!({"repo":"acme/project", "name":"observe",
        "task":"Report the file.", "model":"gpt-6-luna", "effort":"medium"}),
    ));
    app.model.push(Reply::text("Started."));
    let chat = app.chat();
    let started = app.say(&chat, "Start the approved session.");
    let id = started["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find_map(|a| a["session"].as_str())
        .expect("session_start did not succeed")
        .to_owned();
    wait_for(&app, &id, |v| v["live"] == true && v["state"] == "idle");

    // More than 100 saved entries but fewer than the live view's 200-row limit.
    for i in 0..52 {
        let message = format!("Status item {i:02}");
        let (status, result) = app.api(
            "POST",
            &format!("/api/coding-sessions/{id}/messages"),
            json!({"request_id": format!("msg-{i}"), "text": message}),
        );
        assert_eq!(status, 200, "{result}");
        wait_for(&app, &id, |v| {
            v["state"] == "idle"
                && v["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["text"] == message)
        });
    }
    let live = snapshot(&app, &id);
    assert!(live["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["text"] == "Status item 00"));
    app.model.push(Reply::Hold("Waiting".into()));
    let (status, result) = app.api(
        "POST",
        &format!("/api/coding-sessions/{id}/messages"),
        json!({"request_id":"hold", "text":"Wait for my next instruction."}),
    );
    assert_eq!(status, 200, "{result}");
    wait_for(&app, &id, |v| v["state"] == "working");
    app.model
        .push(Reply::call("session_stop", json!({"session": id})));
    app.model.push(Reply::text("Stopped."));
    app.say(&chat, "Stop the approved session.");
    let saved = wait_for(&app, &id, |v| v["live"] == false);
    assert!(
        saved["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["text"] == "Status item 00"),
        "a recently visible message vanished when the process stopped: {saved}"
    );
}
