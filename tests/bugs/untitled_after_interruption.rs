use crate::common::{Covalent, Reply};
use serde_json::Value;
use std::time::{Duration, Instant};

#[test]
fn a_lost_title_is_retried_from_the_first_message() {
    let mut app = Covalent::start(vec![Reply::Hold("Working".into()), Reply::text("Done")]);
    app.model.hold_titles(true);
    let chat = app.chat();
    app.send(&chat, "Plan a trip to Kyoto.");
    let wait = |condition: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < end, "timed out waiting for title");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&|| !app.model.title_requests().is_empty() && !app.model.requests().is_empty());
    app.restart();
    let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert!(body["chat"]["title"].is_null(), "{body}");
    assert_eq!(body["messages"][1]["status"], "interrupted");

    app.say(&chat, "What should I pack?");
    wait(&|| app.model.title_requests().len() == 2);
    // Another accepted turn while the retry is in flight must not start another title.
    app.say(&chat, "What about the weather?");
    app.model.hold_titles(false);
    wait(&|| {
        let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
        body["chat"]["title"] == "A title"
    });
    let requests = app.model.title_requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[1]["input"]
        .to_string()
        .contains("Plan a trip to Kyoto."));
    assert!(!requests[1]["input"]
        .to_string()
        .contains("What should I pack?"));
}
