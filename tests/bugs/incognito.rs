//! Incognito chats, text and voice, against the real program: what they send the model, that
//! they keep context in memory, that they leave nothing on disk and read nothing personal, and
//! how they end. One fake provider answers chat, transcription and reading aloud, and records
//! what it was asked.

use crate::common::{instructions_of, with_instructions, Covalent};
use axum::{
    body::Bytes,
    extract::ws::{Message, WebSocketUpgrade},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One answer of the fake chat model.
#[derive(Clone)]
enum Say {
    Text(String),
    Call(String, Value),
    /// An HTTP error the provider gives up on at once.
    Refuse,
    /// Text after a pause, long enough to stop the reply first.
    Slow(String),
}

#[derive(Default)]
struct Fake {
    replies: Mutex<VecDeque<Say>>,
    /// Chat requests, instructions moved back to their own field.
    chats: Mutex<Vec<Value>>,
    /// Title, evidence and notes requests.
    others: Mutex<Vec<Value>>,
    /// What was read aloud.
    read: Mutex<Vec<String>>,
    /// What transcription returns.
    transcript: Mutex<String>,
}

impl Fake {
    fn push(&self, say: Say) {
        self.replies.lock().unwrap().push_back(say);
    }

    fn chats(&self) -> Vec<Value> {
        self.chats.lock().unwrap().clone()
    }

    fn serve(self: &Arc<Self>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let (responses, realtime, transcribe) = (self.clone(), self.clone(), self.clone());
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let app = Router::new()
                        .route(
                            "/v1/responses",
                            post(move |Json(body): Json<Value>| {
                                let fake = responses.clone();
                                async move { fake.respond(body).await }
                            }),
                        )
                        .route(
                            "/v1/audio/transcriptions",
                            post(move |_audio: Bytes| {
                                let fake = transcribe.clone();
                                async move {
                                    let text = fake.transcript.lock().unwrap().clone();
                                    Json(json!({ "text": text }))
                                }
                            }),
                        )
                        .route(
                            "/v1/realtime",
                            get(move |upgrade: WebSocketUpgrade| {
                                let fake = realtime.clone();
                                async move { upgrade.on_upgrade(move |socket| fake.speak(socket)) }
                            }),
                        );
                    axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), app)
                        .await
                        .unwrap();
                });
        });
        base
    }

    async fn respond(&self, body: Value) -> axum::response::Response {
        use axum::response::IntoResponse;
        let body = with_instructions(body);
        let instructions = instructions_of(&body);
        let say = if instructions.contains("titles") {
            self.others.lock().unwrap().push(body.clone());
            Say::Text("A title".into())
        } else if instructions.contains("keep notes") {
            self.others.lock().unwrap().push(body.clone());
            Say::Text("{}".into())
        } else {
            self.chats.lock().unwrap().push(body.clone());
            let next = self.replies.lock().unwrap().pop_front();
            next.unwrap_or(Say::Text("Done.".into()))
        };
        let completed = |output: Value| {
            json!({"type":"response.completed","response":{"id":"fixture","status":"completed",
                "model":body["model"],"output":output,"usage":{"input_tokens":5,"output_tokens":2}}})
        };
        let events = match say {
            Say::Refuse => {
                let error =
                    json!({"error":{"message":"bad request","type":"invalid_request_error"}});
                return (axum::http::StatusCode::BAD_REQUEST, Json(error)).into_response();
            }
            Say::Call(name, arguments) => vec![completed(json!([{"type":"function_call",
                "id":"fc_1","call_id":"call_1","name":name,"arguments":arguments.to_string(),
                "status":"completed"}]))],
            Say::Text(text) | Say::Slow(text) => {
                vec![
                    json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":text}),
                    completed(json!([{"type":"message","role":"assistant",
                        "content":[{"type":"output_text","text":text,"annotations":[]}]}])),
                ]
            }
        };
        if self.slow_next(&body) {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let stream: String = events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect();
        (
            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
            stream,
        )
            .into_response()
    }

    /// A request whose last user words ask to wait is answered slowly.
    fn slow_next(&self, body: &Value) -> bool {
        body["input"].to_string().contains("take your time")
    }

    async fn speak(self: Arc<Self>, mut socket: axum::extract::ws::WebSocket) {
        let created = json!({"type":"session.created"}).to_string();
        let _ = socket.send(Message::Text(created.into())).await;
        while let Some(Ok(Message::Text(text))) = socket.next().await {
            let event: Value = serde_json::from_str(&text).unwrap();
            if event["type"] == "session.update" {
                let updated = json!({"type":"session.updated"}).to_string();
                let _ = socket.send(Message::Text(updated.into())).await;
            } else if event["type"] == "response.create" {
                let said = event["response"]["input"][0]["content"][0]["text"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned();
                self.read.lock().unwrap().push(said);
                let audio = json!({"type":"response.output_audio.delta","delta":STANDARD.encode([0; 4800])});
                let _ = socket.send(Message::Text(audio.to_string().into())).await;
                let done = json!({"type":"response.done","response":{"status":"completed"}});
                let _ = socket.send(Message::Text(done.to_string().into())).await;
            }
        }
    }
}

/// Marker is a word no run of the tests says twice.
fn marker(kind: &str) -> String {
    let n: u64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    format!("{kind}{n:x}{:x}", std::process::id())
}

fn start(fake: &Arc<Fake>, more: &[(&str, &str)]) -> Covalent {
    let base = fake.serve();
    let mut env = vec![("REAGENT_OPENAI_BASE_URL", base.as_str())];
    env.extend_from_slice(more);
    Covalent::with_env(vec![], &env)
}

fn incognito(app: &Covalent) -> String {
    let (status, body) = app.api("POST", "/api/chats", json!({"incognito": true}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["chat"]["incognito"], true, "{body}");
    assert!(body["chat"]["workspace"].is_null(), "{body}");
    body["chat"]["id"].as_str().unwrap().to_owned()
}

fn send(app: &Covalent, chat: &str, request: &str, text: &str, spoken: bool) -> (u16, Value) {
    let body = json!({"request_id": request, "text": text, "spoken": spoken});
    app.api("POST", &format!("/api/chats/{chat}/messages"), body)
}

/// Files lists every file below `root` with a hash of its contents, leaving out covalent's own
/// output, which the tests read separately.
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path != root.join("log") {
                let bytes = std::fs::read(&path).unwrap_or_default();
                let name = path.strip_prefix(root).unwrap().display().to_string();
                found.insert(name, format!("{:x}", Sha256::digest(&bytes)));
            }
        }
    }
    found
}

