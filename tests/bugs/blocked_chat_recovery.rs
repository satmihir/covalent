use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn a_chat_continues_after_a_reply_exhausts_its_request_budget() {
    // 30 requests with one tool call each reach the per-reply model request limit.
    // The next model reply is the summary, followed by the answer to the new turn.
    for restart in [false, true] {
        let mut replies: Vec<_> = (0..30)
            .map(|i| {
                Reply::call(
                    "write_file",
                    json!({
                        "path": format!("item{i}.txt"), "content": "kept"
                    }),
                )
            })
            .collect();
        replies.push(Reply::text(
            "Summary: the user wants a series of files. SUMMARY-KEPT",
        ));
        replies.push(Reply::text("I can continue."));
        let mut app = Covalent::start(replies);
        let (status, _) = app.api("PUT", "/api/personalization", json!({"nickname":"Zephyr"}));
        assert_eq!(status, 200);
        let chat = app.chat();
        let failed = app.say(&chat, "Create many files.");
        assert_eq!(failed["messages"][1]["status"], "failed", "{failed}");
        if restart {
            app.restart();
        }
        let resumed = app.say(&chat, "Please continue.");
        assert_eq!(
            resumed["messages"][3]["text"], "I can continue.",
            "{resumed}"
        );
        assert_eq!(resumed["messages"][3]["status"], "complete");
        assert_eq!(resumed["messages"][0]["text"], "Create many files.");
        assert_eq!(resumed["messages"][1]["status"], "failed");
        assert_eq!(
            app.request("GET", &format!("/api/chats/{chat}/files/item0.txt"))
                .send()
                .unwrap()
                .text()
                .unwrap(),
            "kept"
        );
        let requests = app.model.requests();
        let continuation = requests.last().unwrap().to_string();
        assert!(continuation.contains("SUMMARY-KEPT"), "{continuation}");
        assert!(
            continuation.contains("Zephyr"),
            "personalization must be retold after summarizing: {continuation}"
        );
    }

    // A batch exceeding the 40-call budget also blocks the session. A malformed
    // provider stream does the same; neither should permanently strand the chat.
    for first in [
        Reply::Calls(
            (0..41)
                .map(|i| {
                    (
                        "write_file".into(),
                        json!({"path":format!("f{i}.txt"),"content":"x"}),
                    )
                })
                .collect(),
        ),
        Reply::Events(vec![
            json!({"type":"response.completed", "response":{"id":"bad", "status":"completed", "model":"gpt-6-luna", "output":[]}}),
        ]),
    ] {
        let app = Covalent::start(vec![
            first,
            Reply::text("Recovered summary."),
            Reply::text("Recovered reply."),
        ]);
        let chat = app.chat();
        let failed = app.say(&chat, "Do the task.");
        assert_eq!(failed["messages"][1]["status"], "failed", "{failed}");
        let resumed = app.say(&chat, "Continue.");
        assert_eq!(
            resumed["messages"][3]["text"], "Recovered reply.",
            "{resumed}"
        );
        assert!(app
            .model
            .requests()
            .last()
            .unwrap()
            .to_string()
            .contains("Recovered summary."));
        assert!(!app
            .model
            .requests()
            .last()
            .unwrap()
            .to_string()
            .contains("cleared their personalization"));
    }

    // Failure to summarize must leave the next message unrecorded and retryable.
    let calls = Reply::Calls(
        (0..41)
            .map(|i| {
                (
                    "write_file".into(),
                    json!({"path":format!("f{i}.txt"),"content":"x"}),
                )
            })
            .collect(),
    );
    let app = Covalent::start(vec![
        calls,
        Reply::Error(401, "invalid key".into()),
        Reply::text("Retry summary."),
        Reply::text("Retry succeeded."),
    ]);
    let chat = app.chat();
    assert_eq!(
        app.say(&chat, "Do the task.")["messages"][1]["status"],
        "failed"
    );
    let path = format!("/api/chats/{chat}/messages");
    let request = json!({"request_id":"retry-same", "text":"Continue."});
    let (status, error) = app.api("POST", &path, request.clone());
    assert_ne!(status, 200, "{error}");
    let explanation = error["message"].as_str().unwrap();
    assert!(
        explanation.contains("could not be continued") && explanation.contains("try again"),
        "{explanation}"
    );
    let (_, snapshot) = app.api("GET", &format!("/api/chats/{chat}"), json!(null));
    assert_eq!(
        snapshot["messages"].as_array().unwrap().len(),
        2,
        "{snapshot}"
    );
    assert_eq!(app.api("POST", &path, request).0, 200);
    assert_eq!(
        app.settled(&chat)["messages"][3]["text"],
        "Retry succeeded."
    );
}
