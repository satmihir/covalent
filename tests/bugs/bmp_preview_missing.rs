use crate::common::Covalent;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};

#[test]
fn uploaded_bmp_is_served_as_an_inline_picture() {
    // A valid one-pixel red BMP, not executable HTML or a generic download.
    let bmp = [
        0x42, 0x4d, 0x3a, 0, 0, 0, 0, 0, 0, 0, 0x36, 0, 0, 0, 0x28, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0,
        0, 1, 0, 0x18, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0xff, 0,
    ];
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let path = app.upload(&chat, "red.BMP", &bmp);
    let response = app
        .request("GET", &format!("/api/chats/{chat}/files/{path}"))
        .send()
        .unwrap();
    assert!(response.status().is_success());
    assert_eq!(response.headers()[CONTENT_TYPE], "image/bmp");
    assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(response.headers().get(CONTENT_DISPOSITION).is_none());
    assert_eq!(response.bytes().unwrap().as_ref(), &bmp);
}
