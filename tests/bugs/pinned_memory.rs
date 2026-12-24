use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

const CLEARED: &str = "Nothing is pinned";

fn pin(app: &Covalent, chat: &str, arguments: Value) -> Value {
    app.model.push(Reply::call("remember", arguments));
    app.model.push(Reply::text("Noted."));
    let body = app.say(chat, "Here is something about me.");
    let messages = body["messages"].as_array().unwrap();
    messages.last().unwrap()["activity"][0].clone()
}

/// Input is what the model read for the latest reply.
fn input(app: &Covalent) -> String {
    app.model.requests().last().unwrap()["input"].to_string()
}

fn texts(app: &Covalent) -> Vec<String> {
    let (status, body) = app.api("GET", "/api/memory", Value::Null);
    assert_eq!(status, 200, "{body}");
    let facts = body["facts"].as_array().unwrap();
    facts
        .iter()
        .map(|fact| fact["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_fact_pinned_in_one_chat_is_known_in_the_next_until_it_is_deleted() {
    let mut app = Covalent::start(vec![]);
    let first = app.chat();
    app.say(&first, "Hello.");
    assert!(!input(&app).contains("[Memory]"), "nothing was pinned yet");

    let row = pin(&app, &first, json!({"fact": "Bakes sourdough on Sundays."}));
    assert_eq!(row["state"], "done", "{row}");
    assert_eq!(row["target"], "Bakes sourdough on Sundays.");
    assert_eq!(row["memory"], "m1");
    let (_, body) = app.api("GET", "/api/memory", Value::Null);
    assert_eq!(body["facts"][0]["source"]["session"], first.as_str());
    assert!(body["facts"][0]["source"]["turn"].is_string(), "{body}");

    // Memory is on disk, not in the process.
    app.restart();
    let second = app.chat();
    app.say(&second, "What should I bake?");
    assert_eq!(
        input(&app).matches("Bakes sourdough on Sundays.").count(),
        1
    );
    app.say(&second, "Anything else?");
    assert_eq!(
        input(&app).matches("Bakes sourdough on Sundays.").count(),
        1
    );
    for request in app.model.title_requests() {
        assert!(!request.to_string().contains("[Memory]"), "{request}");
    }

    assert_eq!(app.api("DELETE", "/api/memory/m1", Value::Null).0, 200);
    assert_eq!(app.api("DELETE", "/api/memory/m1", Value::Null).0, 404);
    // A chat that read the fact is told it is gone, once; a new one never hears of it.
    app.say(&second, "And now?");
    app.say(&second, "Still?");
    assert_eq!(input(&app).matches(CLEARED).count(), 1);
    let third = app.chat();
    app.say(&third, "What should I bake?");
    assert!(!input(&app).contains("sourdough"));
}

#[test]
fn undo_brings_back_the_fact_that_a_chat_replaced() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    pin(
        &app,
        &chat,
        json!({"fact": "Lives in Oslo.", "replaces": ""}),
    );
    let row = pin(
        &app,
        &chat,
        json!({"fact": "Lives in Bergen.", "replaces": "m1"}),
    );
    assert_eq!(row["memory"], "m2");
    assert_eq!(texts(&app), ["Lives in Bergen."]);
    assert_eq!(app.api("POST", "/api/memory/m2/undo", Value::Null).0, 200);
    assert_eq!(texts(&app), ["Lives in Oslo."]);

    let edit = json!({"text": "Lives in Tromsø."});
    assert_eq!(app.api("PUT", "/api/memory/m1", edit).0, 200);
    assert_eq!(
        app.api("PUT", "/api/memory/m1", json!({"text": " "})).0,
        400
    );
    assert_eq!(texts(&app), ["Lives in Tromsø."]);
}

#[test]
fn a_refused_or_repeated_fact_offers_nothing_to_undo() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let row = pin(
        &app,
        &chat,
        json!({"fact": "The key is sk-abcdefghijklmnopqrstuvwx."}),
    );
    assert_eq!(row["state"], "failed", "{row}");
    assert!(row.get("memory").is_none(), "{row}");
    pin(&app, &chat, json!({"fact": "Has a cat."}));
    let row = pin(&app, &chat, json!({"fact": "has a cat."}));
    assert_eq!(row["state"], "done", "{row}");
    assert!(row.get("memory").is_none(), "{row}");
    assert_eq!(texts(&app), ["Has a cat."]);
}

#[test]
fn personalization_cleared_while_a_fact_stays_pinned_is_said_to_be_cleared() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let personal = json!({"nickname": "River"});
    assert_eq!(app.api("PUT", "/api/personalization", personal).0, 200);
    pin(&app, &chat, json!({"fact": "Has a cat."}));
    app.say(&chat, "Hello.");
    let both = input(&app);
    assert!(both.contains("Call them: River") && both.contains("Has a cat."));
    assert_eq!(app.api("PUT", "/api/personalization", json!({})).0, 200);
    app.say(&chat, "Hello again.");
    let input = input(&app);
    assert_eq!(input.matches("cleared their personalization").count(), 1);
}

#[test]
fn a_chat_summarized_on_its_own_is_told_its_memory_again() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    pin(&app, &chat, json!({"fact": "Has a cat."}));
    // The reply reports a nearly full context window, so the next message is summarized first.
    let message = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"Long.","annotations":[]}]});
    app.model.push(Reply::Events(vec![
        json!({"type":"response.completed","response":{
        "id":"full","status":"completed","model":"gpt-6.1-sol","output":[message],
        "usage":{"input_tokens":5_000_000,"output_tokens":2}}}),
    ]));
    app.say(&chat, "Go on.");
    app.model.push(Reply::text("They talked about pets."));
    app.say(&chat, "And then?");
    assert!(
        input(&app).contains("They talked about pets."),
        "no summary"
    );
    app.say(&chat, "Do I have a pet?");
    assert_eq!(input(&app).matches("Has a cat.").count(), 1);
    app.say(&chat, "Sure?");
    assert_eq!(input(&app).matches("Has a cat.").count(), 1);
}
