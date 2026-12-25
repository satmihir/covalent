use crate::{
    access::Token,
    chats::{Chats, Event, Launch},
    http,
    store::Store,
};
use axum::{
    body::Body,
    extract::{Path as RoutePath, State},
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::broadcast;
use tower::ServiceExt;

const HOME: &str = "COVALENT_TEST_MCP_HOME";
const ORIGIN: &str = "COVALENT_TEST_MCP_ORIGIN";
const TOKEN: &str = "offline-covalent-test";
const MODEL: &str = "gpt-6.1-sol";
const TOOL: &str = "store_item";
const TITLE: &str = "Fixture title";
const REPLY: &str = "Fixture reply";
const PROTOCOL: &str = "2025-11-25";

// The reviewed argument deliberately cannot round-trip through a JavaScript Number.
const ARGUMENTS: &str =
    r#"{"item_id":9007199254740993,"note":"private review fixture\nnext line"}"#;
const DISCOVERY: [&str; 3] = ["initialize", "notifications/initialized", "tools/list"];
const WAIT: Duration = Duration::from_secs(10);
const DISPATCHED: &str = "fixture-dispatched";
const CRASHED_CHAT: &str = "fixture-crashed-chat";
const CRASH_EXIT: i32 = 73;

// Synthetic 2x2 grayscale JPEG and 1x1 RGBA PNG.
const SNAPSHOT_JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAACAAIBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAABP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AO//Z";
const SNAPSHOT_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const SNAPSHOT_LABEL: &str = "Synthetic snapshot";
const SNAPSHOT_MS: u64 = 1_735_689_600_000;
const SNAPSHOT_PRIVATE: &str = "private snapshot metadata";
const SNAPSHOT_MULTI_PHASE: &str = "snapshot-multi-image";
const UNSUPPORTED_SVG: &str = "PHN2Zy8+"; // <svg/>

#[derive(Clone, Copy)]
enum CallResponse {
    Success,
    Snapshot,
    SnapshotPreviews,
    SnapshotMulti,
    Hold,
    DropReply,
    Error,
}

#[derive(Clone)]
struct McpFixture {
    home: PathBuf,
    traffic: Traffic,
    response: CallResponse,
}

type Traffic = Arc<Mutex<Vec<(String, Value)>>>;

// A fresh HOME gives each re:agent opening its own config, checkpoints, and traces.
// Serve only on loopback and pass no inherited provider credentials or proxy settings.
async fn isolated(test: &str, traffic: &Traffic) -> Option<PathBuf> {
    isolated_with(test, traffic, CallResponse::Success, false).await
}

async fn isolated_with(
    test: &str,
    traffic: &Traffic,
    response: CallResponse,
    restart: bool,
) -> Option<PathBuf> {
    if let Some(home) = env::var_os(HOME) {
        return Some(home.into());
    }
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let fixture = Router::new()
        .route("/v1/responses", post(model).with_state(traffic.clone()))
        .route(
            "/mcp/{alias}",
            post(mcp).with_state(McpFixture {
                home: home.clone(),
                traffic: traffic.clone(),
                response,
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, fixture).await.unwrap() });
    let mut command = Command::new(env::current_exe().unwrap());
    command
        // The outer test already selected this exact case, even if it is ignored by default.
        .args(["--exact", test, "--nocapture", "--include-ignored"])
        .env_clear()
        .env(HOME, &home)
        .env(ORIGIN, &origin)
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("PATH", "/usr/bin:/bin")
        .env("OPENAI_API_KEY", "offline-mcp-test")
        .env("REAGENT_OPENAI_AUTH", "key")
        .env("REAGENT_OPENAI_BASE_URL", format!("{origin}/v1"))
        .env("REAGENT_RESPONSE_HEADER_TIMEOUT", "4")
        .env("REAGENT_RESPONSE_IDLE_TIMEOUT", "4");
    let output = tokio::task::spawn_blocking(move || {
        if restart {
            let crash = command.output().unwrap();
            assert_eq!(
                crash.status.code(),
                Some(CRASH_EXIT),
                "{}{}",
                String::from_utf8_lossy(&crash.stdout),
                String::from_utf8_lossy(&crash.stderr)
            );
        }
        command.output().unwrap()
    })
    .await
    .unwrap();
    server.abort();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    None
}

fn configure(home: &Path, config: Value) {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/reagent")
    } else {
        home.join("config/reagent")
    };
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("mcp.json"), config.to_string()).unwrap();
}

fn chats(home: &Path, aliases: &[&str]) -> Arc<Chats> {
    chats_with(home, aliases, None)
}

fn chats_with(
    home: &Path,
    aliases: &[&str],
    google: Option<Arc<crate::google::Google>>,
) -> Arc<Chats> {
    Chats::new(
        Store::open(&home.join("covalent.db")).unwrap(),
        Launch {
            model: Some(MODEL.into()),
            effort: Some("low".into()),
            title_model: Some(MODEL.into()),
            title_effort: Some("low".into()),
            scripted: None,
            data: home.into(),
            images: false,
            mcp_servers: aliases.iter().map(|s| (*s).into()).collect(),
            google,
        },
    )
}

fn fixture_db(home: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(home.join("covalent.db")).unwrap()
}

fn allow_marker(home: &Path, run_id: &str) -> bool {
    fixture_db(home)
        .query_row(
            "SELECT mcp_allow_unsettled FROM messages WHERE id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .unwrap()
}

async fn request(
    chats: &Arc<Chats>,
    home: &Path,
    method: &str,
    uri: &str,
    body: Value,
    signed: bool,
) -> (StatusCode, Value) {
    let (status, _, body) = request_with(chats, home, method, uri, body, signed, &[]).await;
    (status, body)
}

async fn request_with(
    chats: &Arc<Chats>,
    home: &Path,
    method: &str,
    uri: &str,
    body: Value,
    signed: bool,
    headers: &[(&'static str, &'static str)],
) -> (StatusCode, HeaderMap, Value) {
    let response = http_request(chats, home, method, uri, body, signed, headers).await;
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("{method} {uri} returned {}: {error}", parts.status));
    (parts.status, parts.headers, json)
}

async fn http_request(
    chats: &Arc<Chats>,
    home: &Path,
    method: &str,
    uri: &str,
    body: Value,
    signed: bool,
    headers: &[(&'static str, &'static str)],
) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "localhost:8080")
        .header("content-type", "application/json");
    if signed {
        request = request.header("authorization", format!("Bearer {TOKEN}"));
    }
    for &(name, value) in headers {
        request
            .headers_mut()
            .unwrap()
            .insert(name, value.parse().unwrap());
    }
    http::router(
        chats.clone(),
        None,
        &home.join("web"),
        &[],
        Token(TOKEN.into()),
    )
    .oneshot(request.body(Body::from(body.to_string())).unwrap())
    .await
    .unwrap()
}

fn start_turn(chats: &Arc<Chats>, id: &str, phase: &str) {
    chats
        .send(id, phase, &format!("MCP fixture: {phase}"), false, &[])
        .unwrap();
}

