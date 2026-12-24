use crate::common::Covalent;
use serde_json::json;

#[test]
fn attachment_note_does_not_call_binary_or_truncated_utf8_text() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    // A truncated UTF-8 sequence at EOF and binary data after the old 64 KiB
    // sampling window are not readable text. A valid character split across that
    // window must still be recognized as text.
    app.upload(&chat, "bad.bin", b"header ends in \xc3");
    let mut late = vec![b'a'; 65536];
    late.push(0);
    app.upload(&chat, "late.dat", &late);
    let mut good = vec![b'a'; 65535];
    good.extend_from_slice("€".as_bytes());
    app.upload(&chat, "good.dat", &good);
    app.upload(&chat, "empty.txt", b"");
    let (status, body) = app.api(
        "POST",
        &format!("/api/chats/{chat}/messages"),
        json!({
            "request_id":"request-1", "text":"Inspect these attachments.",
            "attachments":["bad.bin","late.dat","good.dat","empty.txt"]
        }),
    );
    assert_eq!(status, 200, "{body}");
    app.settled(&chat);
    let request = app.model.requests().last().unwrap().to_string();
    assert!(
        request.contains("bad.bin (other, 16 B)"),
        "truncated UTF-8 was described as readable text"
    );
    assert!(
        request.contains("late.dat (other, 64.0 KB)"),
        "binary data after the first window was described as text"
    );
    assert!(
        request.contains("good.dat (text, 64.0 KB)"),
        "valid UTF-8 split across windows must be text"
    );
    assert!(request.contains("empty.txt (text, 0 B)"));
}
