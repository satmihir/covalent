use crate::common::Covalent;
use crate::searched_memory::{files_with, search, search_from};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const MODEL: (&str, &str) = ("COVALENT_NOTES_MODEL", "gpt-6-luna");

/// Age makes all that was said an hour older, so that the chats have gone quiet, and starts again.
fn age(app: &mut Covalent) {
    app.stop();
    let db = rusqlite::Connection::open(app.data().join("covalent.db")).unwrap();
    db.execute(
        "UPDATE messages SET created_at_ms = created_at_ms - 3600000",
        [],
    )
    .unwrap();
    // The history is made again from the store, with the new times.
    std::fs::remove_dir_all(app.data().join("memory/history")).unwrap();
    app.restart();
}

fn notes(app: &Covalent) -> Vec<Value> {
    let (status, body) = app.api("GET", "/api/notes", Value::Null);
    assert_eq!(status, 200, "{body}");
    body["notes"].as_array().unwrap().clone()
}

fn until(app: &Covalent, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "{}", app.log());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_quiet_chat_is_noted_and_forgetting_reaches_the_notes() {
    let mut app = Covalent::with_env(vec![], &[MODEL]);
    let (first, second) = (app.chat(), app.chat());
    app.say(&first, "We adopted a quokka called Biscuit.");
    app.say(&second, "I am learning the oboe.");
    // The chats go on still.
    assert!(app.model.notes_requests().is_empty());

    app.model.push_notes("I noted nothing.");
    app.model.push_notes(
        r#"{"notes":[{"note":"Has a quokka called Biscuit.","topic":"Pets","from":[1]}]}"#,
    );
    app.model
        .push_notes(r#"{"notes":[{"note":"Is learning the oboe.","topic":"Music","from":[1]}]}"#);
    age(&mut app);
    until(&app, || notes(&app).len() == 2);
    let listed = notes(&app);
    assert_eq!(listed[0]["text"], "Is learning the oboe.");
    let said = &listed[1]["said"][0];
    assert_eq!(said["text"], "We adopted a quokka called Biscuit.");
    assert_eq!(
        (&said["chat_id"], &said["speaker"]),
        (&json!(first), &json!("user"))
    );
    // An answer that is not notes was asked for again, and no trace quotes a chat.
    let requests = app.model.notes_requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[2]["input"]
        .to_string()
        .contains("Has a quokka called Biscuit."));
    assert_eq!(requests[2]["tools"].as_array().map_or(0, Vec::len), 0);

    // A new chat is told the topics, but no note until it looks.
    let told = |app: &Covalent| {
        let chat = app.chat();
        app.say(&chat, "Hello.");
        app.model.requests().last().unwrap().to_string()
    };
    let request = told(&app);
    assert!(request.contains("Music (1), Pets (1)."), "{request}");
    assert!(!request.contains("quokka"), "{request}");

    // What was read is not read again, and a wrong note stays away.
    let oboe = format!("/api/notes/{}", listed[0]["id"].as_str().unwrap());
    assert_eq!(app.api("DELETE", &oboe, Value::Null).0, 200);
    assert_eq!(app.api("DELETE", &oboe, Value::Null).0, 404);
    app.restart();
    assert_eq!(notes(&app).len(), 1);
    assert_eq!(
        app.api("DELETE", &format!("/api/chats/{first}"), Value::Null)
            .0,
        200
    );
    assert!(notes(&app).is_empty());
    assert!(!told(&app).contains("notes about the user"));
    assert_eq!(app.model.notes_requests().len(), 3);
    app.stop();
    assert_eq!(files_with(app.home(), "quokka"), Vec::<String>::new());
}

#[test]
fn a_chat_looks_up_notes_by_topic_or_with_its_search() {
    let mut app = Covalent::with_env(vec![], &[MODEL]);
    let (first, second) = (app.chat(), app.chat());
    app.say(&first, "We adopted a quokka called Biscuit.");
    app.say(&second, "I am learning the oboe.");
    app.model.push_notes(
        r#"{"notes":[{"note":"Has a quokka called Biscuit.","topic":"Pets","from":[1]}]}"#,
    );
    app.model
        .push_notes(r#"{"notes":[{"note":"Is learning the oboe.","topic":"Music","from":[1]}]}"#);
    age(&mut app);
    until(&app, || notes(&app).len() == 2);

    let (note, message) = ("Has a quokka called Biscuit.", "We adopted a quokka");
    // Models fill an argument they have no use for with an empty string.
    let results = search(&app, json!({"topic": "pets", "query": ""}));
    assert!(results.contains(note), "{results}");
    assert!(!results.contains(message), "{results}");
    assert!(!results.contains("oboe"), "{results}");
    let results = search(&app, json!({"topic": "Pets", "since": "2999-01-01"}));
    assert!(!results.contains(note), "{results}");
    let results = search(&app, json!({"query": "quokka"}));
    assert!(results.contains(note), "{results}");
    assert!(results.contains(message), "{results}");
    // A chat has no use for notes of itself.
    let results = search_from(&app, &first, json!({"topic": "Pets"}));
    assert!(!results.contains(note), "{results}");
    let results = search(&app, json!({}));
    assert!(results.contains("Give a query or a topic."), "{results}");
}

#[test]
fn a_chat_that_a_model_cannot_note_is_passed_over() {
    let mut app = Covalent::with_env(vec![], &[MODEL]);
    let (first, second) = (app.chat(), app.chat());
    app.say(&first, "Quokkas smile.");
    app.say(&second, "I am learning the oboe.");
    for _ in 0..3 {
        app.model.push_notes("I cannot do that.");
    }
    app.model
        .push_notes(r#"{"notes":[{"note":"Is learning the oboe.","topic":"Music","from":[1]}]}"#);
    age(&mut app);
    until(&app, || notes(&app).len() == 1);
    assert_eq!(app.model.notes_requests().len(), 4);
}

#[test]
fn without_a_model_for_notes_no_chat_is_read() {
    let mut app = Covalent::start(vec![]);
    let chat = app.chat();
    app.say(&chat, "We adopted a quokka called Biscuit.");
    age(&mut app);
    // The next message is read for a pin, as before, and by then a reader would have asked.
    app.say(&chat, "Still here?");
    assert!(app.model.notes_requests().is_empty());
    assert!(notes(&app).is_empty());
}
