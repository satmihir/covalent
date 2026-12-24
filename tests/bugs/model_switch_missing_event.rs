use crate::common::Covalent;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Duration;

#[test]
fn model_change_notifies_other_connected_clients_to_refresh() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    // Two already-open devices subscribe before the third changes settings.
    let subscribe = || {
        client
            .get(format!("{}/api/events", app.url))
            .bearer_auth(&app.token)
            .send()
            .unwrap()
    };
    let mut first = BufReader::new(subscribe());
    let mut second = BufReader::new(subscribe());
    let (status, body) = app.api(
        "POST",
        &format!("/api/chats/{chat}/model"),
        json!({"model":"gpt-6-luna", "effort":"low"}),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["chat"]["effort"], "low");
    for stream in [&mut first, &mut second] {
        let mut line = String::new();
        stream
            .read_line(&mut line)
            .expect("connected device must receive a settings invalidation");
        let event: Value =
            serde_json::from_str(line.trim().strip_prefix("data: ").expect("SSE data event"))
                .unwrap();
        assert_eq!(
            event["chat_id"], chat,
            "the notification identifies the changed chat"
        );
        let (status, snapshot) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
        assert_eq!(status, 200);
        assert_eq!(
            snapshot["chat"]["effort"], "low",
            "refresh shows the new setting"
        );
    }
}
