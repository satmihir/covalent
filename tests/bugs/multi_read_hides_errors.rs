use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

#[test]
fn multi_read_activity_reports_per_file_failures_and_preserves_successes() {
    let mut app = Covalent::start(vec![]);
    let chat = app.chat();
    app.upload(&chat, "notes.txt", b"umbrella notes\n");

    // read_file returns an overall successful tool outcome for a batch, with
    // individual missing paths in its errors array and successful files in files.
    app.model.push(Reply::call(
        "read_file",
        json!({"paths":["notes.txt", "missing.txt"]}),
    ));
    app.model.push(Reply::text("One file was not found."));
    let body = app.say(&chat, "Read both files.");
    let action = &body["messages"][1]["activity"][0];
    assert_eq!(
        action["state"], "failed",
        "a partial failure is not all done: {body}"
    );
    assert_eq!(action["targets"], json!(["notes.txt"]));
    assert!(action["error"].as_str().unwrap().contains("missing.txt"));

    app.model.push(Reply::call(
        "read_file",
        json!({"paths":["missing-a.txt", "missing-b.txt"]}),
    ));
    app.model.push(Reply::text("Neither file was found."));
    let body = app.say(&chat, "Read the two missing files.");
    let action = &body["messages"][3]["activity"][0];
    assert_eq!(action["state"], "failed", "nothing was read: {body}");
    assert!(action["targets"]
        .as_array()
        .is_none_or(|targets| targets.is_empty()));
    let error = action["error"].as_str().unwrap();
    assert!(
        error.contains("missing-a.txt") && error.contains("missing-b.txt"),
        "{error}"
    );

    // Large returned file content truncates the observed JSON before its error
    // list. Mark the missing details as unavailable instead of inventing them.
    app.upload(
        &chat,
        "large.txt",
        format!("{}\n", "x".repeat(200)).repeat(250).as_bytes(),
    );
    app.model.push(Reply::call(
        "read_file",
        json!({"paths":["large.txt", "missing-c.txt"]}),
    ));
    app.model.push(Reply::text("The missing file failed."));
    let body = app.say(&chat, "Read the large file and missing one.");
    let action = &body["messages"][5]["activity"][0];
    assert_eq!(action["operation"], "partial_observation", "{body}");
    assert!(
        action["error"].is_null(),
        "unobserved errors must not be invented: {body}"
    );

    app.model
        .push(Reply::call("read_file", json!({"paths":["notes.txt"]})));
    app.model.push(Reply::text("Read the notes."));
    let body = app.say(&chat, "Read just the existing file.");
    let action = &body["messages"][7]["activity"][0];
    assert_eq!(action["state"], "done", "{body}");
    assert_eq!(action["targets"], json!(["notes.txt"]));
    app.restart();
    let (_, saved) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    let action = &saved["messages"][1]["activity"][0];
    assert_eq!(action["state"], "failed");
    assert_eq!(action["targets"], json!(["notes.txt"]));
    assert!(action["error"].as_str().unwrap().contains("missing.txt"));
}
