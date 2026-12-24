use crate::common::Covalent;
use serde_json::Value;

#[test]
fn duplicate_maximum_length_uploads_are_saved_without_replacing_either_file() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    // Both byte-sized and multibyte names fit the filesystem's 255-byte limit.
    for name in ["x".repeat(255), format!("{}.txt", "ü".repeat(125))] {
        let url = format!("/api/chats/{chat}/files/{name}");
        let first = app.request("PUT", &url).body("first").send().unwrap();
        assert!(first.status().is_success(), "{first:?}");
        let second = app.request("PUT", &url).body("second").send().unwrap();
        assert!(second.status().is_success(), "{second:?}");
        let saved: Value = second.json().unwrap();
        let numbered = saved["path"].as_str().unwrap();
        assert_ne!(numbered, name);
        assert!(numbered.len() <= 255);
        assert_eq!(
            app.request("GET", &url).send().unwrap().text().unwrap(),
            "first"
        );
        assert_eq!(
            app.request("GET", &format!("/api/chats/{chat}/files/{numbered}"))
                .send()
                .unwrap()
                .text()
                .unwrap(),
            "second"
        );
    }
}
