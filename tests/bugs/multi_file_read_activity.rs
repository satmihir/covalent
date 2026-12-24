use crate::common::{Covalent, Reply};
use serde_json::{json, Value};

#[test]
fn multi_file_reads_show_only_files_actually_returned() {
    let mut app = Covalent::start(vec![]);
    let chat = app.chat();
    app.upload(&chat, "alpha.txt", b"first line\n");
    app.upload(&chat, "beta.txt", b"second line\n");
    app.model.push(Reply::call(
        "read_file",
        json!({"paths":["alpha.txt","missing.txt","beta.txt"]}),
    ));
    app.model.push(Reply::text("Read the files."));
    let result = app.say(&chat, "Read both files.");
    let read = result["messages"][1]["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["tool"] == "read_file")
        .unwrap();
    assert_eq!(
        read["targets"],
        json!(["alpha.txt", "beta.txt"]),
        "only the files actually read should be named: {result}"
    );
    assert_eq!(read["state"], "failed", "the missing file failed: {result}");
    // A large result is cut short: never infer later paths from the request.
    let big = format!("{}\n", "x".repeat(200)).repeat(250);
    app.upload(&chat, "big.txt", big.as_bytes());
    app.model.push(Reply::call(
        "read_file",
        json!({"paths":["alpha.txt","big.txt","beta.txt"]}),
    ));
    app.model.push(Reply::text("Read what fit."));
    let partial = app.say(&chat, "Read the large group.");
    let read = partial["messages"][3]["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["tool"] == "read_file")
        .unwrap();
    assert_eq!(read["state"], "done", "{partial}");
    assert_eq!(
        read["targets"],
        json!(["alpha.txt"]),
        "only complete observed file entries may be named: {partial}"
    );
    app.restart();
    let (_, saved) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    let read = saved["messages"][1]["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["tool"] == "read_file")
        .unwrap();
    assert_eq!(read["targets"], json!(["alpha.txt", "beta.txt"]));
}
