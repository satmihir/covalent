use super::*;
use crate::access::Token;
use crate::chats::{Chats, Event, Launch};
use crate::store::Store;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Form, Json, Router};
use http_body_util::BodyExt;
use std::collections::{HashMap, VecDeque};
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

const GMAIL: &str = "https://www.googleapis.com/auth/gmail.readonly";
const CALENDAR: &str = "https://www.googleapis.com/auth/calendar.readonly";
const TOKEN: &str = "offline-covalent-test-token-0123456789";
const HOST: &str = "covalent.example.ts.net";

/// Fake answers as Google's token and revoke endpoints would and records each form it is sent.
#[derive(Clone, Default)]
struct Fake {
    forms: Arc<Mutex<Vec<HashMap<String, String>>>>,
    answers: Arc<Mutex<VecDeque<(u16, Value)>>>,
}

impl Fake {
    fn will(&self, status: u16, answer: Value) {
        self.answers.lock().unwrap().push_back((status, answer));
    }

    fn forms(&self) -> Vec<HashMap<String, String>> {
        self.forms.lock().unwrap().clone()
    }
}

async fn answer(
    State(fake): State<Fake>,
    Form(form): Form<HashMap<String, String>>,
) -> (StatusCode, Json<Value>) {
    fake.forms.lock().unwrap().push(form);
    let (status, answer) = fake.answers.lock().unwrap().pop_front().expect("answer");
    (StatusCode::from_u16(status).unwrap(), Json(answer))
}

fn client() -> Client {
    Client {
        id: "client-id".into(),
        secret: "client-secret".into(),
    }
}

async fn google(data: &Path) -> (Arc<Google>, Fake) {
    let fake = Fake::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/token", post(answer))
        .route("/revoke", post(answer))
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let endpoints = Endpoints {
        authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
        token: format!("{origin}/token"),
        revoke: format!("{origin}/revoke"),
    };
    let google = Google::open_at(data, client(), endpoints).unwrap();
    (google, fake)
}

/// Connected is a Google signed in for `aliases`, whose servers are never reached.
pub fn connected(data: &Path, aliases: &[&str]) -> Arc<Google> {
    save(&data.join("google.json"), &grant(aliases)).unwrap();
    Google::open(data, client()).unwrap()
}

/// Signed_in is a finished sign-in for `aliases`.
pub fn signed_in(aliases: &[&str]) -> Signed {
    Signed {
        grant: grant(aliases),
        access: access("access"),
    }
}

fn grant(aliases: &[&str]) -> Grant {
    Grant {
        refresh_token: "refresh".into(),
        email: Some("person@example.com".into()),
        services: aliases.iter().map(|a| (*a).to_owned()).collect(),
        expired: false,
    }
}

fn access(token: &str) -> Access {
    Access {
        token: token.into(),
        until: SystemTime::now() + Duration::from_secs(3600),
    }
}

fn tokens(access: &str, scope: &str) -> Value {
    let claims = URL_SAFE_NO_PAD.encode(r#"{"email":"person@example.com"}"#);
    json!({"access_token": access, "expires_in": 3599, "refresh_token": "refresh",
        "scope": scope, "id_token": format!("e30.{claims}.sig")})
}

/// Ask runs work that calls Google where such calls may block.
async fn ask<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}