/// Settled_files waits until no file changes for a moment, as background work finishes.
fn settled_files(root: &Path) -> BTreeMap<String, String> {
    let end = Instant::now() + Duration::from_secs(20);
    let mut last = files(root);
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let now = files(root);
        if now == last || Instant::now() > end {
            return now;
        }
        last = now;
    }
}

/// On_disk lists the files below `root`, covalent's output included, that contain `word`.
fn on_disk(root: &Path, word: &str) -> Vec<String> {
    let mut found = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                if bytes.windows(word.len()).any(|w| w == word.as_bytes()) {
                    found.push(path.display().to_string());
                }
            }
        }
    }
    found
}

/// Settled waits for an incognito chat to have no pending reply.
fn settled(app: &Covalent, chat: &str) -> Value {
    app.settled(chat)
}

#[test]
fn incognito_text_and_voice_keep_context_in_memory_and_leave_nothing_behind() {
    let fake = Arc::new(Fake::default());
    let mut app = start(&fake, &[]);
    let (personal, pinned, history) = (marker("PERSONAL"), marker("PINNED"), marker("HISTORY"));
    let (typed, spoken, replied) = (marker("TYPED"), marker("SPOKEN"), marker("REPLIED"));

    // What a regular chat knows of the user: personalization, a pinned fact and what was said.
    let (status, _) = app.api("PUT", "/api/personalization", json!({"nickname": personal}));
    assert_eq!(status, 200);
    let regular = app.chat();
    fake.push(Say::Call(
        "remember".into(),
        json!({"fact": format!("Codename {pinned}.")}),
    ));
    fake.push(Say::Text("Noted.".into()));
    app.say(&regular, &format!("Remember my codename. Also {history}."));
    assert!(fake.chats().last().unwrap()["input"]
        .to_string()
        .contains(&personal));
    let before = settled_files(app.home());
    let regular_requests = fake.chats().len();
    let others = fake.others.lock().unwrap().len();

    let chat = incognito(&app);
    let (_, list) = app.api("GET", "/api/chats", Value::Null);
    assert!(
        !list.to_string().contains(&chat),
        "an incognito chat is never listed"
    );

    // A typed turn, then a spoken one that needs what the typed one said.
    fake.push(Say::Text(format!("Got it {replied}.")));
    let (status, body) = send(
        &app,
        &chat,
        "t1",
        &format!("My code word is {typed}."),
        false,
    );
    assert_eq!(status, 200, "{body}");
    let body = settled(&app, &chat);
    assert_eq!(body["chat"]["incognito"], true);
    assert_eq!(body["messages"][1]["status"], "complete", "{body}");

    *fake.transcript.lock().unwrap() = format!("What was my code word {spoken}");
    let transcribed = app
        .request("POST", "/api/transcribe")
        .header("Content-Type", "audio/wav")
        .body(vec![0u8; 64])
        .send()
        .unwrap();
    assert_eq!(transcribed.status().as_u16(), 200);
    let heard: Value = transcribed.json().unwrap();
    let heard = heard["text"].as_str().unwrap().to_owned();
    fake.push(Say::Text(format!("It was {typed}, said {replied}.")));
    let (status, body) = send(&app, &chat, "v1", &heard, true);
    assert_eq!(status, 200, "{body}");
    let body = settled(&app, &chat);
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4, "{body}");
    let reply = messages[3]["id"].as_str().unwrap().to_owned();
    assert_eq!(messages[3]["status"], "complete");

    // What the model was asked: exactly the user's words, the earlier turn as context, the
    // spoken note for the spoken turn, no tools but web search, and nothing of the user.
    let asked = fake.chats()[regular_requests..].to_vec();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(
        asked[1]["input"].to_string().contains(&typed),
        "multi-turn context"
    );
    assert!(asked[1]["input"]
        .to_string()
        .contains("said this message aloud"));
    assert!(!asked[0]["input"]
        .to_string()
        .contains("said this message aloud"));
    for request in &asked {
        let text = request.to_string();
        for absent in [&personal, &pinned, &history] {
            assert!(
                !text.contains(absent.as_str()),
                "{absent} reached incognito: {text}"
            );
        }
        assert!(!text.contains("[Personalization]") && !text.contains("[Memory]"));
        assert!(instructions_of(request).contains("This conversation is incognito."));
        let tools = request["tools"].as_array().cloned().unwrap_or_default();
        assert!(
            tools.iter().all(|tool| tool["type"] == "web_search"),
            "only web search: {tools:?}"
        );
        assert!(tools.iter().any(|tool| tool["type"] == "web_search"));
    }
    assert_eq!(
        fake.others.lock().unwrap().len(),
        others,
        "no title, evidence or notes request for an incognito chat"
    );

    // Read aloud from memory, uncacheable.
    let speech = app
        .request("GET", &format!("/api/chats/{chat}/messages/{reply}/speech"))
        .send()
        .unwrap();
    assert_eq!(speech.status().as_u16(), 200);
    assert_eq!(speech.headers()["cache-control"], "no-store");
    assert_eq!(speech.bytes().unwrap().len(), 4800);
    assert!(fake
        .read
        .lock()
        .unwrap()
        .iter()
        .any(|text| text.contains(&replied)));
    let fetched = app
        .request("GET", &format!("/api/chats/{chat}"))
        .send()
        .unwrap();
    assert_eq!(fetched.headers()["cache-control"], "no-store");

    // Nothing on disk changed, nothing anywhere has the incognito words, and memory is as it was.
    let after = settled_files(app.home());
    assert_eq!(before, after, "an incognito chat changed files");
    for word in [&typed, &spoken, &replied] {
        assert_eq!(on_disk(app.home(), word), Vec::<String>::new(), "{word}");
    }
    let (_, found) = app.api("POST", "/api/history/search", json!({"query": typed}));
    assert_eq!(found["results"], json!([]), "{found}");
    let (_, memory) = app.api("GET", "/api/memory", Value::Null);
    assert!(memory.to_string().contains(&pinned) && !memory.to_string().contains(&typed));

    // A restart forgets the chat: no route finds it, and nothing falls back to a saved Session.
    app.restart();
    let path = format!("/api/chats/{chat}");
    assert_eq!(app.api("GET", &path, Value::Null).0, 404);
    assert_eq!(
        send(&app, &chat, "v1", &heard, true).0,
        404,
        "a retry after a restart"
    );
    let speech = app
        .request("GET", &format!("{path}/messages/{reply}/speech"))
        .send()
        .unwrap();
    assert_eq!(speech.status().as_u16(), 404);
    for word in [&typed, &spoken, &replied] {
        assert_eq!(on_disk(app.home(), word), Vec::<String>::new(), "{word}");
    }

    // Regular chats are as they were: they still get personalization and pinned facts.
    let next = app.chat();
    app.say(&next, "Hello again.");
    let input = fake.chats().last().unwrap()["input"].to_string();
    assert!(
        input.contains(&personal) && input.contains(&pinned),
        "{input}"
    );
    let (_, list) = app.api("GET", "/api/chats", Value::Null);
    assert!(list.to_string().contains(&regular) && list.to_string().contains(&next));
}

