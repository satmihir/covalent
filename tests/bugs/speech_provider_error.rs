use crate::common::Covalent;
use axum::{
    extract::ws::{Message, WebSocketUpgrade},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

#[test]
fn provider_failure_after_audio_is_not_a_completed_reading() {
    // One local endpoint supplies a complete chat answer and a fake speech socket.
    // A normal speech request succeeds; an explicit provider error or a socket close
    // after the same audio prefix must not masquerade as a complete reading.
    let mode = Arc::new(AtomicUsize::new(0));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let server_mode = mode.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let app = Router::new()
                .route("/v1/responses", post(|Json(body): Json<Value>| async move {
                    let text = if body["instructions"].as_str().unwrap_or("").contains("titles") { "A title" } else { "First sentence. Second sentence." };
                    let delta = json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":text});
                    let done = json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":body["model"],"output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text,"annotations":[]}]}],"usage":{"input_tokens":5,"output_tokens":2}}});
                    ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], format!("event: response.output_text.delta\ndata: {delta}\n\nevent: response.completed\ndata: {done}\n\n"))
                }))
                .route("/v1/realtime", get(move |upgrade: WebSocketUpgrade| {
                    let mode = server_mode.load(Ordering::SeqCst);
                    async move { upgrade.on_upgrade(move |mut socket| async move {
                        socket.send(Message::Text(json!({"type":"session.created"}).to_string().into())).await.unwrap();
                        while let Some(Ok(Message::Text(text))) = socket.next().await {
                            let event: Value = serde_json::from_str(&text).unwrap();
                            if event["type"] == "session.update" {
                                socket.send(Message::Text(json!({"type":"session.updated"}).to_string().into())).await.unwrap();
                            } else if event["type"] == "response.create" {
                                let audio = json!({"type":"response.output_audio.delta","delta":STANDARD.encode([0; 4800])});
                                socket.send(Message::Text(audio.to_string().into())).await.unwrap();
                                if mode == 2 { let _ = socket.close().await; return; }
                                let end = if mode == 1 { json!({"type":"error","error":{"message":"provider failed"}}) } else { json!({"type":"response.done","response":{"status":"completed"}}) };
                                socket.send(Message::Text(end.to_string().into())).await.unwrap();
                            }
                        }
                    }) }
                }));
            axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), app).await.unwrap();
        });
    });
    let app = Covalent::with_env(vec![], &[("REAGENT_OPENAI_BASE_URL", &base)]);
    let chat = app.chat();
    let body = app.say(&chat, "Tell me two facts.");
    assert_eq!(
        body["messages"][1]["text"],
        "First sentence. Second sentence."
    );
    let id = body["messages"][1]["id"].as_str().unwrap();
    let path = format!("/api/chats/{chat}/messages/{id}/speech");
    let healthy = app
        .request("GET", &path)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes()
        .unwrap();
    assert_eq!(healthy.len(), 4800);
    for failure in [1, 2] {
        mode.store(failure, Ordering::SeqCst);
        let result = app
            .request("GET", &path)
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.bytes());
        assert!(
            result.is_err(),
            "provider failure mode {failure} yielded successful partial audio: {:?}",
            result.as_ref().map(|bytes| bytes.len())
        );
    }
}
