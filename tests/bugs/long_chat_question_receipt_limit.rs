use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

#[test]
fn long_chat_can_answer_a_question_when_session_receipts_are_full() {
    let mut app = Covalent::start(vec![
        Reply::call("show_confirmation", json!({"prompt":"Would you like tea?"})),
        Reply::text("Would you like tea?\n\nReply Yes or No."),
        Reply::text("I recorded your answer."),
    ]);
    let chat = app.chat();
    // A long-lived opening retains at most 256 command receipts. Use idle
    // effort changes instead of hundreds of billable turns to fill 255 slots.
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    for n in 0..255 {
        let effort = if n % 2 == 0 { "low" } else { "medium" };
        let response = client
            .post(format!("{}/api/chats/{chat}/model", app.url))
            .bearer_auth(&app.token)
            .json(&json!({"model":"gpt-6-luna", "effort":effort}))
            .send()
            .unwrap();
        assert!(
            response.status().is_success(),
            "change {n}: {}",
            response.text().unwrap()
        );
    }
    let asked = app.say(&chat, "Ask whether I want tea.");
    let question = &asked["messages"][1]["widget"];
    assert_eq!(question["state"], "pending", "{asked}");
    let question_id = question["id"].as_str().unwrap();
    // This ordinary typed answer is the next command. The full old opening
    // must be replaced without treating the validated answer as rejected.
    let answer = json!({"request_id":"answer-tea", "text":"Yes"});
    let (status, body) = app.api(
        "POST",
        &format!("/api/chats/{chat}/messages"),
        answer.clone(),
    );
    assert_eq!(status, 200, "answer was rejected: {body}");
    let settled = app.settled(&chat);
    assert_eq!(
        settled["messages"][1]["widget"]["state"], "resolved",
        "{settled}"
    );
    assert_eq!(settled["messages"][1]["widget"]["id"], question_id);
    assert_eq!(
        settled["messages"][2]["confirmation_response"]["value"],
        "yes"
    );
    assert_eq!(settled["messages"][3]["text"], "I recorded your answer.");
    let requests = app.model.requests();
    assert_eq!(requests.len(), 3);
    let context = requests.last().unwrap().to_string();
    assert!(
        context.contains("Would you like tea?") && context.contains("yes"),
        "{context}"
    );
    let count = requests.len();
    let (status, retry) = app.api("POST", &format!("/api/chats/{chat}/messages"), answer);
    assert_eq!(status, 200, "{retry}");
    assert_eq!(retry["messages"], settled["messages"]);
    assert_eq!(app.model.requests().len(), count, "answer was sent twice");
    app.restart();
    let (status, reopened) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert_eq!(status, 200);
    assert_eq!(reopened["messages"][1]["widget"]["state"], "resolved");
    assert_eq!(reopened["messages"][3]["text"], "I recorded your answer.");
}