#[test]
fn incognito_routes_fail_closed_retry_idempotently_and_end_cleanly() {
    let fake = Arc::new(Fake::default());
    let app = start(&fake, &[]);
    let chat = incognito(&app);
    let word = marker("RETRY");
    let (status, first) = send(&app, &chat, "r1", &word, false);
    assert_eq!(status, 200, "{first}");
    settled(&app, &chat);
    let asked = fake.chats().len();

    // An identical retry returns the thread without asking the model again; a different
    // message under the same request ID is refused.
    let (status, again) = send(&app, &chat, "r1", &word, false);
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["messages"].as_array().unwrap().len(), 2);
    assert_eq!(fake.chats().len(), asked);
    assert_eq!(send(&app, &chat, "r1", "something else", false).0, 409);

    // What an incognito chat can't do is refused before any handler.
    let base = format!("/api/chats/{chat}");
    let refused = [
        ("PUT", format!("{base}/files/notes.txt")),
        ("GET", format!("{base}/files")),
        ("POST", format!("{base}/archive")),
        ("POST", format!("{base}/model")),
        ("POST", format!("{base}/widgets/w1/responses")),
        ("POST", format!("{base}/mcp-servers")),
        ("POST", format!("{base}/mcp-consent")),
        ("GET", format!("{base}/coding-replies/n1")),
    ];
    for (method, path) in &refused {
        let response = app.request(method, path).body("{}").send().unwrap();
        assert_eq!(response.status().as_u16(), 403, "{method} {path}");
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    let body = json!({"request_id": "a1", "text": "with a file", "attachments": ["x.txt"]});
    assert_eq!(app.api("POST", &format!("{base}/messages"), body).0, 403);
    let body = json!({"request_id": "a2", "text": "Yes", "confirmation_id": "w1"});
    assert_eq!(app.api("POST", &format!("{base}/messages"), body).0, 403);
    let (status, consent) = app.api("GET", &format!("{base}/mcp-consent/status"), Value::Null);
    assert_eq!(
        (status, consent),
        (200, json!({"enabled": false, "pending": false}))
    );
    assert!(
        !app.data().join("workspaces").exists() || {
            std::fs::read_dir(app.data().join("workspaces"))
                .unwrap()
                .count()
                == 0
        }
    );

    // Ending it: every route then answers 410, and ending again succeeds.
    assert_eq!(app.api("DELETE", &base, Value::Null).0, 200);
    assert_eq!(app.api("GET", &base, Value::Null).0, 410);
    assert_eq!(send(&app, &chat, "r2", "still there?", false).0, 410);
    assert_eq!(
        send(&app, &chat, "r1", &word, false).0,
        410,
        "a retry after the end"
    );
    let speech = app
        .request("GET", &format!("{base}/messages/m1/speech"))
        .send()
        .unwrap();
    assert_eq!(speech.status().as_u16(), 410);
    for (method, path) in &refused {
        let status = app
            .request(method, path)
            .body("{}")
            .send()
            .unwrap()
            .status();
        assert_eq!(status.as_u16(), 410, "{method} {path}");
    }
    assert_eq!(app.api("DELETE", &base, Value::Null).0, 200);
    assert_eq!(on_disk(app.home(), &word), Vec::<String>::new());

    // "End incognito", said in voice mode, ends a chat without reaching the model.
    let spoken = incognito(&app);
    let before = fake.chats().len();
    let (status, ended) = send(&app, &spoken, "e1", "End incognito.", true);
    assert_eq!(status, 410, "{ended}");
    assert_eq!(
        app.api("GET", &format!("/api/chats/{spoken}"), Value::Null)
            .0,
        410
    );
    assert_eq!(fake.chats().len(), before);

    // An incognito ID is never a regular chat's, and a regular chat is untouched.
    let regular = app.chat();
    let body = app.say(&regular, "A regular message.");
    assert_eq!(body["chat"]["incognito"], Value::Null);
    assert!(body["chat"]["workspace"].is_string());
}

