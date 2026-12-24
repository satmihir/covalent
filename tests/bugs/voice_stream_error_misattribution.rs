use crate::common::Covalent;
use axum::{
    extract::ws::{Message, WebSocketUpgrade},
    routing::get,
    Router,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Frame};

#[test]
fn a_provider_error_cannot_attach_an_old_transcript_to_a_new_turn() {
    // The provider can report a session-level error while an earlier commit is
    // still awaiting its item ID. If the connection is reused, its delayed
    // acknowledgment must not be mistaken for the next recorded turn.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let app = Router::new().route("/v1/realtime", get(|upgrade: WebSocketUpgrade| async move {
                upgrade.on_upgrade(|mut socket| async move {
                    socket.send(Message::Text(json!({"type":"session.created"}).to_string().into())).await.unwrap();
                    let _ = socket.next().await;
                    socket.send(Message::Text(json!({"type":"session.updated"}).to_string().into())).await.unwrap();
                    let mut commits = 0;
                    while let Some(Ok(Message::Text(text))) = socket.next().await {
                        let event: Value = serde_json::from_str(&text).unwrap();
                        if event["type"] != "input_audio_buffer.commit" { continue; }
                        commits += 1;
                        let events = match commits {
                            1 => vec![json!({"type":"input_audio_buffer.committed","item_id":"control"}), json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"control","transcript":"hello"})],
                            2 => vec![json!({"type":"error","error":{"message":"temporary input error"}})],
                            3 => vec![json!({"type":"input_audio_buffer.committed","item_id":"old"}), json!({"type":"input_audio_buffer.committed","item_id":"new"}), json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"old","transcript":"yes"}), json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"new","transcript":"no"})],
                            _ => vec![],
                        };
                        for event in events {
                            if socket.send(Message::Text(event.to_string().into())).await.is_err() { return; }
                        }
                    }
                })
            }));
            axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), app).await.unwrap();
        });
    });
    let app = Covalent::with_env(vec![], &[("REAGENT_OPENAI_BASE_URL", &base)]);
    let url = app.url.replacen("http://", "ws://", 1) + "/api/listen";
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut request = url.into_client_request().unwrap();
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", app.token).parse().unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        ws.send(Frame::Text(
            json!({"type":"commit","turn":1}).to_string().into(),
        ))
        .await
        .unwrap();
        let first = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&first).unwrap(),
            json!({"turn":1,"text":"hello"})
        );
        ws.send(Frame::Text(
            json!({"type":"commit","turn":2}).to_string().into(),
        ))
        .await
        .unwrap();
        let error = ws.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(serde_json::from_str::<Value>(&error).unwrap()["error"].is_string());
        // An unscoped error leaves commit-to-item association uncertain. The
        // browser must be disconnected so it can fall back to whole-recording
        // transcription instead of sending another turn on the tainted session.
        let _ = ws
            .send(Frame::Text(
                json!({"type":"commit","turn":3}).to_string().into(),
            ))
            .await;
        let next = tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await
            .expect("no outcome for the new turn");
        match next {
            Some(Ok(Frame::Text(text))) => assert_eq!(
                serde_json::from_str::<Value>(&text).unwrap(),
                json!({"turn":3,"text":"no"}),
                "an earlier recording was attributed to the new turn"
            ),
            None | Some(Ok(Frame::Close(_))) | Some(Err(_)) => {} // fall back to whole-recording transcription
            other => panic!("unexpected result: {other:?}"),
        }
    });
}
