use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn a_reused_request_id_must_not_acknowledge_a_different_message() {
    let mut app = Covalent::start(vec![Reply::text("I will remember the heron.")]);
    let chat = app.chat();
    let uri = format!("/api/chats/{chat}/messages");
    let original = json!({"request_id": "bird-message", "text": "My bird is a heron."});
    assert_eq!(app.api("POST", &uri, original.clone()).0, 200);
    app.settled(&chat);

    // A genuine retry succeeds, but a different message must not be reported as sent.
    assert_eq!(app.api("POST", &uri, original.clone()).0, 200);
    let changed = json!({"request_id": "bird-message", "text": "My bird is a penguin."});
    assert_eq!(app.api("POST", &uri, changed.clone()).0, 409);
    let name = app.upload(&chat, "bird.txt", b"penguin");
    let changed_file =
        json!({"request_id": "bird-message", "text": "My bird is a heron.", "attachments": [name]});
    assert_eq!(app.api("POST", &uri, changed_file).0, 409);

    app.restart();
    assert_eq!(app.api("POST", &uri, original).0, 200);
    assert_eq!(app.api("POST", &uri, changed).0, 409);
    let (_, thread) = app.api("GET", &format!("/api/chats/{chat}"), json!(null));
    assert_eq!(thread["messages"].as_array().unwrap().len(), 2);
    assert_eq!(thread["messages"][0]["text"], "My bird is a heron.");
    assert_eq!(app.model.requests().len(), 1);
}
