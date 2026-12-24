use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Command;

#[test]
fn session_read_uses_decimal_string_cursors_and_rejects_bad_ones() {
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
    app.say(&chat, "Start the approved task.");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });

    // The session history has an initial user entry and an assistant reply. Compare
    // what the chat model receives for the same cursor as a number and as a string,
    // as well as omitted/null and invalid cursors.
    let cursors = [
        json!(1),
        json!("1"),
        Value::Null,
        json!(-1),
        json!("-1"),
        json!("abc"),
        json!(""),
        json!(true),
        json!(1.5),
        json!("18446744073709551616"),
    ];
    let mut calls = vec![("session_read".to_owned(), json!({"session":"alpha"}))];
    calls.extend(cursors.iter().map(|cursor| {
        (
            "session_read".to_owned(),
            json!({"session":"alpha", "before":cursor}),
        )
    }));
    app.model.push(Reply::Calls(calls));
    app.say(&chat, "Read the coding session history.");
    let requests = app.model.requests();
    let input = requests
        .iter()
        .rev()
        .find_map(|r| {
            let input = r["input"].as_array()?;
            (input
                .iter()
                .filter(|v| v["type"] == "function_call_output")
                .count()
                >= cursors.len() + 1)
                .then_some(input)
        })
        .expect("chat model received the tool results");
    let mut results = HashMap::new();
    for call in input
        .iter()
        .filter(|v| v["type"] == "function_call" && v["name"] == "session_read")
    {
        let id = call["call_id"].as_str().unwrap();
        let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        let output = input
            .iter()
            .find(|v| v["type"] == "function_call_output" && v["call_id"] == id)
            .unwrap();
        let result: Value = serde_json::from_str(output["output"].as_str().unwrap()).unwrap();
        results.insert(
            args.get("before")
                .cloned()
                .unwrap_or(json!("omitted"))
                .to_string(),
            result,
        );
    }
    let get = |v: Value| &results[&v.to_string()];
    let newest = get(json!("omitted"));
    let numeric = get(json!(1));
    let string = get(json!("1"));
    assert_eq!(numeric["ok"], true, "{numeric}");
    assert_eq!(string["ok"], true, "{string}");
    assert_eq!(
        numeric["data"]["history"],
        json!(["user: Read README"]),
        "{numeric}"
    );
    assert_eq!(
        string["data"]["history"], numeric["data"]["history"],
        "string cursor must select the same earlier entries: {string}"
    );
    assert!(
        newest["data"]["history"]
            .to_string()
            .contains("assistant: Done."),
        "{newest}"
    );
    assert_eq!(
        get(Value::Null)["data"]["history"],
        newest["data"]["history"]
    );
    for bad in [
        json!(-1),
        json!("-1"),
        json!("abc"),
        json!(""),
        json!(true),
        json!(1.5),
        json!("18446744073709551616"),
    ] {
        let result = get(bad);
        assert_eq!(
            result["ok"], false,
            "bad cursor must not return the newest page: {result}"
        );
        assert!(
            result["message"].as_str().is_some_and(|s| !s.is_empty()),
            "{result}"
        );
    }
}