async fn call(
    chats: &Arc<Chats>,
    method: &str,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(uri);
    request = request.header("host", HOST);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let web = Path::new("/nonexistent");
    let app = crate::http::router(
        chats.clone(),
        None,
        web,
        &[HOST.into()],
        Token(TOKEN.into()),
    );
    let response = app.oneshot(request.body(body).unwrap()).await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store", "{uri}");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_connects_google_from_any_browser_and_disconnecting_revokes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (google, fake) = google(dir.path()).await;
    let store = Store::open(&dir.path().join("covalent.db")).unwrap();
    store.create_chat("old", "m", "", None, 1).unwrap();
    let launch = Launch {
        model: None,
        effort: None,
        title_model: None,
        title_effort: None,
        scripted: None,
        data: dir.path().into(),
        images: false,
        mcp_servers: vec!["home".into()],
        google: Some(google.clone()),
    };
    let chats = Chats::new(store, launch);
    let mut events = chats.subscribe();
    let cookie = format!("covalent_token={TOKEN}");
    let origin = format!("https://{HOST}");
    let page = [("cookie", cookie.as_str()), ("origin", origin.as_str())];
    let uri = "/api/connections/google";
    let pick = json!({"services": ["google-gmail", "google-calendar"]});

    // Only Covalent's own signed-in page can start or end a sign-in.
    let elsewhere = [
        ("cookie", cookie.as_str()),
        ("origin", "https://evil.example"),
    ];
    for (method, body) in [("POST", Some(pick.clone())), ("DELETE", None)] {
        for headers in [&elsewhere[..], &page[1..], &page[..1]] {
            let (status, _) = call(&chats, method, uri, body.clone(), headers).await;
            assert!(status.is_client_error(), "{method} {headers:?}: {status}");
        }
    }
    for bad in [
        json!([]),
        json!(["google-gmail", "home"]),
        json!(["google-gmail", "google-gmail"]),
    ] {
        let body = Some(json!({"services": bad}));
        assert_eq!(call(&chats, "POST", uri, body, &page).await.0, 400);
    }

    let (status, body) = call(&chats, "POST", uri, Some(pick), &page).await;
    assert_eq!(status, 200, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    let url = reqwest::Url::parse(body["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    let asked: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let redirect = format!("https://{HOST}{CALLBACK}");
    assert_eq!(asked["redirect_uri"], redirect);
    assert_eq!(asked["scope"], format!("openid email {GMAIL} {CALENDAR}"));
    assert_eq!(asked["access_type"], "offline");
    assert!(!url.as_str().contains("client-secret"));

    // Safari comes back from Google without Covalent's cookie; a wrong state gets nowhere.
    let forged = format!("{CALLBACK}?state=forged&code=c");
    let (status, page_text) = call(&chats, "GET", &forged, None, &[]).await;
    assert_eq!(status, 400);
    assert!(page_text.contains("Google is not connected"));
    let odd = format!("{CALLBACK}?error=%3Cscript%3E");
    assert!(!call(&chats, "GET", &odd, None, &[])
        .await
        .1
        .contains("script"));
    assert!(fake.forms().is_empty());
    assert_eq!(chats.mcp_servers(), ["home"]);

    fake.will(200, tokens("first", &format!("openid {GMAIL} {CALENDAR}")));
    let back = format!("{CALLBACK}?state={}&code=the-code", asked["state"]);
    let (status, page_text) = call(&chats, "GET", &back, None, &[]).await;
    assert_eq!(status, 200, "{page_text}");
    assert!(page_text.contains("Google is connected"));
    let form = fake.forms().pop().unwrap();
    assert_eq!(form["code"], "the-code");
    assert_eq!(form["redirect_uri"], redirect);
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"])),
        asked["code_challenge"]
    );
    assert_eq!(
        call(&chats, "GET", &back, None, &[]).await.0,
        400,
        "used once"
    );
    assert!(matches!(events.try_recv().unwrap(), Event::Connections));

    // Mail stays off in the chat that was already there, and in new ones until turned on.
    assert_eq!(
        chats.mcp_servers(),
        ["home", "google-gmail", "google-calendar"]
    );
    assert_eq!(
        chats.chat_servers("old").unwrap(),
        ["home", "google-calendar"]
    );
    assert_eq!(chats.mcp_opt_in(), ["google-gmail"]);

    let kept = dir.path().join("google.json");
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let (_, body) = call(&chats, "GET", "/api/connections", None, &page).await;
    for secret in ["first", "refresh", "client-secret", "client-id"] {
        assert!(!body.contains(secret), "{body}");
    }
    let shown: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(shown["google"]["state"], "connected");
    assert_eq!(shown["google"]["email"], "person@example.com");
    assert_eq!(shown["google"]["redirect"], redirect);

    // The user turns mail on in that chat; signing in again leaves their choice alone.
    chats
        .set_mcp_server("old", "google-gmail".into(), true)
        .unwrap();
    chats.connect_google(signed_in(&["google-gmail"])).unwrap();
    assert_eq!(chats.chat_servers("old").unwrap(), ["home", "google-gmail"]);

    fake.will(200, json!({}));
    let (status, body) = call(&chats, "DELETE", uri, None, &page).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, r#"{"revoked":true}"#)
    );
    assert_eq!(fake.forms().pop().unwrap()["token"], "refresh");
    assert!(!kept.exists());
    assert_eq!(chats.mcp_servers(), ["home"]);
    let refused = ask(move || google.token("google-gmail", None)).await;
    assert_eq!(refused.unwrap_err(), NOT_CONNECTED);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_what_was_allowed_on_googles_page_is_connected() {
    let dir = tempfile::tempdir().unwrap();
    let (google, fake) = google(dir.path()).await;
    let state = |google: &Google| {
        let picked = vec!["google-gmail".into(), "google-calendar".into()];
        let url = google
            .begin(picked, "http://localhost/back".into())
            .unwrap();
        let url = reqwest::Url::parse(&url).unwrap();
        let state = url.query_pairs().find(|(name, _)| name == "state");
        state.unwrap().1.into_owned()
    };
    let finish = |state: String| {
        let google = google.clone();
        ask(move || google.finish(&state, "code"))
    };
    fake.will(200, tokens("a", &format!("openid email {CALENDAR}")));
    let signed = finish(state(&google)).await.ok().unwrap();
    assert_eq!(signed.grant.services, ["google-calendar"]);

    fake.will(200, tokens("a", "openid email"));
    assert!(finish(state(&google))
        .await
        .err()
        .unwrap()
        .contains("nothing is connected"));

    let mut brief = tokens("a", CALENDAR);
    brief.as_object_mut().unwrap().remove("refresh_token");
    fake.will(200, brief);
    assert!(finish(state(&google))
        .await
        .err()
        .unwrap()
        .contains("stay signed in"));

    fake.will(
        401,
        json!({"error": "invalid_client", "error_description": "x"}),
    );
    let refused = finish(state(&google)).await.err().unwrap();
    assert!(refused.contains("(invalid_client)"), "{refused}");
    assert!(!dir.path().join("google.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_is_reused_until_it_ages_or_is_refused_and_an_ended_sign_in_says_so() {
    let dir = tempfile::tempdir().unwrap();
    save(
        &dir.path().join("google.json"),
        &grant(&["google-calendar"]),
    )
    .unwrap();
    let (google, fake) = google(dir.path()).await;
    let token = |rejected: Option<&'static str>| {
        let google = google.clone();
        ask(move || google.token("google-calendar", rejected))
    };
    fake.will(200, json!({"access_token": "first", "expires_in": 3599}));
    assert_eq!(token(None).await.unwrap(), "first");
    assert_eq!(fake.forms()[0]["refresh_token"], "refresh");
    assert_eq!(token(None).await.unwrap(), "first");
    // A chat that was refused an older token gets the current one, not another refresh.
    assert_eq!(token(Some("older")).await.unwrap(), "first");
    assert_eq!(fake.forms().len(), 1);

    // This one has too little life left to be used twice.
    fake.will(200, json!({"access_token": "second", "expires_in": 60}));
    assert_eq!(token(Some("first")).await.unwrap(), "second");
    fake.will(503, json!("busy"));
    let failed = token(None).await.unwrap_err();
    assert!(failed.contains("(HTTP 503)"), "{failed}");
    fake.will(200, json!({"access_token": "third", "expires_in": 3599}));
    assert_eq!(token(None).await.unwrap(), "third");

    fake.will(400, json!({"error": "invalid_grant"}));
    assert_eq!(token(Some("third")).await.unwrap_err(), EXPIRED);
    assert_eq!(token(None).await.unwrap_err(), EXPIRED);
    assert_eq!(fake.forms().len(), 5, "an ended sign-in is not tried again");
    let reopened = Google::open(dir.path(), client()).unwrap();
    assert_eq!(status(Some(&reopened), "")["state"], "expired");
    let other = google.clone();
    let other = ask(move || other.token("google-gmail", None)).await;
    assert_eq!(other.unwrap_err(), NOT_CONNECTED);
}

#[test]
fn a_damaged_sign_in_is_reported_without_its_contents() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("google.json"), "private-token").unwrap();
    let error = Google::open(dir.path(), client()).err().unwrap();
    assert!(error.contains("google.json") && !error.contains("private-token"));
}

/// Live asks Google's own servers for their tools, with no credential, and checks that each
/// still has the ones Covalent offers. Run it with `--ignored` after changing SERVICES.
#[test]
#[ignore = "reaches Google"]
fn live_every_offered_tool_still_exists_and_is_marked_read_only() {
    let client = reqwest::blocking::Client::new();
    for service in SERVICES {
        let answer: Value = client
            .post(service.url)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-11-25")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let tools = answer["result"]["tools"].as_array().unwrap();
        for name in service.tools {
            let tool = tools.iter().find(|t| t["name"] == **name);
            let tool = tool.unwrap_or_else(|| panic!("{} lacks {name}", service.alias));
            assert_eq!(tool["annotations"]["readOnlyHint"], true, "{name}");
        }
    }
}
