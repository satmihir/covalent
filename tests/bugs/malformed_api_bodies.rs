use crate::common::Covalent;
use serde_json::{json, Value};

#[test]
fn malformed_request_shapes_never_clear_settings_or_silently_change_a_selection() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let saved = json!({"nickname":"Robin", "about":"Important"});
    assert_eq!(app.api("PUT", "/api/personalization", saved.clone()).0, 200);
    // An array is not a settings object. Serde's positional struct form used to
    // accept [] and replace every saved field with its empty default.
    for body in [
        json!([]),
        json!(["Only instructions"]),
        json!({"nickname":42}),
    ] {
        let (status, error) = app.api("PUT", "/api/personalization", body);
        assert_eq!(status, 400, "{error}");
        assert!(
            error["error"].is_string() && error["message"].is_string(),
            "{error}"
        );
        let (_, current) = app.api("GET", "/api/personalization", Value::Null);
        assert_eq!(current["personalization"]["nickname"], "Robin");
        assert_eq!(current["personalization"]["about"], "Important");
    }

    let (_, before) = app.api("GET", "/api/chats", Value::Null);
    for body in [
        json!({"model":42}),
        json!({"model":[]}),
        json!({"model":true}),
        json!({"model":"gpt-6-luna","effort":17}),
        json!([]),
    ] {
        let (status, error) = app.api("POST", "/api/chats", body);
        assert_eq!(status, 400, "{error}");
        assert!(
            error["error"].is_string() && error["message"].is_string(),
            "{error}"
        );
    }
    let (_, after) = app.api("GET", "/api/chats", Value::Null);
    assert_eq!(
        before["chats"].as_array().unwrap().len(),
        after["chats"].as_array().unwrap().len()
    );
    // Missing and null model/effort retain their ordinary default semantics.
    assert_eq!(
        app.api("POST", "/api/chats", json!({"model":null,"effort":null}))
            .0,
        200
    );
    assert_eq!(app.api("POST", "/api/chats", json!({})).0, 200);
    assert_eq!(
        app.request("POST", "/api/chats")
            .json(&Value::Null)
            .send()
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        app.api("POST", "/api/chats", json!({"mcp_disabled":null}))
            .0,
        400
    );

    let path = format!("/api/chats/{chat}/messages");
    for body in [
        json!(["unexpected", "message"]),
        json!({"request_id":"a","text":"hi","attachments":"file.txt"}),
        json!({"request_id":"b","text":"hi","spoken":"true"}),
    ] {
        assert_eq!(app.api("POST", &path, body).0, 400);
    }
    let (_, thread) = app.api("GET", &format!("/api/chats/{chat}"), Value::Null);
    assert_eq!(thread["messages"].as_array().unwrap().len(), 0);
    assert_eq!(
        app.api(
            "POST",
            &format!("/api/chats/{chat}/model"),
            json!(["gpt-6-luna"])
        )
        .0,
        400
    );
    assert_eq!(
        app.api(
            "POST",
            &format!("/api/chats/{chat}/mcp-servers"),
            json!(["alpha", true])
        )
        .0,
        400
    );
    assert_eq!(
        app.api(
            "POST",
            "/api/coding-sessions/0000000000000000/messages",
            json!(["x", "text"])
        )
        .0,
        400
    );
}
