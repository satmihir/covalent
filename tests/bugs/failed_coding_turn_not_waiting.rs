use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn a_failed_coding_turn_is_not_reported_as_waiting() {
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

    app.model.push(Reply::call("session_start", json!({"repo":"me/proj", "name":"alpha", "task":"Read README", "model":"gpt-6-luna", "effort":"medium"})));
    let chat = app.chat();
    let started = app.say(&chat, "Start the approved coding task.");
    let id = started["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find_map(|a| a["session"].as_str())
        .expect("started session")
        .to_owned();
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });

    // Make the next turn fail as a provider can, after an earlier successful reply.
    app.model
        .push(Reply::Error(400, "provider unavailable".into()));
    let (status, body) = app.api(
        "POST",
        &format!("/api/coding-sessions/{id}/messages"),
        json!({"request_id":"followup", "text":"Do the next task"}),
    );
    assert_eq!(status, 200, "{body}");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let response = app
            .request("GET", &format!("/api/coding-sessions/{id}/events"))
            .send()
            .unwrap();
        let mut lines = BufReader::new(response).lines();
        let snapshot: Value = loop {
            let line = lines.next().unwrap().unwrap();
            if let Some(data) = line.strip_prefix("data: ") {
                break serde_json::from_str(data).unwrap();
            }
        };
        let view = &snapshot["view"];
        if view["state"] == "idle" && view["rows"].to_string().contains("Do the next task") {
            break;
        }
        assert!(Instant::now() < deadline, "turn did not finish: {snapshot}");
        std::thread::sleep(Duration::from_millis(30));
    }

    app.model.push(Reply::Calls(vec![
        ("session_status".into(), json!({"session":id})),
        ("session_list".into(), json!({})),
    ]));
    app.say(&chat, "Check status and list sessions.");
    let requests = app.model.requests();
    let outputs: Vec<Value> = requests
        .iter()
        .flat_map(|r| r["input"].as_array().into_iter().flatten())
        .filter(|v| v["type"] == "function_call_output")
        .filter_map(|v| serde_json::from_str::<Value>(v["output"].as_str()?).ok())
        .map(|v| v["data"].clone())
        .collect();
    let status = outputs
        .iter()
        .find(|v| v.get("failure").is_some())
        .expect("status tool result");
    assert_eq!(status["state"], "failed", "{status}");
    assert!(
        status["failure"]
            .as_str()
            .is_some_and(|f| f.contains("provider")),
        "{status}"
    );
    let list = outputs
        .iter()
        .find(|v| v["sessions"].is_array())
        .expect("list tool result");
    assert_eq!(list["sessions"][0]["state"], "failed", "{list}");
}
