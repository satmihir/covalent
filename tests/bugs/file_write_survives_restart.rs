//! How a regression test drives the real program; see `common/mod.rs`.

use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn a_file_the_model_writes_is_there_after_a_restart() {
    let mut app = Covalent::start(vec![
        Reply::call(
            "write_file",
            json!({"path": "list.md", "content": "- socks\n"}),
        ),
        Reply::text("Saved your list."),
    ]);
    let chat = app.chat();
    let body = app.say(&chat, "Write a packing list.");
    assert_eq!(body["messages"][1]["text"], "Saved your list.", "{body}");
    assert_eq!(app.model.requests().len(), 2);

    app.restart();
    let file = app.request("GET", &format!("/api/chats/{chat}/files/list.md"));
    assert_eq!(file.send().unwrap().text().unwrap(), "- socks\n");
}
