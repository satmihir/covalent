use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

/// Search has a new chat call `search_memory` and returns what the model was given for it.
pub fn search(app: &Covalent, arguments: Value) -> String {
    search_from(app, &app.chat(), arguments)
}

/// Search_from has this chat do it.
pub fn search_from(app: &Covalent, chat: &str, arguments: Value) -> String {
    app.model.push(Reply::call("search_memory", arguments));
    app.model.push(Reply::text("I looked."));
    app.say(chat, "What do you remember?");
    let input = app.model.requests().last().unwrap()["input"].clone();
    let items = input.as_array().unwrap().iter();
    let output = items
        .filter(|item| item["type"] == "function_call_output")
        .last()
        .unwrap();
    output["output"].to_string()
}

fn found(app: &Covalent, query: &str) -> Vec<Value> {
    let (status, body) = app.api("POST", "/api/history/search", json!({ "query": query }));
    assert_eq!(status, 200, "{body}");
    body["results"].as_array().unwrap().clone()
}

/// Files_with lists the files under a folder that have the word.
pub fn files_with(folder: &Path, word: &str) -> Vec<String> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_with(&path, word));
        } else if let Ok(bytes) = std::fs::read(&path) {
            let text = String::from_utf8_lossy(&bytes).to_lowercase();
            if text.contains(word) {
                files.push(path.display().to_string());
            }
        }
    }
    files
}

#[test]
fn a_chat_finds_what_was_said_in_another_one() {
    let mut app = Covalent::start(vec![Reply::text("Alfama is lovely for walks.")]);
    let first = app.chat();
    app.say(&first, "We go to Lisbon with Maren in October.");

    // The history is on disk, not in the process.
    app.restart();
    let results = search(&app, json!({"query": "Lisbon Maren trip"}));
    assert!(results.contains("We go to Lisbon with Maren"), "{results}");
    assert!(results.contains("user"), "{results}");
    // The asking chat's own words are not a memory.
    assert!(!results.contains("What do you remember?"), "{results}");

    let years = [("1999-01-01", true), ("2999-01-01", false)];
    for (since, some) in years {
        let results = search(&app, json!({"query": "Lisbon Maren", "since": since}));
        assert_eq!(results.contains("Maren in October"), some, "{results}");
        let results = search(&app, json!({"query": "Lisbon Maren", "until": since}));
        assert_eq!(results.contains("Maren in October"), !some, "{results}");
    }
    let results = search(&app, json!({"query": "Lisbon", "since": "last week"}));
    assert!(results.contains("YYYY-MM-DD"), "{results}");
}

#[test]
fn a_question_asked_before_ranks_behind_what_answers_it() {
    let app = Covalent::start(vec![]);
    let (first, second) = (app.chat(), app.chat());
    app.say(&first, "What do you remember?");
    app.say(&second, "I remember that quokkas smile, and so do you.");
    let results = search(&app, json!({"query": "what do you remember"}));
    let place = |text: &str| results.find(text).unwrap_or_else(|| panic!("{results}"));
    assert!(
        place("quokkas smile") < place("What do you remember?"),
        "{results}"
    );

    // The Memory screen ranks by the words alone, as nobody is asking there.
    let results = found(&app, "what do you remember");
    assert_eq!(results[0]["text"], "What do you remember?");
}

#[test]
fn what_is_forgotten_is_not_found_or_brought_back_by_a_restart() {
    let mut app = Covalent::start(vec![]);
    let first = app.chat();
    app.say(&first, "Maren is allergic to walnuts.");
    app.say(&first, "Our car is a blue Volvo.");
    let results = found(&app, "Maren walnuts");
    assert_eq!(results[0]["text"], "Maren is allergic to walnuts.");
    assert_eq!(results[0]["chat_id"], first.as_str());

    let ids = json!({"ids": [results[0]["id"]]});
    let (status, body) = app.api("POST", "/api/history/forget", ids);
    assert_eq!((status, &body["forgotten"]), (200, &json!(1)));
    for _ in 0..2 {
        assert!(found(&app, "walnuts").is_empty());
        assert_eq!(found(&app, "Volvo").len(), 1);
        assert!(files_with(&app.data().join("memory"), "walnut").is_empty());
        app.restart();
    }
    // Later messages of the same chat do not bring it back either; saying it again does.
    app.say(&first, "Thanks.");
    assert!(found(&app, "walnuts").is_empty());
    app.say(&first, "Remember the walnuts.");
    assert_eq!(found(&app, "walnuts").len(), 1);
}

#[test]
fn what_an_earlier_covalent_forgot_stays_forgotten() {
    let mut app = Covalent::start(vec![]);
    let first = app.chat();
    app.say(&first, "Maren is allergic to walnuts.");
    app.say(&first, "Our car is a blue Volvo.");
    let id = found(&app, "walnuts")[0]["id"].clone();

    // As an earlier Covalent left it: its own folder with what it forgot, and no other.
    app.stop();
    let memory = app.data().join("memory");
    std::fs::remove_dir_all(memory.join("recall")).unwrap();
    std::fs::create_dir(memory.join("history")).unwrap();
    std::fs::write(memory.join("history/forgotten"), format!("{id}\n")).unwrap();
    app.restart();
    let deadline = Instant::now() + Duration::from_secs(30);
    while found(&app, "Volvo").is_empty() {
        assert!(Instant::now() < deadline, "{}", app.log());
    }
    assert!(found(&app, "walnuts").is_empty());
}