#[test]
fn incognito_replies_fail_stop_and_idle_out_without_touching_disk() {
    let fake = Arc::new(Fake::default());
    let app = start(&fake, &[("COVALENT_INCOGNITO_IDLE_MS", "1500")]);
    let chat = incognito(&app);
    let (failed, kept) = (marker("FAILED"), marker("KEPT"));

    // A provider error fails the reply in memory; the chat goes on.
    fake.push(Say::Refuse);
    assert_eq!(send(&app, &chat, "f1", &failed, false).0, 200);
    let body = settled(&app, &chat);
    assert_eq!(body["messages"][1]["status"], "failed", "{body}");
    assert!(body["messages"][1]["reason"].is_string());
    fake.push(Say::Text("Fine now.".into()));
    assert_eq!(send(&app, &chat, "f2", &kept, false).0, 200);
    let body = settled(&app, &chat);
    assert_eq!(body["messages"][3]["status"], "complete", "{body}");

    // Stopping a reply.
    fake.push(Say::Slow("Too late.".into()));
    assert_eq!(send(&app, &chat, "s1", "take your time", false).0, 200);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        app.api("POST", &format!("/api/chats/{chat}/cancel"), Value::Null)
            .0,
        200
    );
    let body = settled(&app, &chat);
    assert_eq!(body["messages"][5]["status"], "cancelled", "{body}");

    // Left alone, it ends by itself.
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!(
        app.api("GET", &format!("/api/chats/{chat}"), Value::Null).0,
        410
    );
    for word in [&failed, &kept] {
        assert_eq!(on_disk(app.home(), word), Vec::<String>::new(), "{word}");
    }
}
