use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[test]
fn interrupted_reply_keeps_published_file_activity() {
    let mut app = Covalent::start(vec![
        Reply::Calls(vec![
            (
                "write_file".into(),
                json!({"path":"hawk.md","content":"hawk\n"}),
            ),
            (
                "write_file".into(),
                json!({"path":"ibis.md","content":"ibis\n"}),
            ),
        ]),
        Reply::Hold("Now I will explain".into()),
    ]);
    let chat = app.chat();
    app.send(&chat, "Write both files and explain.");
    let deadline = Instant::now() + Duration::from_secs(20);
    let reply_id = loop {
        let (_, thread) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
        if let Some(reply) = thread["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "assistant" && m["status"] == "pending")
        {
            let id = reply["id"].as_str().unwrap();
            let rows = thread["previews"][id]["activity"].as_array();
            if rows.is_some_and(|rows| {
                ["hawk.md", "ibis.md"].iter().all(|name| {
                    rows.iter().any(|r| {
                        r["tool"] == "write_file" && r["target"] == *name && r["state"] == "done"
                    })
                })
            }) {
                assert_eq!(
                    reply["activity"],
                    json!([]),
                    "live activity belongs only in the preview: {thread}"
                );
                break id.to_owned();
            }
        }
        assert!(
            Instant::now() < deadline,
            "the pending reply never showed both writes: {thread}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    // restart() sends SIGKILL and reopens the same data folder; no terminal
    // model response has been sent, so the reply must be interrupted.
    app.restart();
    let (_, after) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    let reply = after["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == reply_id)
        .unwrap();
    assert_eq!(reply["status"], "interrupted", "{after}");
    let rows = reply["activity"].as_array().unwrap();
    for name in ["hawk.md", "ibis.md"] {
        assert_eq!(
            rows.iter()
                .filter(|r| r["tool"] == "write_file"
                    && r["target"] == name
                    && r["state"] == "done")
                .count(),
            1,
            "already-visible writes must survive the crash exactly once: {after}"
        );
        assert_eq!(
            app.request("GET", &format!("/api/chats/{chat}/files/{name}"))
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
    }
    app.restart();
    let (_, reopened) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert_eq!(reopened["messages"][1]["activity"], reply["activity"]);
}

#[test]
fn recovery_marks_unfinished_tool_activity_stopped() {
    // Scripted file tools finish too quickly to hold at the tool boundary. Seed
    // a working action in a genuinely pending reply, then simulate SIGKILL.
    let mut app = Covalent::start(vec![Reply::Hold("still working".into())]);
    let chat = app.chat();
    app.send(&chat, "Start work.");
    let thread = app.until(&chat, |thread| {
        thread["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["status"] == "pending")
    });
    let id = thread["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["status"] == "pending")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let db = rusqlite::Connection::open(app.data().join("covalent.db")).unwrap();
    let rows = json!([
        {"call_id":"finished","tool":"write_file","target":"done.txt","state":"done","operation":"create","error":null},
        {"call_id":"unfinished","tool":"read_file","target":"later.txt","state":"working","operation":null,"error":null}
    ]);
    db.execute(
        "UPDATE messages SET activity = ?2 WHERE id = ?1 AND status = 'pending'",
        rusqlite::params![id, rows.to_string()],
    )
    .unwrap();
    drop(db);
    app.restart();
    let (_, after) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    let reply = after["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .unwrap();
    assert_eq!(reply["status"], "interrupted");
    assert_eq!(reply["activity"][0]["state"], "done");
    assert_eq!(reply["activity"][1]["state"], "stopped");
    app.restart();
    let (_, after_again) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert_eq!(after_again["messages"][1]["activity"], reply["activity"]);
}