#[test]
fn a_deleted_chat_leaves_its_words_nowhere() {
    let mut app = Covalent::start(vec![]);
    let (doomed, kept) = (app.chat(), app.chat());
    let file = app.upload(&doomed, "plan.txt", b"The quokka plan.");
    app.model.push(Reply::text("A quokka it is."));
    app.say(&doomed, "Our <secret> mascot & friend is the quokka.");
    app.say(&kept, "Our public mascot is the wombat.");
    assert_eq!(file, "plan.txt");
    assert!(files_with(app.home(), "quokka").len() > 3);

    let path = format!("/api/chats/{doomed}");
    assert_eq!(app.api("DELETE", &path, Value::Null).0, 200);
    assert_eq!(files_with(app.home(), "quokka"), Vec::<String>::new());
    assert_eq!(app.api("GET", &path, Value::Null).0, 404);
    assert_eq!(app.api("DELETE", &path, Value::Null).0, 404);
    app.restart();
    assert!(found(&app, "mascot quokka")
        .iter()
        .all(|said| said["chat_id"] == kept.as_str()));
    app.say(&kept, "Still here?");
    assert!(!files_with(app.home(), "wombat").is_empty());
}

#[test]
fn a_chat_that_is_replying_is_not_deleted() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    app.say(&chat, "Hello.");
    app.model.hold_titles(true);
    let named = app.chat();
    app.say(&named, "The first message.");
    let path = format!("/api/chats/{named}");
    let (status, body) = app.api("DELETE", &path, Value::Null);
    assert_eq!((status, &body["error"]), (409, &json!("busy")), "{body}");
    app.model.hold_titles(false);
    app.until(&named, |body| !body["chat"]["title"].is_null());
    assert_eq!(app.api("DELETE", &path, Value::Null).0, 200);
}

/// Candidates is what `covalent candidates` prints once it has the text.
fn candidates(app: &Covalent, text: &str) -> String {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let output = app.command(&["candidates"]).output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        if printed.contains(text) {
            return printed;
        }
        assert!(std::time::Instant::now() < end, "never printed: {printed}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_fact_said_in_passing_gathers_evidence_but_is_not_pinned() {
    let mut app = Covalent::start(vec![]);
    let (first, second) = (app.chat(), app.chat());
    app.model.push_evidence(json!({"new": [
        {"fact": "Is allergic to walnuts.", "kind": "safety"},
        {"fact": "Likes quokkas.", "kind": "taste"}]}));
    app.say(&first, "I can't eat walnuts, and quokkas are great.");
    candidates(&app, "Likes quokkas.");
    app.model.push_evidence(json!({"helps": [2]}));
    app.say(&second, "Plan a weekend trip for me.");
    let printed = candidates(&app, "would have helped 1 chats");
    let walnuts = printed.lines().find(|l| l.contains("walnuts")).unwrap();
    assert!(walnuts.starts_with("0.84*"), "{printed}");

    let (_, body) = app.api("GET", "/api/memory", Value::Null);
    assert_eq!(body["facts"], json!([]));
    let third = app.chat();
    app.say(&third, "What should I cook?");
    let input = app.model.requests().last().unwrap()["input"].to_string();
    assert!(!input.contains("walnuts"), "{input}");

    // The fact goes with the chat it was worded in, and no trace elsewhere quotes it.
    let path = format!("/api/chats/{first}");
    assert_eq!(app.api("DELETE", &path, Value::Null).0, 200);
    app.stop();
    assert_eq!(files_with(app.home(), "walnut"), Vec::<String>::new());
}

/// The model in `tests/bugs/model` has random weights and takes all words it does not know for the
/// same one, so to it a zebra is a quokka.
#[test]
fn with_a_model_a_chat_finds_what_was_said_in_other_words() {
    let mut app = Covalent::start(vec![]);
    let first = app.chat();
    app.say(&first, "Quokkas");
    let zebras = || json!({"query": "Zebras"});
    assert!(!search(&app, zebras()).contains("Quokkas"));
    let asks_for = |app: &Covalent, what: &str| {
        let request = app.model.requests().last().unwrap()["tools"].to_string();
        assert!(request.contains(what), "{request}");
    };
    asks_for(&app, "The words to look for.");

    // What was said before there was a model can be found too, once its vector is made.
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bugs/model");
    let folder = app.data().join("memory/model");
    std::fs::create_dir(&folder).unwrap();
    for file in std::fs::read_dir(model).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), folder.join(file.file_name())).unwrap();
    }
    app.restart();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !search(&app, zebras()).contains("Quokkas") {
        assert!(Instant::now() < deadline, "{}", app.log());
    }

    asks_for(&app, "One short sentence");

    // The Memory screen still goes by words, and what is forgotten there is not found by meaning.
    assert!(found(&app, "Zebras").is_empty());
    let ids = json!({"ids": [found(&app, "Quokkas")[0]["id"]]});
    assert_eq!(app.api("POST", "/api/history/forget", ids).0, 200);
    assert!(!search(&app, zebras()).contains("Quokkas"));

    // A damaged model leaves the search by words.
    std::fs::write(folder.join("model.safetensors"), "").unwrap();
    app.restart();
    app.say(&first, "Wombats");
    assert!(search(&app, json!({"query": "Wombats"})).contains("Wombats"));
    assert!(app.log().contains("searched by words alone"));
}
