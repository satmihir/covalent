use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

#[test]
fn a_busy_chat_retains_queue_capacity_and_rejects_full_queue_cleanly() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let path = format!("/api/chats/{chat}/messages");
    app.say(&chat, "Remember the unique word: marigold.");
    // A long-lived opening retains 256 receipts. Rapid effort switches consume
    // the same receipt budget as completed messages, without hundreds of model calls.
    for n in 0..253 {
        if n == 238 {
            app.model.push(Reply::call(
                "show_confirmation",
                json!({"prompt":"Continue?"}),
            ));
            app.model.push(Reply::text("Continue?\n\nReply Yes or No."));
            let question = app.say(&chat, "Ask whether to continue.");
            assert_eq!(
                question["messages"].as_array().unwrap().last().unwrap()["widget"]["state"],
                "pending"
            );
        }
        let effort = if n % 2 == 0 { "low" } else { "high" };
        let (status, body) = app.api(
            "POST",
            &format!("/api/chats/{chat}/model"),
            json!({"model":"gpt-6-luna", "effort":effort}),
        );
        assert_eq!(status, 200, "effort switch {n}: {body}");
        if n == 238 {
            // The idle reopening must not dismiss the still-pending question.
            let (_, thread) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
            assert_eq!(
                thread["messages"].as_array().unwrap().last().unwrap()["widget"]["state"],
                "pending"
            );
        }
    }
    app.model
        .push(Reply::Hold("The reply is still being written.".into()));
    app.send(&chat, "Hold this reply.");
    app.until(&chat, |thread| {
        thread["previews"].as_object().unwrap().values().any(|p| {
            p["text"]
                .as_str()
                .unwrap_or("")
                .contains("still being written")
        })
    });
    // Reopening to regain capacity must carry the earlier model history.
    assert!(app
        .model
        .requests()
        .last()
        .unwrap()
        .to_string()
        .contains("marigold"));
    // Only one Run is live: the next message should be queued even though the old
    // opening would have no receipt slots left. It must not ask us to close a Session.
    let queued = json!({"request_id":"after-old-receipts", "text":"This can wait."});
    let (status, body) = app.api("POST", &path, queued);
    assert_eq!(status, 200, "a queue slot is available: {body}");
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "after-old-receipts"));
    assert_eq!(
        app.api("POST", &format!("/api/chats/{chat}/cancel"), json!({}))
            .0,
        200
    );
    app.settled(&chat);

    // A different chat actually fills all 16 live slots. A rejected message should
    // remain unsent and retryable, with its attachment and new personalization intact.
    let full = app.chat();
    let full_path = format!("/api/chats/{full}/messages");
    app.model.push(Reply::Hold("Waiting for the model.".into()));
    app.send(&full, "Keep this reply open.");
    app.until(&full, |thread| {
        thread["previews"].as_object().unwrap().values().any(|p| {
            p["text"]
                .as_str()
                .unwrap_or("")
                .contains("Waiting for the model")
        })
    });
    for n in 0..15 {
        let (status, body) = app.api(
            "POST",
            &full_path,
            json!({"request_id":format!("queued-{n}"), "text":format!("Waiting {n}")}),
        );
        assert_eq!(status, 200, "queue {n}: {body}");
    }
    let file = app.upload(&full, "note.txt", b"kept attachment");
    assert_eq!(
        app.api(
            "PUT",
            "/api/personalization",
            json!({"nickname":"Lilac", "instructions":"", "occupation":"", "about":""})
        )
        .0,
        200
    );
    let retry = json!({"request_id":"retry-after-capacity", "text":"Remember this file.", "attachments":[file]});
    let (status, error) = app.api("POST", &full_path, retry.clone());
    assert_eq!(status, 409, "{error}");
    let message = error["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("wait") && message.contains("stop") && message.contains("send"),
        "{error}"
    );
    let (_, thread) = app.api("GET", &format!("/api/chats/{full}"), Value::Null);
    assert!(!thread["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "retry-after-capacity"));
    assert_eq!(
        app.request("GET", &format!("/api/chats/{full}/files/note.txt"))
            .send()
            .unwrap()
            .text()
            .unwrap(),
        "kept attachment"
    );
    assert_eq!(
        app.api("POST", &format!("/api/chats/{full}/cancel"), json!({}))
            .0,
        200
    );
    app.settled(&full);
    let (status, body) = app.api("POST", &full_path, retry);
    assert_eq!(status, 200, "same request must work after stopping: {body}");
    app.settled(&full);
    let requests = app.model.requests();
    let final_request = requests.last().unwrap().to_string();
    assert!(
        final_request.contains("Lilac") && final_request.contains("note.txt"),
        "{final_request}"
    );
}
