use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn multi_file_edit_reports_each_changed_file_in_the_activity() {
    let mut app = Covalent::start(vec![]);
    let chat = app.chat();
    for name in ["alpha.txt", "beta.txt"] {
        app.upload(&chat, name, b"old content\n");
    }
    app.model.push(Reply::Calls(vec![
        ("read_file".into(), json!({"path":"alpha.txt"})),
        ("read_file".into(), json!({"path":"beta.txt"})),
    ]));
    app.model.push(Reply::call(
        "edit_file",
        json!({"files":[
            {"path":"alpha.txt", "old_text":"old content", "new_text":"new content"},
            {"path":"beta.txt", "old_text":"old content", "new_text":"new content"}
        ]}),
    ));
    app.model.push(Reply::text("Updated both files."));
    let body = app.say(&chat, "Edit both files.");
    let activity = body["messages"][1]["activity"].as_array().unwrap();
    let edit = activity
        .iter()
        .find(|row| row["tool"] == "edit_file")
        .unwrap();
    assert_eq!(edit["state"], "done", "{body}");
    assert_eq!(
        edit["targets"],
        json!(["alpha.txt", "beta.txt"]),
        "the activity must identify both changed files: {body}"
    );
    for name in ["alpha.txt", "beta.txt"] {
        let response = app
            .request("GET", &format!("/api/chats/{chat}/files/{name}"))
            .send()
            .unwrap();
        assert_eq!(response.text().unwrap(), "new content\n");
    }
    app.restart();
    let (_, saved) = app.api(
        "GET",
        &format!("/api/chats/{chat}"),
        serde_json::Value::Null,
    );
    let edit = saved["messages"][1]["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["tool"] == "edit_file")
        .unwrap();
    assert_eq!(edit["targets"], json!(["alpha.txt", "beta.txt"]));
}
