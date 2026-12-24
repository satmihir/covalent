use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

#[test]
fn a_new_chat_honors_an_effort_without_an_explicit_model() {
    let app = Covalent::with_env(vec![Reply::text("Ready.")], &[("COVALENT_EFFORT", "low")]);
    // The chat uses the configured default model, but this request explicitly asks
    // for a different reasoning effort. Both its displayed setting and the actual
    // provider request must reflect that choice.
    let (status, created) = app.api("POST", "/api/chats", json!({"effort":"high"}));
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["chat"]["model"], "gpt-6-luna");
    assert_eq!(created["chat"]["effort"], "high", "{created}");
    let chat = created["chat"]["id"].as_str().unwrap();
    assert_eq!(app.say(chat, "Hello.")["messages"][1]["text"], "Ready.");
    let request = app.model.requests().last().unwrap().clone();
    assert_eq!(request["model"], "gpt-6-luna");
    assert_eq!(request["reasoning"]["effort"], "high", "{request}");
    let (_, before) = app.api("GET", "/api/chats", Value::Null);
    let (status, error) = app.api("POST", "/api/chats", json!({"effort":"not-an-effort"}));
    assert_eq!(status, 400, "{error}");
    let (_, after) = app.api("GET", "/api/chats", Value::Null);
    assert_eq!(
        before["chats"].as_array().unwrap().len(),
        after["chats"].as_array().unwrap().len()
    );
}
