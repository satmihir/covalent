use crate::common::Covalent;
use axum::{
    extract::ws::{Message, WebSocketUpgrade},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::StreamExt;
use serde_json::{json, Value};

#[test]
fn speech_reads_link_labels_without_targets_or_stray_delimiters() {
    // Each link comes from a completed chat reply, and the fake speech provider
    // returns the exact words it receives as audio bytes.
    let reply = r#"Use [array[index]](https://example.com/docs) when ready. Read [the manual](https://example.com/docs/test_(v2)). See [mercury](https://en.wikipedia.org/wiki/Mercury_(planet)) and [more](<https://example.com/a(b)> "more info"). Read [x\]y](https://example.com/a\)b 'title') now. Stray [ then [guide](https://example.com)."#;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async move {
            let app = Router::new()
                .route("/v1/responses", post(move |Json(body): Json<Value>| async move {
                    let text = if body["instructions"].as_str().unwrap_or("").contains("titles") { "A title" } else { reply };
                    let delta = json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":text});
                    let done = json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":body["model"],"output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text,"annotations":[]}]}],"usage":{"input_tokens":5,"output_tokens":2}}});
                    ([ (axum::http::header::CONTENT_TYPE, "text/event-stream") ], format!("event: response.output_text.delta\ndata: {delta}\n\nevent: response.completed\ndata: {done}\n\n"))
                }))
                .route("/v1/realtime", get(|upgrade: WebSocketUpgrade| async move {
                    upgrade.on_upgrade(|mut socket| async move {
                        socket.send(Message::Text(json!({"type":"session.created"}).to_string().into())).await.unwrap();
                        while let Some(Ok(Message::Text(text))) = socket.next().await {
                            let event: Value = serde_json::from_str(&text).unwrap();
                            if event["type"] == "session.update" {
                                socket.send(Message::Text(json!({"type":"session.updated"}).to_string().into())).await.unwrap();
                            } else if event["type"] == "response.create" {
                                let words = event["response"]["input"][0]["content"][0]["text"].as_str().unwrap();
                                let audio = json!({"type":"response.output_audio.delta","delta":STANDARD.encode(words)});
                                socket.send(Message::Text(audio.to_string().into())).await.unwrap();
                                socket.send(Message::Text(json!({"type":"response.done","response":{"status":"completed"}}).to_string().into())).await.unwrap();
                            }
                        }
                    }).into_response()
                }));
            axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), app).await.unwrap();
        });
    });
    let app = Covalent::with_env(vec![], &[("REAGENT_OPENAI_BASE_URL", &base)]);
    let chat = app.chat();
    let body = app.say(&chat, "Show the links.");
    assert_eq!(body["messages"][1]["text"], reply);
    let id = body["messages"][1]["id"].as_str().unwrap();
    let response = app
        .request("GET", &format!("/api/chats/{chat}/messages/{id}/speech"))
        .send()
        .unwrap();
    assert_eq!(response.status(), 200);
    let spoken = response.text().unwrap();
    assert_eq!(spoken, "Use array[index] when ready. Read the manual. See mercury and more. Read x]y now. Stray [ then guide.");
}
