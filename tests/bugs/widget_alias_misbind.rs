use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn visible_labels_that_alias_other_ids_do_not_silently_choose_them() {
    let color = json!({"spoken":"Choose a color", "components":[{
        "type":"single_choice", "id":"color", "label":"Color", "options":[
            {"value":"red", "label":"Blue"}, {"value":"blue", "label":"Red"}
        ]
    }]});
    let place = json!({"spoken":"Where?", "components":[
        {"type":"text_input", "id":"city", "label":"Country"},
        {"type":"text_input", "id":"country", "label":"City"}
    ]});
    let mut app = Covalent::start(vec![
        Reply::call("show_widget", color),
        Reply::text("Which color?"),
        Reply::text("Noted."),
        Reply::call("show_widget", place),
        Reply::text("Where?"),
        Reply::call(
            "show_widget",
            json!({"spoken":"Which plan?", "components":[{
                "type":"single_choice", "id":"plan", "label":"Plan", "options":[
                    {"value":"second", "label":"Economy"}, {"value":"first", "label":"Premium"}
                ]
            }]}),
        ),
        Reply::text("Which plan?"),
        Reply::call(
            "show_widget",
            json!({"spoken":"How many people?", "components":[{
                "type":"single_choice", "id":"count", "label":"People", "options":[
                    {"value":"two", "label":"2"}, {"value":"three", "label":"3"},
                    {"value":"four", "label":"4"}
                ]
            }]}),
        ),
        Reply::text("How many people?"),
        Reply::text("Noted."),
    ]);
    let chat = app.chat();
    let body = app.say(&chat, "Ask me a color");
    let widget = &body["messages"][1]["widget"];
    let id = widget["id"].as_str().unwrap();
    let path = format!("/api/chats/{chat}/messages");

    // The word Red is both the visible label of the second option and the
    // internal value of the first. Never record it as the first (Blue).
    let (status, response) = app.api(
        "POST",
        &path,
        json!({"request_id":"typed", "text":"Red", "confirmation_id":id}),
    );
    assert_eq!(
        status, 400,
        "conflicting label/value must not bind: {response}"
    );
    let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), json!(null));
    assert_eq!(body["messages"][1]["widget"]["state"], "pending");

    // A captured voice answer has the same ambiguity. It must lead to a fresh
    // clarification, not a model guess or a durable answer selecting Blue.
    let before = app.model.requests().len();
    let (status, _) = app.api(
        "POST",
        &path,
        json!({"request_id":"spoken", "text":"Red", "spoken":true, "confirmation_id":id}),
    );
    assert_eq!(status, 200);
    let body = app.settled(&chat);
    assert_eq!(body["messages"][1]["widget"]["state"], "stale", "{body}");
    let clarification = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["widget"]["state"] == "pending")
        .expect("fresh question");
    let next = clarification["widget"]["id"].as_str().unwrap();
    assert_eq!(
        app.model.requests().len(),
        before,
        "known ambiguity needs no model guess"
    );
    let (status, response) = app.api(
        "POST",
        &path,
        json!({"request_id":"position", "text":"second", "confirmation_id":next}),
    );
    assert_eq!(status, 200, "{response}");
    let body = app.settled(&chat);
    let resolved = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["widget"]["id"] == next)
        .unwrap();
    assert_eq!(
        resolved["widget"]["response"]["value"],
        json!({"color":"blue"})
    );
    app.restart();
    let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), json!(null));
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["widget"]["response"]["value"] == json!({"color":"blue"})));

    // Field names can collide with other fields' IDs too. The displayed labels
    // must not be interpreted in reverse by giving IDs hidden priority.
    let second = app.chat();
    let body = app.say(&second, "Ask my location");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let (status, response) = app.api("POST", &format!("/api/chats/{second}/messages"),
        json!({"request_id":"location", "text":"Country: France; City: Paris", "confirmation_id":id}));
    assert_eq!(
        status, 400,
        "conflicting field aliases must not bind: {response}"
    );

    // 'First' is also an ordinal for Economy, not only Premium's value.
    let third = app.chat();
    let body = app.say(&third, "Ask my plan");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let (status, response) = app.api(
        "POST",
        &format!("/api/chats/{third}/messages"),
        json!({"request_id":"ordinal", "text":"first", "confirmation_id":id}),
    );
    assert_eq!(status, 400, "conflicting ordinal must not bind: {response}");

    // A visible numeric label wins over a different ordinal position: 2 is
    // the first label, not an instruction to select the second label, 3.
    // Values use alphabetic IDs as required by the widget schema.
    let fourth = app.chat();
    let body = app.say(&fourth, "Ask how many people");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let (status, response) = app.api(
        "POST",
        &format!("/api/chats/{fourth}/messages"),
        json!({"request_id":"count", "text":"2", "confirmation_id":id}),
    );
    assert_eq!(status, 200, "numeric label should bind: {response}");
    let body = app.settled(&fourth);
    assert_eq!(
        body["messages"][1]["widget"]["response"]["value"],
        json!({"count":"two"})
    );
}
