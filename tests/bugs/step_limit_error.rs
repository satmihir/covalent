use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn exhausted_reply_explains_why_it_stopped_and_why_the_last_tool_did_not_run() {
    // The model uses one file tool per request until the reply's 30-request budget runs out.
    let replies = (0..30)
        .map(|i| {
            Reply::call(
                "write_file",
                json!({"path": format!("item{i}.txt"), "content": "hello"}),
            )
        })
        .collect();
    let app = Covalent::start(replies);
    let chat = app.chat();
    let thread = app.say(&chat, "Create many files.");
    let reply = &thread["messages"][1];
    assert_eq!(reply["status"], "failed", "{reply}");
    let reason = reply["reason"].as_str().unwrap();
    assert!(
        reason.contains("limit") && reason.contains("model"),
        "{reason}"
    );
    let activity = reply["activity"].as_array().unwrap();
    let last = activity.last().unwrap();
    assert_eq!(last["state"], "failed", "{last}");
    let error = last["error"].as_str().unwrap();
    assert!(
        error.contains("limit") && error.contains("not run"),
        "{error}"
    );
    let first = &activity[0];
    assert_eq!(first["state"], "done");
    assert_eq!(
        app.request("GET", &format!("/api/chats/{chat}/files/item0.txt"))
            .send()
            .unwrap()
            .text()
            .unwrap(),
        "hello"
    );
}