async fn finished(chats: &Arc<Chats>, id: &str, turns: usize, status: &str) {
    tokio::time::timeout(WAIT, async {
        loop {
            let (chat, messages) = chats.get(id).unwrap();
            let reply = messages.last().unwrap();
            if chat.title.is_some() && reply.status != "pending" {
                assert_eq!(chat.title.as_deref(), Some(TITLE));
                assert_eq!(messages.len(), 2 * turns);
                assert_eq!(reply.status, status, "{reply:?}");
                assert_eq!(reply.text, if status == "complete" { REPLY } else { "" });
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("conversation and title did not settle");
}

async fn mcp(
    RoutePath(alias): RoutePath<String>,
    State(fixture): State<McpFixture>,
    Json(request): Json<Value>,
) -> Response {
    let method = request["method"].as_str().unwrap();
    fixture
        .traffic
        .lock()
        .unwrap()
        .push((alias, request.clone()));
    let result = match method {
        "initialize" => {
            assert_eq!(request["params"]["protocolVersion"], PROTOCOL);
            json!({"protocolVersion": PROTOCOL, "capabilities": {"tools": {}},
                "serverInfo": {"name": "offline-test", "version": "1"}})
        }
        "notifications/initialized" => return StatusCode::ACCEPTED.into_response(),
        "tools/list" => json!({"tools": [{"name": TOOL, "inputSchema": {"type": "object"}}]}),
        // A mistaken dispatch would reach this handler and be recorded, not just hit a dead port.
        "tools/call" => {
            // A separate connection must already see the committed marker at dispatch.
            let armed: u32 = fixture_db(&fixture.home)
                .query_row(
                    "SELECT count(*) FROM messages WHERE status = 'pending' AND mcp_allow_unsettled",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let registered_read = matches!(
                fixture.response,
                CallResponse::Snapshot
                    | CallResponse::SnapshotPreviews
                    | CallResponse::SnapshotMulti
            );
            assert_eq!(armed, u32::from(!registered_read));
            fs::write(fixture.home.join(DISPATCHED), "recorded").unwrap();
            match fixture.response {
                CallResponse::Success => json!({"content": [{"type": "text", "text": "recorded"}]}),
                CallResponse::Snapshot => json!({"content": [
                    {"type": "text", "text": "snapshot"},
                    {"type": "image", "mimeType": "image/jpeg", "data": SNAPSHOT_JPEG}
                ]}),
                CallResponse::SnapshotPreviews | CallResponse::SnapshotMulti => {
                    let svg = || json!({"type": "image", "mimeType": "image/svg+xml", "data": UNSUPPORTED_SVG});
                    let png =
                        || json!({"type": "image", "mimeType": "image/png", "data": SNAPSHOT_PNG});
                    if request["params"]["arguments"]["unsupported"] == true {
                        json!({"content": [svg()]})
                    } else if request["params"]["arguments"]["second"] == true {
                        json!({"content": [png()]})
                    } else {
                        let mut content = vec![
                            json!({"type": "text", "text": "snapshot"}),
                            json!({"type": "image", "mimeType": "image/jpeg", "data": SNAPSHOT_JPEG}),
                            svg(),
                        ];
                        if matches!(fixture.response, CallResponse::SnapshotMulti) {
                            content.push(png());
                        }
                        json!({"content": content, "structuredContent": {
                            "label": SNAPSHOT_LABEL, "captured_at_ms": SNAPSHOT_MS,
                            "path": SNAPSHOT_PRIVATE
                        }})
                    }
                }
                CallResponse::Hold => std::future::pending::<Value>().await,
                CallResponse::DropReply => {
                    let dropped = Err::<axum::body::Bytes, _>(std::io::Error::new(
                        std::io::ErrorKind::ConnectionReset,
                        "fixture dropped the response after recording the call",
                    ));
                    return (
                        [("content-type", "application/json")],
                        Body::from_stream(tokio_stream::iter([dropped])),
                    )
                        .into_response();
                }
                CallResponse::Error => json!({
                    "isError": true, "content": [{"type": "text", "text": "private result fixture"}],
                    "structuredContent": {"path": "private target", "operation": "private operation"}
                }),
            }
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    Json(json!({"jsonrpc": "2.0", "id": request["id"], "result": result})).into_response()
}

fn text(text: &str) -> Value {
    json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})
}

fn call(id: &str, name: &str, arguments: Value) -> Value {
    json!({"type": "function_call", "id": format!("fc_{id}"), "call_id": id, "name": name,
        "arguments": arguments.to_string(), "status": "completed"})
}

async fn model(State(traffic): State<Traffic>, Json(request): Json<Value>) -> Response {
    let tools: Vec<_> = request["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let mcp_tools: Vec<_> = tools
        .iter()
        .copied()
        .filter(|name| name.starts_with("mcp_"))
        .collect();
    let output = if request.to_string().contains("You write titles for chats.") {
        assert!(mcp_tools.is_empty(), "title saw MCP tools: {mcp_tools:?}");
        text(TITLE)
    } else {
        let input = request["input"].as_array().unwrap();
        let user = input
            .iter()
            .rev()
            .find(|item| item["role"] == "user")
            .unwrap()
            .to_string();
        assert!(tools.contains(&"session_list"), "missing chat host tools");
        if let Some((_, expected)) = user.split_once("MCP fixture: google [") {
            let expected: Vec<_> = expected.split_once(']').unwrap().0.split(' ').collect();
            let tools = request["tools"].as_array().unwrap();
            let list = tools.iter().find(|tool| tool["name"] == "mcp_list");
            let list = list.map(Value::to_string).unwrap_or_default();
            for alias in ["alpha", "google-gmail", "google-calendar"] {
                assert_eq!(
                    list.contains(alias),
                    expected.contains(&alias),
                    "{alias}: {list}"
                );
            }
            text(REPLY)
        } else if user.contains("MCP fixture: disabled") {
            assert!(
                mcp_tools.is_empty(),
                "disabled chat saw MCP tools: {mcp_tools:?}"
            );
            text(REPLY)
        } else {
            let (phase, prior_rpc_count) = [
                ("selected", 0),
                ("snapshot-new", 0),
                ("snapshot-previews", 0),
                (SNAPSHOT_MULTI_PHASE, 0),
                ("snapshot-reopened", 4),
                ("repeat", 4),
                ("resumed", 4),
                ("cancel-after-dispatch", 0),
                ("crash-after-dispatch", 0),
                ("drop-after-dispatch", 0),
                ("reported-error", 0),
            ]
            .into_iter()
            .find(|(phase, _)| user.contains(&format!("MCP fixture: {phase}")))
            .unwrap_or_else(|| panic!("unexpected input: {user}"));
            assert_eq!(mcp_tools, ["mcp_list", "mcp_describe", "mcp_call"]);
            let id = |name: &str| format!("{phase}-{name}");
            let output = |name| {
                input
                    .iter()
                    .find(|item| {
                        item["type"] == "function_call_output" && item["call_id"] == id(name)
                    })
                    .map(|item| &item["output"])
            };
            if let Some(output) = output("invoke").filter(|_| phase == SNAPSHOT_MULTI_PHASE) {
                let images = output
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "input_image")
                    .count();
                if images != 2 {
                    // Let the child report the mismatch over SSE instead of dropping the connection.
                    return model_reply(text(&format!(
                        "expected 2 input_image blocks in one MCP result, got {images}"
                    )));
                }
            }
            let result = |name| -> Option<Value> {
                let output = output(name)?;
                let text = if phase.starts_with("snapshot-") && matches!(name, "invoke" | "second")
                {
                    let sizes: &[u32] = match (name, phase) {
                        ("second", _) => &[1],
                        (_, SNAPSHOT_MULTI_PHASE) => &[2, 1],
                        _ => &[2],
                    };
                    let blocks = output.as_array().unwrap();
                    assert_eq!(blocks.len(), 1 + sizes.len());
                    assert_eq!(blocks[0]["type"], "input_text");
                    for (block, &size) in blocks[1..].iter().zip(sizes) {
                        assert_eq!(block["type"], "input_image");
                        let encoded = block["image_url"]
                            .as_str()
                            .unwrap()
                            .strip_prefix("data:image/png;base64,")
                            .unwrap();
                        assert_snapshot_png(&STANDARD.decode(encoded).unwrap(), size);
                    }
                    &blocks[0]["text"]
                } else {
                    output
                };
                Some(serde_json::from_str(text.as_str().unwrap()).unwrap())
            };
            let invoke = |name, revision: &str| {
                let arguments = match name {
                    "unsupported" => r#"{"unsupported":true}"#,
                    "second" => r#"{"second":true}"#,
                    _ => ARGUMENTS,
                };
                call(
                    &id(name),
                    "mcp_call",
                    json!({"server": "alpha", "tool": TOOL,
                        "revision": revision, "arguments_json": arguments}),
                )
            };
            if let Some(outcome) = result("invoke") {
                if phase.starts_with("snapshot-") {
                    assert_eq!(outcome["data"]["text"], json!(["snapshot"]));
                    if matches!(phase, "snapshot-previews" | SNAPSHOT_MULTI_PHASE) {
                        assert_eq!(outcome["data"]["omitted"], json!(["image"]));
                        let description = result("describe").unwrap();
                        let revision = description["data"]["revision"].as_str().unwrap();
                        if phase == "snapshot-previews" {
                            let Some(second) = result("second") else {
                                return model_reply(invoke("second", revision));
                            };
                            assert_eq!(second["data"]["omitted"], json!([]));
                        }
                        let Some(unsupported) = result("unsupported") else {
                            return model_reply(invoke("unsupported", revision));
                        };
                        assert_eq!(unsupported["code"], "ok");
                        assert_eq!(unsupported["data"]["omitted"], json!(["image"]));
                    }
                } else if phase == "selected" {
                    assert_eq!(outcome["code"], "ok", "{outcome}");
                    assert_eq!(outcome["effect"], "applied", "{outcome}");
                    assert_eq!(outcome["data"]["text"], json!(["recorded"]));
                } else if phase == "reported-error" {
                    assert_eq!(outcome["code"], "mcp_tool_error", "{outcome}");
                    assert_eq!(outcome["effect"], "applied", "{outcome}");
                } else if phase == "drop-after-dispatch" {
                    panic!("a lost MCP reply should stop the Run without asking the model again");
                } else {
                    assert_eq!(outcome["code"], "permission_denied", "{outcome}");
                    assert_eq!(outcome["effect"], "none", "{outcome}");
                }
                text(REPLY)
            } else if let Some(description) = result("describe") {
                assert_eq!(description["code"], "ok", "{description}");
                let revision = description["data"]["revision"].as_str().unwrap();
                match (phase, result("stale")) {
                    ("selected", None) => invoke("stale", "old-revision"),
                    (_, stale) => {
                        if let Some(stale) = stale {
                            assert_eq!(stale["code"], "mcp_stale", "{stale}");
                            assert_eq!(stale["effect"], "none", "{stale}");
                        }
                        invoke("invoke", revision)
                    }
                }
            } else if let Some(denial) = result("unselected") {
                assert_eq!(denial["code"], "permission_denied", "{denial}");
                call(
                    &id("describe"),
                    "mcp_describe",
                    json!({"server": "alpha", "tool": TOOL}),
                )
            } else {
                assert_eq!(
                    traffic.lock().unwrap().len(),
                    prior_rpc_count,
                    "eager MCP discovery"
                );
                call(&id("unselected"), "mcp_list", json!({"server": "beta"}))
            }
        }
    };
    model_reply(output)
}

fn model_reply(output: Value) -> Response {
    let event = json!({"type": "response.completed", "response": {
        "id": "fixture", "status": "completed", "model": MODEL, "output": [output],
        "usage": {"input_tokens": 11, "output_tokens": 3}
    }});
    (
        [("content-type", "text/event-stream")],
        format!("event: response.completed\ndata: {event}\n\n"),
    )
        .into_response()
}

fn consent_route(id: &str) -> String {
    format!("/api/chats/{id}/mcp-consent")
}

async fn consent_hint(events: &mut broadcast::Receiver<Event>, id: &str, expected: bool) {
    tokio::time::timeout(WAIT, async {
        loop {
            let event = events.recv().await.unwrap();
            if let Event::McpConsent { chat_id, pending } = &event {
                assert_eq!(
                    serde_json::to_value(&event).unwrap(),
                    json!({"type": "mcp_consent", "chat_id": chat_id, "pending": pending})
                );
                if chat_id == id && *pending == expected {
                    return;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no MCP consent hint with pending={expected}"));
}

async fn review(chats: &Arc<Chats>, home: &Path, id: &str, call: &str) -> Value {
    let (status, headers, body) = request_with(
        chats,
        home,
        "GET",
        &consent_route(id),
        Value::Null,
        true,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers["cache-control"], "no-store");
    let approval = &body["pending"]["approval"];
    let reference: reagent::session_api::McpApprovalRef =
        serde_json::from_value(approval.clone()).unwrap();
    assert_eq!(reference.run.session.session_id, id);
    assert!(!reference.approval_id.is_empty());
    assert!(!reference.run.run_id.is_empty());
    assert!(reference.deadline_at_ms > 0);
    let revision = &body["pending"]["revision"];
    assert!(!revision.as_str().unwrap().is_empty());
    assert_eq!(
        body,
        json!({"pending": {
            "approval": approval,
            "call_id": call,
            "server": "alpha",
            "endpoint": format!("{}/mcp/alpha", env::var(ORIGIN).unwrap()),
            "auth_mode": "anonymous",
            "tool": TOOL,
            "revision": revision,
            "arguments_json": ARGUMENTS,
        }})
    );
    body["pending"].clone()
}

fn decision(request_id: &str, approval: &Value, choice: &str) -> Value {
    json!({"request_id": request_id, "approval": approval, "decision": choice})
}

async fn decide(chats: &Arc<Chats>, home: &Path, uri: &str, body: Value) -> (StatusCode, Value) {
    request(chats, home, "POST", uri, body, true).await
}

async fn assert_idle(chats: &Arc<Chats>, home: &Path, uri: &str) {
    let (status, headers, body) =
        request_with(chats, home, "GET", uri, Value::Null, true, &[]).await;
    assert_eq!((status, body), (StatusCode::OK, json!({"pending": null})));
    assert_eq!(headers["cache-control"], "no-store");
}

#[tokio::test]
async fn selected_chat_requires_consent_for_each_call_and_opening() {
    let traffic = Traffic::default();
    let Some(home) = isolated(
        "mcp_chat_tests::selected_chat_requires_consent_for_each_call_and_opening",
        &traffic,
    )
    .await
    else {
        let traffic = traffic.lock().unwrap();
        let actual: Vec<_> = traffic
            .iter()
            .map(|(alias, rpc)| (alias.as_str(), rpc["method"].as_str().unwrap()))
            .collect();
        let expected: Vec<_> = DISCOVERY
            .into_iter()
            .chain(["tools/call"])
            .chain(DISCOVERY)
            .map(|method| ("alpha", method))
            .collect();
        // Exactly one send for approval (including its retry), none for stale revision,
        // denial, cancellation, bad decisions, or the unselected server.
        assert_eq!(actual, expected);
        assert_eq!(
            traffic[3].1["params"],
            json!({"name": TOOL, "arguments": serde_json::from_str::<Value>(ARGUMENTS).unwrap()})
        );
        return;
    };
    let origin = env::var(ORIGIN).unwrap();
    configure(
        &home,
        json!({"servers": {
            "alpha": {"url": format!("{origin}/mcp/alpha")},
            "beta": {"url": format!("{origin}/mcp/beta")}
        }}),
    );

    let first = chats(&home, &["alpha"]);
    assert_eq!(
        request(&first, &home, "GET", "/api/chats", Value::Null, false)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, bootstrap) = request(&first, &home, "GET", "/api/chats", Value::Null, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bootstrap["chats"], json!([]));
    assert_eq!(bootstrap["mcp_servers"], json!(["alpha"]));
    assert!(!bootstrap.to_string().contains(&origin));
    let id = first.create(None, None).unwrap().id;
    let api = first.test_session(&id);
    let opened = api.get_snapshot().unwrap();
    let notice = opened.mcp_notice.unwrap();
    assert!(
        notice.contains("alpha") && !notice.contains("beta"),
        "{notice}"
    );
    let uri = consent_route(&id);
    let other = first.create(None, None).unwrap().id;
    let other_uri = consent_route(&other);
    assert_idle(&first, &home, &uri).await;
    assert_idle(&first, &home, &other_uri).await;
    assert_eq!(
        request(
            &first,
            &home,
            "GET",
            &consent_route("missing"),
            Value::Null,
            true,
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    let mut events = first.subscribe();
    start_turn(&first, &id, "selected");
    consent_hint(&mut events, &id, true).await;
    let pending = review(&first, &home, &id, "selected-invoke").await;
    let (status, thread) = request(
        &first,
        &home,
        "GET",
        &format!("/api/chats/{id}"),
        Value::Null,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reply = &thread["messages"][1];
    assert_eq!(reply["status"], "pending");
    assert_eq!(reply["text"], "");
    assert!(thread["previews"]
        .as_object()
        .unwrap()
        .values()
        .all(|preview| preview["text"] == ""));
    assert!(!thread.to_string().contains("private review fixture"));
    assert_eq!(
        request(&first, &home, "GET", &uri, Value::Null, false)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    // A settings change cannot displace the owner of a live review.
    assert_eq!(
        first
            .set_mcp_server(&id, "alpha".into(), false)
            .unwrap_err()
            .status,
        409
    );
    let status_uri = format!("{uri}/status");
    let (status, headers, voice_status) =
        request_with(&first, &home, "GET", &status_uri, Value::Null, true, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(voice_status, json!({"enabled": true, "pending": true}));
    let (status, body) = request(
        &first,
        &home,
        "POST",
        &format!("/api/chats/{id}/messages"),
        json!({"request_id": "voice-during-review", "text": "yes", "spoken": true}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "mcp_consent_pending");
    assert_eq!(first.get(&id).unwrap().1.len(), 2);

    let approval = &pending["approval"];
    let run_id = approval["run"]["run_id"].as_str().unwrap();
    let allow = decision("allow", approval, "allow_once");
    assert!(!allow_marker(&home, run_id));
    assert_eq!(
        request(&first, &home, "POST", &uri, allow.clone(), false)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    for origin in ["http://localhost:8081", "https://localhost:8080"] {
        assert_eq!(
            request_with(
                &first,
                &home,
                "POST",
                &uri,
                allow.clone(),
                true,
                &[("origin", origin)],
            )
            .await
            .0,
            StatusCode::FORBIDDEN,
            "cross-origin POST from {origin}"
        );
    }
    assert_eq!(
        decide(&first, &home, &other_uri, allow.clone()).await.0,
        StatusCode::CONFLICT
    );
    let mut wrong_opening = allow.clone();
    wrong_opening["approval"]["run"]["session"]["instance_id"] = json!("wrong-opening");
    let mut tampered = allow.clone();
    tampered["approval"]["approval_id"] = json!("wrong-approval");
    let mut expired = allow.clone();
    expired["approval"]["deadline_at_ms"] = json!(0);
    // Exercise a synthetic expired ref at the HTTP boundary; upstream's short-deadline
    // guard test covers monotonic expiration without waiting 120 seconds here.
    for rejected in [wrong_opening, tampered, expired] {
        let (status, body) = decide(&first, &home, &uri, rejected).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
    }
    assert_eq!(
        request_with(
            &first,
            &home,
            "POST",
            &uri,
            allow.clone(),
            true,
            &[("content-type", "text/plain")],
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let mut extra_arguments = allow.clone();
    extra_arguments["arguments_json"] = json!("{}");
    let mut extra_approval = allow.clone();
    extra_approval["approval"]["tool"] = json!("another_tool");
    for bad in [
        extra_arguments,
        extra_approval,
        decision("allow", approval, "allow_always"),
    ] {
        let (status, body) = decide(&first, &home, &uri, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, _) = decide(&first, &home, &uri, decision("", approval, "allow_once")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!allow_marker(&home, run_id));

    let db = fixture_db(&home);
    db.execute_batch(
        "CREATE TRIGGER fixture_fail_arm BEFORE UPDATE OF mcp_allow_unsettled ON messages
         WHEN NEW.mcp_allow_unsettled = 1
         BEGIN SELECT RAISE(ABORT, 'fixture failed to persist marker'); END;",
    )
    .unwrap();
    assert_eq!(
        decide(&first, &home, &uri, allow.clone()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(review(&first, &home, &id, "selected-invoke").await, pending);
    assert!(!allow_marker(&home, run_id));
    db.execute_batch("DROP TRIGGER fixture_fail_arm").unwrap();

    let (status, headers, receipt) = request_with(
        &first,
        &home,
        "POST",
        &uri,
        allow.clone(),
        true,
        &[("origin", "http://localhost:8080")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(receipt, json!({"receipt": allow}));
    consent_hint(&mut events, &id, false).await;
    finished(&first, &id, 1, "complete").await;
    assert!(!first.get(&id).unwrap().1.last().unwrap().mcp_effect_unknown);
    assert!(!allow_marker(&home, run_id));
    assert_idle(&first, &home, &uri).await;
    assert_eq!(
        request(&first, &home, "GET", &status_uri, Value::Null, true).await,
        (StatusCode::OK, json!({"enabled": true, "pending": false}))
    );
    let (identical_retry, competing_device) = tokio::join!(
        decide(&first, &home, &uri, allow.clone()),
        decide(&first, &home, &uri, decision("competing", approval, "deny")),
    );
    assert_eq!(identical_retry, (StatusCode::OK, receipt));
    assert!(!allow_marker(&home, run_id));
    assert_eq!(competing_device.0, StatusCode::CONFLICT);
    assert_eq!(
        decide(&first, &home, &uri, decision("allow", approval, "deny"))
            .await
            .0,
        StatusCode::CONFLICT
    );

    start_turn(&first, &id, "repeat");
    consent_hint(&mut events, &id, true).await;
    let repeat = review(&first, &home, &id, "repeat-invoke").await;
    for field in ["server", "endpoint", "tool", "revision", "arguments_json"] {
        assert_eq!(repeat[field], pending[field], "{field}");
    }
    assert_ne!(repeat["approval"]["approval_id"], approval["approval_id"]);
    assert_eq!(
        repeat["approval"]["run"]["session"],
        approval["run"]["session"]
    );
    assert_eq!(
        decide(&first, &home, &uri, decision("old", approval, "allow_once"))
            .await
            .0,
        StatusCode::CONFLICT
    );
    let deny = decision("deny", &repeat["approval"], "deny");
    assert_eq!(
        decide(&first, &home, &uri, deny.clone()).await,
        (StatusCode::OK, json!({"receipt": deny}))
    );
    consent_hint(&mut events, &id, false).await;
    finished(&first, &id, 2, "complete").await;
    assert!(!first.get(&id).unwrap().1.last().unwrap().mcp_effect_unknown);
    assert_idle(&first, &home, &uri).await;
    api.close().unwrap();
    first.test_session(&other).close().unwrap();
    drop(first);

    let resumed = chats(&home, &["alpha"]);
    assert_idle(&resumed, &home, &uri).await;
    let mut events = resumed.subscribe();
    start_turn(&resumed, &id, "resumed");
    consent_hint(&mut events, &id, true).await;
    let pending = review(&resumed, &home, &id, "resumed-invoke").await;
    assert_eq!(
        decide(&resumed, &home, &uri, allow).await.0,
        StatusCode::CONFLICT,
        "closed openings must not retain approval receipts"
    );
    let api = resumed.test_session(&id);
    let snapshot = api.get_snapshot().unwrap();
    assert_eq!(snapshot.session.session_id, opened.session.session_id);
    assert_ne!(snapshot.session.instance_id, opened.session.instance_id);
    assert_eq!(snapshot.mcp_notice.as_deref(), Some(notice.as_str()));
    let resumed_instance = snapshot.session.instance_id;
    assert_eq!(
        pending["approval"]["run"]["session"]["instance_id"],
        resumed_instance
    );
    assert_eq!(
        request(
            &resumed,
            &home,
            "POST",
            &format!("/api/chats/{id}/cancel"),
            Value::Null,
            true,
        )
        .await
        .0,
        StatusCode::OK
    );
    consent_hint(&mut events, &id, false).await;
    finished(&resumed, &id, 3, "cancelled").await;
    assert!(
        !resumed
            .get(&id)
            .unwrap()
            .1
            .last()
            .unwrap()
            .mcp_effect_unknown
    );
    assert_idle(&resumed, &home, &uri).await;
    assert_eq!(
        decide(
            &resumed,
            &home,
            &uri,
            decision("cancelled", &pending["approval"], "allow_once"),
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    api.close().unwrap();
    drop(resumed);

    // Removing selection must work despite a broken config, including for old threads.
    configure(&home, json!({"not_a_servers_object": true}));
    let disabled = chats(&home, &[]);
    let (status, bootstrap) =
        request(&disabled, &home, "GET", "/api/chats", Value::Null, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bootstrap["mcp_servers"], json!([]));
    assert_idle(&disabled, &home, &uri).await;
    start_turn(&disabled, &id, "disabled-resume");
    finished(&disabled, &id, 4, "complete").await;
    let api = disabled.test_session(&id);
    let snapshot = api.get_snapshot().unwrap();
    assert!(snapshot.mcp_notice.is_none());
    assert_eq!(snapshot.session.session_id, id);
    assert_ne!(snapshot.session.instance_id, resumed_instance);
    api.close().unwrap();
    let new = disabled.create(None, None).unwrap();
    start_turn(&disabled, &new.id, "disabled-new");
    finished(&disabled, &new.id, 1, "complete").await;
    let api = disabled.test_session(&new.id);
    assert!(api.get_snapshot().unwrap().mcp_notice.is_none());
    api.close().unwrap();
}

#[tokio::test]
async fn invalid_selected_configuration_is_sanitized_on_create_and_resume() {
    let traffic = Traffic::default();
    let Some(home) = isolated(
        "mcp_chat_tests::invalid_selected_configuration_is_sanitized_on_create_and_resume",
        &traffic,
    )
    .await
    else {
        assert!(traffic.lock().unwrap().is_empty());
        return;
    };
    configure(
        &home,
        json!({"servers": {"alpha": {
            "url": "http://fixture-user:fixture-secret@127.0.0.1:1/private-mcp-path"
        }}}),
    );
    let disabled = chats(&home, &[]);
    let id = disabled.create(None, None).unwrap().id;
    disabled.test_session(&id).close().unwrap();
    drop(disabled);

    let invalid = chats(&home, &["alpha"]);
    for (uri, body) in [
        ("/api/chats".into(), Value::Null),
        (
            format!("/api/chats/{id}/messages"),
            json!({"request_id": "rejected", "text": "hello"}),
        ),
    ] {
        let (status, error) = request(&invalid, &home, "POST", &uri, body, true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert_eq!(error["error"], "invalid_argument");
        let message = error["message"].as_str().unwrap();
        assert!(
            message.contains("alpha") && message.contains("userinfo"),
            "{error}"
        );
        for private in [
            "fixture-user",
            "fixture-secret",
            "127.0.0.1",
            "private-mcp-path",
        ] {
            assert!(!error.to_string().contains(private), "{error}");
        }
    }
    assert_eq!(invalid.list().unwrap().len(), 1);
    assert!(invalid.get(&id).unwrap().1.is_empty());
}

#[tokio::test]
async fn registered_read_sends_image_on_create_and_resume_without_review() {
    let traffic = Traffic::default();
    let Some(home) = isolated_with(
        "mcp_chat_tests::registered_read_sends_image_on_create_and_resume_without_review",
        &traffic,
        CallResponse::Snapshot,
        false,
    )
    .await
    else {
        let traffic = traffic.lock().unwrap();
        let calls = traffic
            .iter()
            .filter(|(_, rpc)| rpc["method"] == "tools/call");
        assert_eq!(calls.count(), 2);
        return;
    };
    let origin = env::var(ORIGIN).unwrap();
    configure(
        &home,
        json!({"servers": {"alpha": {
            "url": format!("{origin}/mcp/alpha"), "read_only_tools": [TOOL]
        }}}),
    );
    let first = chats(&home, &["alpha"]);
    let id = first.create(None, None).unwrap().id;
    start_turn(&first, &id, "snapshot-new");
    finished(&first, &id, 1, "complete").await;
    first.test_session(&id).close().unwrap();
    drop(first);

    let reopened = chats(&home, &["alpha"]);
    start_turn(&reopened, &id, "snapshot-reopened");
    finished(&reopened, &id, 2, "complete").await;
    reopened.test_session(&id).close().unwrap();
}

fn assert_no_snapshot_payload(value: &Value, home: &Path) {
    let wire = value.to_string();
    for private in [
        home.to_str().unwrap(),
        "reagent/images",
        "data:image/",
        "iVBORw0KGgo",
        SNAPSHOT_JPEG,
        UNSUPPORTED_SVG,
        SNAPSHOT_PRIVATE,
    ] {
        assert!(!wire.contains(private), "leaked {private:?}: {wire}");
    }
}

fn assert_snapshot_png(png: &[u8], size: u32) {
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(&png[16..20], &size.to_be_bytes(), "PNG width");
    assert_eq!(&png[20..24], &size.to_be_bytes(), "PNG height");
}

#[tokio::test]
async fn mcp_tool_images_stream_and_survive_reopening_without_the_agent_cache() {
    tool_image_roundtrip(
        "mcp_chat_tests::mcp_tool_images_stream_and_survive_reopening_without_the_agent_cache",
        "snapshot-previews",
    )
    .await;
}

#[tokio::test]
#[ignore = "requires re:agent support for multiple images per MCP result"]
async fn mcp_multiple_images_from_one_result_stream_in_order_and_survive_reopen() {
    tool_image_roundtrip(
        "mcp_chat_tests::mcp_multiple_images_from_one_result_stream_in_order_and_survive_reopen",
        SNAPSHOT_MULTI_PHASE,
    )
    .await;
}

async fn tool_image_roundtrip(test: &str, phase: &str) {
    let multiple = phase == SNAPSHOT_MULTI_PHASE;
    let (response, expected_calls) = if multiple {
        (CallResponse::SnapshotMulti, 2)
    } else {
        (CallResponse::SnapshotPreviews, 3)
    };
    let traffic = Traffic::default();
    let Some(home) = isolated_with(test, &traffic, response, false).await else {
        let traffic = traffic.lock().unwrap();
        let calls: Vec<_> = traffic
            .iter()
            .filter(|(_, rpc)| rpc["method"] == "tools/call")
            .collect();
        assert_eq!(calls.len(), expected_calls);
        assert!(calls
            .iter()
            .all(|(server, rpc)| { server == "alpha" && rpc["params"]["name"] == TOOL }));
        return;
    };
    let origin = env::var(ORIGIN).unwrap();
    configure(
        &home,
        json!({"servers": {"alpha": {
            "url": format!("{origin}/mcp/alpha"), "read_only_tools": [TOOL]
        }}}),
    );
    let first = chats(&home, &["alpha"]);
    let id = first.create(None, None).unwrap().id;
    let other = first.create(None, None).unwrap().id;
    let uri = format!("/api/chats/{id}");
    let events = http_request(&first, &home, "GET", "/api/events", Value::Null, true, &[]).await;
    assert_eq!(events.status(), StatusCode::OK);
    assert_eq!(events.headers()["content-type"], "text/event-stream");
    let mut events = events.into_body();
    let (status, sent) = request(
        &first,
        &home,
        "POST",
        &format!("{uri}/messages"),
        json!({"request_id": phase, "text": format!("MCP fixture: {phase}")}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    let reply_id = sent["messages"][1]["id"].as_str().unwrap();
    let (live, complete) = tokio::time::timeout(WAIT, async {
        let mut live = Value::Null;
        loop {
            let frame = events.frame().await.unwrap().unwrap().into_data().unwrap();
            let Some(data) = std::str::from_utf8(&frame)
                .unwrap()
                .trim()
                .strip_prefix("data: ")
            else {
                continue;
            };
            let event: Value = serde_json::from_str(data).unwrap();
            assert_no_snapshot_payload(&event, &home);
            if event["type"] == "activity" && event["message_id"] == reply_id {
                assert_eq!(event["chat_id"], id);
                live = event["activity"].clone();
            }
            if event["type"] == "message" && event["message"]["id"] == reply_id {
                break (live, event["message"].clone());
            }
        }
    })
    .await
    .expect("tool image turn did not complete over SSE");
    drop(events);
    assert_eq!(complete["status"], "complete", "{complete}");
    assert_eq!(complete["text"], REPLY);
    assert_eq!(
        live, complete["activity"],
        "completed without live activity"
    );
    let calls: Vec<_> = live
        .as_array()
        .unwrap()
        .iter()
        .filter(|action| action["tool"] == "mcp_call")
        .collect();
    assert_eq!(calls.len(), expected_calls, "{live}");
    let snapshot = calls[0];
    let unsupported = calls[expected_calls - 1];
    assert_eq!(snapshot["call_id"], format!("{phase}-invoke"));
    assert_eq!(snapshot["state"], "done");
    let source = json!({"server": "alpha", "tool": TOOL});
    assert_eq!(snapshot["image_source"], source);
    assert_eq!(snapshot["image_unavailable"], true); // The SVG was omitted.
    let images = snapshot["images"].as_array().unwrap();
    assert_eq!(images.len(), if multiple { 2 } else { 1 }, "{snapshot}");
    let image_id = images[0]["id"].as_str().unwrap();
    let second_id = if multiple {
        assert_eq!(images[0]["width"], 2);
        assert_eq!(images[0]["height"], 2);
        assert_eq!(images[1]["width"], 1);
        assert_eq!(images[1]["height"], 1);
        images[1]["id"].as_str().unwrap()
    } else {
        assert_eq!(
            images[0],
            json!({
                "id": image_id, "width": 2, "height": 2,
                "label": SNAPSHOT_LABEL, "captured_at_ms": SNAPSHOT_MS,
            })
        );
        let second = calls[1];
        assert_eq!(second["call_id"], format!("{phase}-second"));
        assert_eq!(second["state"], "done");
        assert_eq!(second["image_source"], source);
        let second_id = second["images"][0]["id"].as_str().unwrap();
        assert_eq!(
            second["images"],
            json!([{"id": second_id, "width": 1, "height": 1}])
        );
        assert!(second.get("image_unavailable").is_none());
        second_id
    };
    assert_ne!(image_id, second_id);
    assert_eq!(unsupported["call_id"], format!("{phase}-unsupported"));
    assert_eq!(unsupported["state"], "done");
    assert_eq!(unsupported["image_source"], source);
    assert!(unsupported.get("images").is_none(), "{unsupported}");
    assert_eq!(unsupported["image_unavailable"], true);

    let check_history = async |app: &Arc<Chats>| {
        let (status, thread) = request(app, &home, "GET", &uri, Value::Null, true).await;
        assert_eq!(status, StatusCode::OK, "{thread}");
        assert_no_snapshot_payload(&thread, &home);
        assert_eq!(thread["messages"][1], complete);
    };
    let media = async |app: &Arc<Chats>, chat_id: &str, image_id: &str, signed| {
        let path = format!("/api/chats/{chat_id}/tool-images/{image_id}");
        http_request(app, &home, "GET", &path, Value::Null, signed, &[]).await
    };
    check_history(&first).await;
    assert_eq!(
        media(&first, &id, image_id, false).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        media(&first, &other, image_id, true).await.status(),
        StatusCode::NOT_FOUND
    );
    let mut pngs = Vec::new();
    for (image_id, size) in [(image_id, 2), (second_id, 1)] {
        let response = media(&first, &id, image_id, true).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "image/png");
        assert!(response.headers()["cache-control"]
            .to_str()
            .unwrap()
            .split(',')
            .any(|directive| directive.trim().eq_ignore_ascii_case("no-store")));
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        let png = response.into_body().collect().await.unwrap().to_bytes();
        assert_snapshot_png(&png, size);
        pngs.push((image_id, png));
    }

    finished(&first, &id, 1, "complete").await;
    first.test_session(&id).close().unwrap();
    first.test_session(&other).close().unwrap();
    drop(first);
    let cache = if cfg!(target_os = "macos") {
        "Library/Caches"
    } else {
        "cache"
    };
    fs::remove_dir_all(home.join(cache).join("reagent/images")).unwrap();
    let reopened = chats(&home, &["alpha"]);
    check_history(&reopened).await;
    for (image_id, png) in pngs {
        let image = media(&reopened, &id, image_id, true).await;
        assert_eq!(image.status(), StatusCode::OK);
        assert_eq!(image.into_body().collect().await.unwrap().to_bytes(), png);
    }
    let stored_images = || {
        fixture_db(&home)
            .query_row::<u32, _, _>(
                "SELECT count(*) FROM chat_tool_images WHERE chat_id = ?1",
                [&id],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert_eq!(stored_images(), 2);
    let (status, _) = request(&reopened, &home, "DELETE", &uri, Value::Null, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        media(&reopened, &id, image_id, true).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(stored_images(), 0);
}

#[tokio::test]
async fn server_selection_is_per_chat_and_replaces_live_access() {
    let traffic = Traffic::default();
    let Some(home) = isolated_with(
        "mcp_chat_tests::server_selection_is_per_chat_and_replaces_live_access",
        &traffic,
        CallResponse::Snapshot,
        false,
    )
    .await
    else {
        assert_one_dispatch(&traffic);
        return;
    };
    let origin = env::var(ORIGIN).unwrap();
    configure(
        &home,
        json!({"servers": {
            "alpha": {"url": format!("{origin}/mcp/alpha"), "read_only_tools": [TOOL]},
            "beta": {"url": format!("{origin}/mcp/beta")}
        }}),
    );
    let first = chats(&home, &["alpha", "beta"]);
    let (status, body) = request(
        &first,
        &home,
        "POST",
        "/api/chats",
        json!({"mcp_disabled": ["alpha", "beta"]}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = body["chat"]["id"].as_str().unwrap();
    start_turn(&first, id, "disabled-new");
    finished(&first, id, 1, "complete").await;
    let other = first.create(None, None).unwrap().id;
    let uri = format!("/api/chats/{id}/mcp-servers");
    let enable = json!({"server": "alpha", "enabled": true});
    let (status, body) = request(&first, &home, "POST", &uri, enable, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["chat"]["mcp_disabled"], json!(["beta"]));
    // The fixture probes beta first: no request may reach that server.
    start_turn(&first, id, "snapshot-new");
    finished(&first, id, 2, "complete").await;
    assert!(first.set_mcp_server(id, "unknown".into(), true).is_err());
    first.set_mcp_server(id, "alpha".into(), false).unwrap();
    assert_eq!(first.chat_servers(&other).unwrap(), ["alpha", "beta"]);
    start_turn(&first, id, "disabled-again");
    finished(&first, id, 3, "complete").await;
    first.test_session(id).close().unwrap();
    first.test_session(&other).close().unwrap();
    drop(first);

    let reopened = chats(&home, &["alpha", "beta"]);
    start_turn(&reopened, id, "disabled-reopened");
    finished(&reopened, id, 4, "complete").await;
    reopened.test_session(id).close().unwrap();
}

#[tokio::test]
async fn google_servers_reach_open_and_new_chats_but_mail_waits_to_be_turned_on() {
    use crate::google::tests::{connected, signed_in};
    let traffic = Traffic::default();
    let Some(home) = isolated(
        "mcp_chat_tests::google_servers_reach_open_and_new_chats_but_mail_waits_to_be_turned_on",
        &traffic,
    )
    .await
    else {
        assert!(traffic.lock().unwrap().is_empty(), "reached an MCP server");
        return;
    };
    let origin = env::var(ORIGIN).unwrap();
    configure(
        &home,
        json!({"servers": {"alpha": {"url": format!("{origin}/mcp/alpha")}}}),
    );
    let google = connected(&home, &["google-calendar"]);
    let chats = chats_with(&home, &["alpha"], Some(google));
    let id = chats.create(None, None).unwrap().id;
    let turn = |id: &str, n: usize, servers: &str| {
        start_turn(&chats, id, &format!("google [{servers}] {id} {n}"));
    };
    turn(&id, 1, "alpha google-calendar");
    finished(&chats, &id, 1, "complete").await;

    // Mail is added while the chat is open: it stays off there until the user turns it on.
    let both = || signed_in(&["google-gmail", "google-calendar"]);
    chats.connect_google(both()).unwrap();
    turn(&id, 2, "alpha google-calendar");
    finished(&chats, &id, 2, "complete").await;
    chats
        .set_mcp_server(&id, "google-gmail".into(), true)
        .unwrap();
    turn(&id, 3, "alpha google-gmail google-calendar");
    finished(&chats, &id, 3, "complete").await;

    // A new chat starts without mail, unless its creator says otherwise.
    let new = chats.create(None, None).unwrap();
    assert_eq!(new.mcp_disabled, ["google-gmail"]);
    turn(&new.id, 1, "alpha google-calendar");
    finished(&chats, &new.id, 1, "complete").await;
    let chosen = chats.create_with_mcp(None, None, Some(vec![])).unwrap();
    turn(&chosen.id, 1, "alpha google-gmail google-calendar");
    finished(&chats, &chosen.id, 1, "complete").await;

    // Connecting less takes a server away from an open chat with its next message.
    chats.connect_google(signed_in(&["google-gmail"])).unwrap();
    turn(&id, 4, "alpha google-gmail");
    finished(&chats, &id, 4, "complete").await;
    for id in [&id, &new.id, &chosen.id] {
        chats.test_session(id).close().unwrap();
    }
}

fn configure_fixture(home: &Path) {
    let origin = env::var(ORIGIN).unwrap();
    configure(
        home,
        json!({"servers": {"alpha": {"url": format!("{origin}/mcp/alpha")}}}),
    );
}

fn assert_one_dispatch(traffic: &Traffic) {
    let traffic = traffic.lock().unwrap();
    assert_eq!(
        traffic
            .iter()
            .map(|(_, rpc)| rpc["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        DISCOVERY
            .into_iter()
            .chain(["tools/call"])
            .collect::<Vec<_>>()
    );
}

async fn approve_fixture(
    chats: &Arc<Chats>,
    home: &Path,
    id: &str,
    phase: &str,
) -> broadcast::Receiver<Event> {
    let mut events = chats.subscribe();
    start_turn(chats, id, phase);
    consent_hint(&mut events, id, true).await;
    let pending = review(chats, home, id, &format!("{phase}-invoke")).await;
    let body = decision("fixture-allow", &pending["approval"], "allow_once");
    let uri = consent_route(id);
    let (status, receipt) = decide(chats, home, &uri, body.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt, json!({"receipt": body}));
    assert_eq!(
        decide(chats, home, &uri, body).await,
        (StatusCode::OK, receipt)
    );
    events
}

async fn wait_for_dispatch(chats: &Arc<Chats>, home: &Path, id: &str) {
    tokio::time::timeout(WAIT, async {
        while !home.join(DISPATCHED).exists() || chats.get(id).unwrap().0.title.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("approved call did not reach the fixture or title did not settle");
    let (_, messages) = chats.get(id).unwrap();
    let reply = messages.last().unwrap();
    assert_eq!(reply.status, "pending");
    assert!(!reply.mcp_effect_unknown);
    assert!(allow_marker(home, &reply.id));
}

#[tokio::test]
async fn cancelled_after_dispatch_keeps_uncertainty_on_reload() {
    let traffic = Traffic::default();
    let Some(home) = isolated_with(
        "mcp_chat_tests::cancelled_after_dispatch_keeps_uncertainty_on_reload",
        &traffic,
        CallResponse::Hold,
        false,
    )
    .await
    else {
        assert_one_dispatch(&traffic);
        return;
    };
    configure_fixture(&home);
    let first = chats(&home, &["alpha"]);
    let id = first.create(None, None).unwrap().id;
    let mut events = approve_fixture(&first, &home, &id, "cancel-after-dispatch").await;
    wait_for_dispatch(&first, &home, &id).await;
    first.cancel(&id).unwrap();
    finished(&first, &id, 1, "cancelled").await;
    let reply = tokio::time::timeout(WAIT, async {
        loop {
            if let Event::Message { message } = events.recv().await.unwrap() {
                break message;
            }
        }
    })
    .await
    .unwrap();
    assert!(reply.mcp_effect_unknown);
    assert!(!allow_marker(&home, &reply.id));
    let action = reply
        .activity
        .iter()
        .find(|a| a.tool == "mcp_call")
        .unwrap();
    assert_eq!(action.state, "failed");
    assert_eq!(
        action.error.as_deref(),
        Some("The server may have acted. Check it before trying again.")
    );
    first.test_session(&id).close().unwrap();
    drop(first);

    let reopened = chats(&home, &[]);
    let (status, thread) = request(
        &reopened,
        &home,
        "GET",
        &format!("/api/chats/{id}"),
        Value::Null,
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(thread["messages"][1], serde_json::to_value(reply).unwrap());
    assert!(!thread.to_string().contains("private review fixture"));
}

#[tokio::test]
async fn crash_after_dispatch_preserves_uncertainty_without_replay() {
    let traffic = Traffic::default();
    let Some(home) = isolated_with(
        "mcp_chat_tests::crash_after_dispatch_preserves_uncertainty_without_replay",
        &traffic,
        CallResponse::Hold,
        true,
    )
    .await
    else {
        assert_one_dispatch(&traffic);
        return;
    };
    let recovery = home.join(CRASHED_CHAT);
    if !recovery.exists() {
        configure_fixture(&home);
        let first = chats(&home, &["alpha"]);
        let id = first.create(None, None).unwrap().id;
        let _events = approve_fixture(&first, &home, &id, "crash-after-dispatch").await;
        wait_for_dispatch(&first, &home, &id).await;
        fs::write(recovery, id).unwrap();
        // Exit without awaiting or cancelling the live Run and without dropping the opening.
        std::process::exit(CRASH_EXIT);
    }

    let id = fs::read_to_string(recovery).unwrap();
    let reopened = chats(&home, &[]);
    let (_, messages) = reopened.get(&id).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].status, "interrupted");
    assert!(messages[1].mcp_effect_unknown);
    assert!(!allow_marker(&home, &messages[1].id));
    assert!(reopened.pending_mcp_call(&id).unwrap().is_none());
    // An explicit new message opens and recovers the checkpoint but cannot replay the old call.
    start_turn(&reopened, &id, "disabled-resume");
    finished(&reopened, &id, 2, "complete").await;
    assert!(reopened.get(&id).unwrap().1[1].mcp_effect_unknown);
    reopened.test_session(&id).close().unwrap();
}

#[tokio::test]
async fn dropped_reply_records_uncertainty_without_replay() {
    let traffic = Traffic::default();
    let Some(home) = isolated_with(
        "mcp_chat_tests::dropped_reply_records_uncertainty_without_replay",
        &traffic,
        CallResponse::DropReply,
        false,
    )
    .await
    else {
        assert_one_dispatch(&traffic);
        return;
    };
    configure_fixture(&home);
    let first = chats(&home, &["alpha"]);
    let id = first.create(None, None).unwrap().id;
    let _events = approve_fixture(&first, &home, &id, "drop-after-dispatch").await;
    finished(&first, &id, 1, "failed").await;
    first.test_session(&id).close().unwrap();
    drop(first);

    let reopened = chats(&home, &[]);
    let (_, messages) = reopened.get(&id).unwrap();
    let reply = &messages[1];
    assert_eq!(reply.status, "failed");
    assert!(reply.mcp_effect_unknown);
    assert!(!allow_marker(&home, &reply.id));
}

#[tokio::test]
async fn reported_tool_error_surfaces_possible_change_without_review_data() {
    let traffic = Traffic::default();
    let Some(home) = isolated_with(
        "mcp_chat_tests::reported_tool_error_surfaces_possible_change_without_review_data",
        &traffic,
        CallResponse::Error,
        false,
    )
    .await
    else {
        assert_one_dispatch(&traffic);
        return;
    };
    configure_fixture(&home);
    let first = chats(&home, &["alpha"]);
    let id = first.create(None, None).unwrap().id;
    let _events = approve_fixture(&first, &home, &id, "reported-error").await;
    finished(&first, &id, 1, "complete").await;
    first.test_session(&id).close().unwrap();
    drop(first);

    let reopened = chats(&home, &[]);
    let (_, messages) = reopened.get(&id).unwrap();
    let reply = &messages[1];
    assert!(!reply.mcp_effect_unknown);
    let action = reply
        .activity
        .iter()
        .find(|a| a.tool == "mcp_call")
        .unwrap();
    assert_eq!(action.state, "failed");
    assert_eq!(
        action.error.as_deref(),
        Some("The server reported an error and may have changed remote state.")
    );
    assert!(action.target.is_none() && action.operation.is_none());
    let wire = serde_json::to_string(reply).unwrap();
    let database = fs::read(home.join("covalent.db")).unwrap();
    for private in [
        "private review fixture",
        "private result fixture",
        "private target",
        "private operation",
    ] {
        assert!(!wire.contains(private));
        assert!(!database
            .windows(private.len())
            .any(|bytes| bytes == private.as_bytes()));
    }
}
