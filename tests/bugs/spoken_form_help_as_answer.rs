use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

#[test]
fn spoken_requests_for_help_do_not_become_free_text_answers() {
    let form = json!({"spoken":"What is your name?", "components":[
        {"type":"text_input", "id":"name", "label":"Name"}
    ]});
    let mut app = Covalent::start(vec![
        Reply::call("show_widget", form.clone()),
        Reply::text("What is your name?"),
        Reply::text(r#"{"type":"clarify","question":"What name should I use?"}"#),
        Reply::text("Thanks, Ada."),
    ]);
    let chat = app.chat();
    let body = app.say(&chat, "Ask my name.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let path = format!("/api/chats/{chat}/messages");
    let (status, response) = app.api("POST", &path, json!({
        "request_id":"help", "text":"Can you repeat the question?", "spoken":true, "confirmation_id":id
    }));
    assert_eq!(status, 200, "{response}");
    let body = app.settled(&chat);
    assert_eq!(body["messages"][1]["widget"]["state"], "stale", "{body}");
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["text"] == "Can you repeat the question?"));
    let pending = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["widget"]["state"] == "pending")
        .unwrap();
    let next = pending["widget"]["id"].as_str().unwrap();
    assert_ne!(next, id);

    // A short ordinary name remains an offline fast path after clarification.
    let before = app.model.requests().len();
    let (status, response) = app.api(
        "POST",
        &path,
        json!({
            "request_id":"name", "text":"Ada", "spoken":true, "confirmation_id":next
        }),
    );
    assert_eq!(status, 200, "{response}");
    let body = app.settled(&chat);
    assert_eq!(
        app.model.requests().len(),
        before + 1,
        "only the main reply should call the model"
    );
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["widget"]["response"]["value"] == json!({"name":"Ada"})));

    // If the interpreter is unavailable, keep the raw words and a pending form;
    // the user can still give a plain short answer without the interpreter.
    app.model.push(Reply::call("show_widget", form.clone()));
    app.model.push(Reply::text("What is your name?"));
    app.model.push(Reply::Error(401, "offline".into()));
    app.model.push(Reply::text("Thanks."));
    let other = app.chat();
    let body = app.say(&other, "Ask my name.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let path = format!("/api/chats/{other}/messages");
    assert_eq!(app.api("POST", &path, json!({"request_id":"offline-help", "text":"What do you mean?", "spoken":true, "confirmation_id":id})).0, 200);
    let body = app.settled(&other);
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["text"] == "What do you mean?"));
    let next = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["widget"]["state"] == "pending")
        .unwrap()["widget"]["id"]
        .as_str()
        .unwrap();
    assert_eq!(app.api("POST", &path, json!({"request_id":"offline-name", "text":"Ada", "spoken":true, "confirmation_id":next})).0, 200);
    let body = app.settled(&other);
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["widget"]["response"]["value"] == json!({"name":"Ada"})));

    // A sentence that really is an answer may be interpreted and stored intact.
    app.model.push(Reply::call("show_widget", form.clone()));
    app.model.push(Reply::text("What is your name?"));
    app.model.push(Reply::text(
        r#"{"type":"answer","values":{"name":"Ada Lovelace"}}"#,
    ));
    app.model.push(Reply::text("Saved."));
    let interpreted = app.chat();
    let body = app.say(&interpreted, "Ask my name.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    assert_eq!(app.api("POST", &format!("/api/chats/{interpreted}/messages"), json!({"request_id":"full-name", "text":"My name is Ada Lovelace", "spoken":true, "confirmation_id":id})).0, 200);
    let body = app.settled(&interpreted);
    assert_eq!(
        body["messages"][1]["widget"]["response"]["value"],
        json!({"name":"Ada Lovelace"})
    );

    // Explicit complete field labels remain a fast path in a multi-field form.
    app.model.push(Reply::call(
        "show_widget",
        json!({"spoken":"Name and address?", "components":[
            {"type":"text_input", "id":"name", "label":"Name"},
            {"type":"text_input", "id":"address", "label":"Address"}
        ]}),
    ));
    app.model.push(Reply::text("Name and address?"));
    app.model.push(Reply::text("Saved."));
    let explicit = app.chat();
    let body = app.say(&explicit, "Ask for my details.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let before = app.model.requests().len();
    assert_eq!(app.api("POST", &format!("/api/chats/{explicit}/messages"), json!({"request_id":"explicit", "text":"Name: Ada; Address: 12 Oak Street", "spoken":true, "confirmation_id":id})).0, 200);
    let body = app.settled(&explicit);
    assert_eq!(app.model.requests().len(), before + 1);
    assert_eq!(
        body["messages"][1]["widget"]["response"]["value"],
        json!({"name":"Ada", "address":"12 Oak Street"})
    );

    // A conversational text segment in an otherwise ordered answer must not
    // accidentally fill a free-text field just because the other choice matched.
    app.model.push(Reply::call(
        "show_widget",
        json!({"spoken":"Choose a plan and topic.", "components":[
            {"type":"single_choice", "id":"plan", "label":"Plan", "options":[
                {"value":"basic", "label":"Basic"}, {"value":"pro", "label":"Pro"}]},
            {"type":"text_input", "id":"topic", "label":"Topic"}
        ]}),
    ));
    app.model.push(Reply::text("Choose a plan and topic."));
    app.model.push(Reply::text(
        r#"{"type":"clarify","question":"What topic?"}"#,
    ));
    let ordered = app.chat();
    let body = app.say(&ordered, "Ask my preference.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    assert_eq!(app.api("POST", &format!("/api/chats/{ordered}/messages"), json!({"request_id":"ordered-help", "text":"first; say that again", "spoken":true, "confirmation_id":id})).0, 200);
    let body = app.settled(&ordered);
    assert_eq!(body["messages"][1]["widget"]["state"], "stale");
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["widget"]["state"] == "pending"));

    // A clicked free-text value is literal, even if it looks like a request.
    app.model.push(Reply::call("show_widget", form.clone()));
    app.model.push(Reply::text("What is your name?"));
    app.model.push(Reply::text("Saved."));
    let clicked = app.chat();
    let body = app.say(&clicked, "Ask my name.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    let (status, response) = app.api(
        "POST",
        &format!("/api/chats/{clicked}/widgets/{id}/responses"),
        json!({"request_id":"click", "value":{"name":"Can you repeat the question?"}}),
    );
    assert_eq!(status, 200, "{response}");
    let body = app.settled(&clicked);
    assert_eq!(
        body["messages"][1]["widget"]["response"]["value"],
        json!({"name":"Can you repeat the question?"})
    );

    // A typed chat answer also keeps the previous literal text semantics.
    app.model.push(Reply::call("show_widget", form));
    app.model.push(Reply::text("What is your name?"));
    app.model.push(Reply::text("Saved."));
    let typed = app.chat();
    let body = app.say(&typed, "Ask my name.");
    let id = body["messages"][1]["widget"]["id"].as_str().unwrap();
    assert_eq!(app.api("POST", &format!("/api/chats/{typed}/messages"), json!({"request_id":"typed", "text":"Can you repeat the question?", "confirmation_id":id})).0, 200);
    let body = app.settled(&typed);
    assert_eq!(
        body["messages"][1]["widget"]["response"]["value"],
        json!({"name":"Can you repeat the question?"})
    );

    // The clarified receipt remains valid after reopening the store.
    app.restart();
    let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["widget"]["response"]["value"] == json!({"name":"Ada"})));
}
