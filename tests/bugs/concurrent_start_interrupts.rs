use crate::common::{Covalent, Reply};
use serde_json::Value;

#[test]
fn another_start_does_not_interrupt_a_live_reply() {
    let mut app = Covalent::start(vec![Reply::Hold("Still writing".into())]);
    let chat = app.chat();
    app.send(&chat, "Tell me a story.");
    app.until(&chat, |body| {
        body["messages"][1]["status"] == "pending" && !app.model.requests().is_empty()
    });

    // A second invocation may fail to bind the same port, but must not first
    // mistake the first server's in-flight reply for a crashed one.
    let port = app.url.rsplit(':').next().unwrap();
    let second = app
        .command(&[])
        .env("COVALENT_PORT", port)
        .output()
        .unwrap();
    assert!(!second.status.success());
    let (status, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert_eq!(status, 200);
    assert_eq!(body["messages"][1]["status"], "pending", "{body}");

    // Once the original really stops, recovery still marks the reply interrupted.
    app.restart();
    let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert_eq!(body["messages"][1]["status"], "interrupted", "{body}");
}
