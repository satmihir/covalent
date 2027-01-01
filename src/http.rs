mod jobs;

use crate::access::{self, Token};
use crate::attach::Attach;
use crate::chats::{Chats, Failure, Reply};
use crate::personalization::Personalization;
use crate::speech::{self, Voice};
use axum::body::{Body, Bytes};
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, FromRef, FromRequest, Path, Query, Request, State};
use axum::http::{header, uri::Authority, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{any, delete, get, post, put};
use axum::{Form, Json, Router};
use reagent::session_api::{McpApprovalRef, McpDecision, RunRef, SessionRef};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::Arc;
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};
use tokio_stream::{Stream, StreamExt};
use tower_http::services::{ServeDir, ServeFile};

/// RECORDING caps one dictated turn, several minutes of compressed speech.
const RECORDING: usize = 10 * 1024 * 1024;
/// MCP consent accepts only a decision and approval reference, never tool arguments.
const MCP_CONSENT_BODY: usize = 4 * 1024;

/// App is what handlers share: the chats, voice when an OpenAI key is configured, and the
/// access token.
#[derive(Clone)]
struct App {
    chats: Arc<Chats>,
    attach: Arc<Attach>,
    voice: Option<Voice>,
    token: Token,
}

impl FromRef<App> for Arc<Attach> {
    fn from_ref(app: &App) -> Self {
        app.attach.clone()
    }
}

impl FromRef<App> for Token {
    fn from_ref(app: &App) -> Self {
        app.token.clone()
    }
}

impl FromRef<App> for Arc<Chats> {
    fn from_ref(app: &App) -> Self {
        app.chats.clone()
    }
}

impl FromRef<App> for Arc<crate::push::Push> {
    fn from_ref(app: &App) -> Self {
        app.chats.push().clone()
    }
}

/// Router serves the JSON API under `/api` and the built frontend from `web` for every other path.
/// It answers requests addressed to this machine's loopback names and to `hosts`, and of those
/// only the ones that carry `token`.
pub fn router(
    chats: Arc<Chats>,
    voice: Option<Voice>,
    web: &std::path::Path,
    hosts: &[String],
    token: Token,
) -> Router {
    let frontend = ServeDir::new(web).fallback(ServeFile::new(web.join("index.html")));
    let admission = middleware::from_fn_with_state(token.clone(), signed_in);
    let incognito = middleware::from_fn_with_state(chats.clone(), incognito_guard);
    let locality = middleware::from_fn_with_state(
        hosts
            .iter()
            .map(|h| h.to_ascii_lowercase())
            .collect::<Arc<[String]>>(),
        local,
    );
    let consent = Router::new()
        .route(
            "/api/chats/{id}/mcp-servers",
            post(set_mcp_server)
                .route_layer(DefaultBodyLimit::max(MCP_CONSENT_BODY))
                .route_layer(middleware::from_fn_with_state(
                    token.clone(),
                    mcp_same_origin,
                )),
        )
        .route(
            "/api/chats/{id}/mcp-consent",
            get(pending_mcp_call).merge(
                post(resolve_mcp_call)
                    .route_layer(DefaultBodyLimit::max(MCP_CONSENT_BODY))
                    .route_layer(middleware::from_fn_with_state(
                        token.clone(),
                        mcp_same_origin,
                    )),
            ),
        )
        .route(
            "/api/chats/{id}/mcp-consent/status",
            get(mcp_consent_status),
        )
        .route("/api/connections", get(connections))
        .route(
            "/api/connections/google",
            post(connect_google)
                .delete(disconnect_google)
                .route_layer(DefaultBodyLimit::max(MCP_CONSENT_BODY))
                .route_layer(middleware::from_fn_with_state(
                    token.clone(),
                    mcp_same_origin,
                )),
        )
        .layer(incognito.clone())
        .layer(admission.clone())
        .layer(locality.clone())
        // Also mark host, auth, method and extractor rejections as uncacheable.
        .layer(middleware::from_fn(no_store));
    // Google sends back whichever browser signed in, which for the iPhone app is Safari, where
    // Covalent may have no cookie. The sign-in's one-time state admits it instead.
    let callback = Router::new()
        .route(crate::google::CALLBACK, get(google_callback))
        .layer(locality.clone())
        .layer(middleware::from_fn(no_store));
    Router::new()
        .route("/api/voice", get(voice_available))
        .route(
            "/api/transcribe",
            post(transcribe).layer(DefaultBodyLimit::max(RECORDING)),
        )
        .route("/api/listen", get(listen))
        .route("/api/chats/{id}/messages/{message}/speech", get(speak))
        .route("/api/images/{name}", get(image))
        .route("/api/chats/{id}/tool-images/{image}", get(tool_image))
        .route("/api/chats/{id}/files", get(files))
        .route(
            "/api/chats/{id}/files/{*path}",
            get(file)
                .put(upload)
                .layer(DefaultBodyLimit::max(crate::files::MAX_UPLOAD)),
        )
        .route("/api/models", get(models))
        .route(
            "/api/personalization",
            get(personalization).put(set_personalization),
        )
        .route("/api/memory", get(memory))
        .route("/api/memory/{id}", put(edit_memory).delete(forget))
        .route("/api/memory/{id}/undo", post(undo_memory))
        .route("/api/notes", get(notes))
        .route("/api/notes/{id}", delete(remove_note))
        .route("/api/history/search", post(search_memory))
        .route("/api/history/forget", post(forget_turns))
        .route("/api/chats", get(list).post(create))
        .route("/api/chats/{id}", get(chat).delete(delete_chat))
        .route("/api/coding-status", get(coding_status))
        .route("/api/chats/{id}/coding-replies/{notice}", get(coding_reply))
        .route("/api/chats/{id}/messages", post(send))
        .route("/api/chats/{id}/fork", post(fork))
        .route("/api/chats/{id}/widgets/{widget}/responses", post(respond))
        .route("/api/chats/{id}/cancel", post(cancel))
        .merge(jobs::routes())
        .merge(crate::push::routes())
        .route("/api/chats/{id}/model", post(switch_model))
        .route("/api/chats/{id}/archive", post(archive))
        .route("/api/events", get(events))
        .route("/api/coding-sessions/{id}/events", get(session_events))
        .route("/api/coding-sessions/{id}/messages", post(session_send))
        .route(
            "/api/coding-sessions/{id}/approvals/{approval}",
            post(session_approval),
        )
        .route("/login", get(login_page).post(login))
        .route("/api", any(api_not_found))
        .route("/api/", any(api_not_found))
        .route("/api/{*path}", any(api_not_found))
        .fallback_service(frontend)
        // The later layer runs first: a request from another site is refused before its
        // token is looked at, and an incognito chat is looked up only for one signed in.
        .layer(incognito)
        .layer(admission)
        .layer(locality)
        .merge(consent)
        .merge(callback)
        .with_state(App {
            attach: Attach::new(chats.coding().clone()),
            chats,
            voice,
            token,
        })
}

/// Incognito_guard keeps requests about an incognito chat, live or ended, to what such a chat
/// can do: read it, send to it, stop its reply, read a reply aloud and end it. Everything else is
/// refused before any handler, so no route can reach the store, files, memory or a saved
/// Session for one. Each of its responses is marked uncacheable.
async fn incognito_guard(
    State(chats): State<Arc<Chats>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_owned();
    let Some(rest) = path.strip_prefix("/api/chats/") else {
        return next.run(request).await;
    };
    let (id, tail) = rest.split_once('/').unwrap_or((rest, ""));
    if !chats.incognito_known(id) {
        return next.run(request).await;
    }
    let method = request.method().as_str().to_owned();
    let parts: Vec<&str> = tail.split('/').collect();
    let mut response = match (method.as_str(), parts.as_slice()) {
        ("GET", [""]) | ("DELETE", [""]) | ("POST", ["messages"]) | ("POST", ["cancel"]) => {
            next.run(request).await
        }
        ("GET", ["messages", _, "speech"]) => next.run(request).await,
        // The iPhone app and the page ask about MCP reviews in every chat; there are none here.
        ("GET", ["mcp-consent"]) => Json(json!({"pending": null})).into_response(),
        ("GET", ["mcp-consent", "status"]) => {
            Json(json!({"enabled": false, "pending": false})).into_response()
        }
        _ if !chats.is_incognito(id) => Failure::new(
            410,
            "incognito_ended",
            "This incognito chat has ended. Nothing of it was saved.",
        )
        .into_response(),
        _ => Failure::new(
            403,
            "incognito_unsupported",
            "Incognito chats take only typed or spoken messages.",
        )
        .into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn api_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error": "not_found", "message": "API endpoint not found."})),
    )
        .into_response()
}

/// Local refuses a request a browser addressed to, or sent from, any site but this machine
/// and the extra names Covalent was given, so a web page can neither point its own name at
/// Covalent nor post to it from elsewhere. Browsers always send Host, and Origin on a
/// cross-site post; a request without them did not come from a page.
async fn local(State(hosts): State<Arc<[String]>>, request: Request, next: Next) -> Response {
    if addressed_here(request.headers(), &hosts) {
        return next.run(request).await;
    }
    let body = json!({"error": "forbidden", "message": "Covalent answers only this machine."});
    (StatusCode::FORBIDDEN, Json(body)).into_response()
}

/// Signed_in refuses a request that carries no access token: the API with an error, anything
/// else by sending the browser to the sign-in page. The login page and install assets are exempt.
/// This machine's own requests are not, because behind a proxy every request arrives as one of them.
async fn signed_in(State(token): State<Token>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if matches!(
        path,
        "/login"
            | "/manifest.webmanifest"
            | "/icon-192.png"
            | "/icon-512.png"
            | "/apple-touch-icon.png"
    ) || token.admits(request.headers())
    {
        return next.run(request).await;
    }
    if path != "/api" && !path.starts_with("/api/") {
        let destination = return_path(path)
            .map(|path| format!("/login?next={path}"))
            .unwrap_or_else(|| "/login".into());
        return Redirect::to(&destination).into_response();
    }
    let body = json!({
        "error": "unauthorized",
        "message": "Sign in to Covalent with its access token.",
    });
    (StatusCode::UNAUTHORIZED, Json(body)).into_response()
}

/// Only the app's own views are valid return targets, never an external URL.
fn return_path(path: &str) -> Option<&str> {
    if path == "/work" {
        return Some(path);
    }
    let id = path
        .strip_prefix("/c/")
        .or_else(|| path.strip_prefix("/s/"))
        .or_else(|| path.strip_prefix("/j/"))?;
    (id.len() == 16
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(path)
}

#[derive(Default, Deserialize)]
struct LoginPage {
    next: Option<String>,
}

async fn login_page(Query(query): Query<LoginPage>) -> Html<String> {
    Html(access::page(
        false,
        query.next.as_deref().and_then(return_path),
    ))
}

#[derive(Deserialize)]
struct Login {
    token: String,
    next: Option<String>,
}

/// Login signs a browser in with a cookie when the token it posts is the right one.
async fn login(
    State(token): State<Token>,
    headers: HeaderMap,
    Form(given): Form<Login>,
) -> Response {
    if !token.matches(given.token.trim()) {
        // A page, not an error status: the iPhone app shows an error status as an unreachable
        // server.
        return Html(access::page(
            true,
            given.next.as_deref().and_then(return_path),
        ))
        .into_response();
    }
    // A browser keeps a Secure cookie only from HTTPS, which is how every name but this
    // machine's own is reached.
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let cookie = token.cookie(!known(host.unwrap_or(""), &[]));
    let destination = given.next.as_deref().and_then(return_path).unwrap_or("/");
    ([(header::SET_COOKIE, cookie)], Redirect::to(destination)).into_response()
}

fn addressed_here(headers: &HeaderMap, hosts: &[String]) -> bool {
    let header = |name| headers.get(name).map(|v| v.to_str().unwrap_or(""));
    let origin = header(header::ORIGIN).map(|origin| {
        let origin = origin.split_once("://").map_or("", |(_, rest)| rest);
        origin.split('/').next().unwrap_or("")
    });
    [header(header::HOST), origin]
        .into_iter()
        .flatten()
        .all(|host| known(host, hosts))
}

/// Known accepts this machine's own names and the extra ones given, with or without a port.
fn known(host: &str, hosts: &[String]) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "127.0.0.1" | "localhost" | "[::1]") || hosts.contains(&name)
}

async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn mcp_same_origin(State(token): State<Token>, request: Request, next: Next) -> Response {
    if check_mcp_origin(&request, &token).is_some() {
        return next.run(request).await;
    }
    Failure::new(403, "forbidden", "Submit MCP consent from the same origin.").into_response()
}

fn check_mcp_origin(request: &Request, token: &Token) -> Option<()> {
    // Covalent serves origin-form requests directly or behind a proxy that preserves Host.
    // Do not accept an alternate request-target authority or trust forwarded headers.
    if request.uri().authority().is_some() {
        return None;
    }
    let headers = request.headers();
    let fetch_site = single_header(headers, header::HeaderName::from_static("sec-fetch-site"))?;
    if fetch_site.is_some_and(|site| site != "same-origin") {
        return None;
    }
    let host = match single_header(headers, header::HOST)? {
        Some(value) => Some(mcp_authority(value)?),
        None => None,
    };
    if let Some(origin) = single_header(headers, header::ORIGIN)? {
        let (host, port) = host?;
        // The documented browser endpoints are direct HTTP on loopback and HTTPS on extra
        // host names (TLS terminates at the proxy). Default ports are equivalent to explicit ones.
        let (scheme, default_port) = if known(host.host(), &[]) {
            ("http", 80)
        } else {
            ("https", 443)
        };
        let (origin_scheme, authority) = origin.split_once("://")?;
        let (origin_host, origin_port) = mcp_authority(authority)?;
        return (scheme.eq_ignore_ascii_case(origin_scheme)
            && host.host().eq_ignore_ascii_case(origin_host.host())
            && port.unwrap_or(default_port) == origin_port.unwrap_or(default_port))
        .then_some(());
    }
    if host.is_some() && fetch_site == Some("same-origin") {
        return Some(());
    }
    // An Origin-less API client can explicitly authenticate. A cookie alone is not enough.
    let bearer = single_header(headers, header::AUTHORIZATION)??.strip_prefix("Bearer ")?;
    token.matches(bearer).then_some(())
}

// The outer Option distinguishes a missing header from a malformed or ambiguous one.
fn single_header(headers: &HeaderMap, name: header::HeaderName) -> Option<Option<&str>> {
    let mut values = headers.get_all(name).iter();
    let first = values.next().map(|value| value.to_str()).transpose().ok()?;
    values.next().is_none().then_some(first)
}

fn mcp_authority(value: &str) -> Option<(Authority, Option<u16>)> {
    let authority: Authority = value.parse().ok()?;
    let host = authority.host();
    if let Some(ip) = host.strip_prefix('[').and_then(|ip| ip.strip_suffix(']')) {
        ip.parse::<std::net::Ipv6Addr>().ok()?;
    } else if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return None;
    }
    // Authority can parse userinfo and a port which is empty or not a u16; neither is valid here.
    let port = match value.strip_prefix(host)? {
        "" => None,
        suffix => {
            let digits = suffix.strip_prefix(':')?;
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(digits.parse().ok()?)
        }
    };
    Some((authority, port))
}

// Serde normally accepts an array as the positional form of a struct. API
// requests are objects: accepting `[]` as default fields can erase settings.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(std::marker::PhantomData))
    }
}

pub(crate) struct ObjectJson<T>(pub(crate) T);

fn invalid_json(error: axum::extract::rejection::JsonRejection) -> Failure {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        Failure::new(413, "payload_too_large", "Request body is too large.")
    } else {
        Failure::new(400, "invalid_argument", "Expected a valid JSON object.")
    }
}

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for ObjectJson<T> {
    type Rejection = Failure;
    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(Object(body)) = Json::<Object<T>>::from_request(request, state)
            .await
            .map_err(invalid_json)?;
        Ok(Self(body))
    }
}

#[derive(Deserialize)]
struct SendBody {
    request_id: String,
    text: String,
    /// spoken marks a turn said aloud in voice mode, whose reply will be read aloud.
    #[serde(default)]
    spoken: bool,
    /// attachments names files already uploaded to the chat's folder.
    #[serde(default)]
    attachments: Vec<String>,
    /// Absent is the legacy text path; explicit null binds to no question.
    #[serde(default)]
    confirmation_id: crate::confirmation::Target,
    /// new_work marks words typed in Work's box, which asks for work of its own.
    #[serde(default)]
    new_work: bool,
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = json!({"error": self.code, "message": self.message});
        (status, Json(body)).into_response()
    }
}

/// Blocking runs Session and store work off the async runtime, which they would otherwise stall.
pub(crate) async fn blocking<T, F>(work: F) -> Result<Json<T>, Failure>
where
    T: Serialize + Send + 'static,
    F: FnOnce() -> Result<T, Failure> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result.map(Json),
        Err(error) => Err(Failure {
            status: 500,
            code: "internal".into(),
            message: format!("request worker failed: {error}"),
        }),
    }
}

async fn list(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || {
        Ok(json!({
            "chats": chats.list()?,
            "fork_available": cfg!(reagent_fork),
            "mcp_servers": chats.mcp_servers(),
            "mcp_opt_in": chats.mcp_opt_in(),
        }))
    })
    .await
}

async fn coding_status(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || Ok(json!({"chats": chats.coding_status()?}))).await
}

async fn coding_reply(
    State(chats): State<Arc<Chats>>,
    Path((chat_id, notice_id)): Path<(String, String)>,
) -> impl IntoResponse {
    blocking(move || Ok(json!({"text": chats.coding_reply(&chat_id, &notice_id)?}))).await
}

async fn models(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || {
        let (models, default) = chats.models();
        let (model, effort) = default.unzip();
        Ok(json!({"models": models, "default": model, "default_effort": effort}))
    })
    .await
}

async fn personalization(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || Ok(json!({"personalization": chats.personalization()?}))).await
}

async fn memory(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || Ok(json!({"facts": chats.memory()?}))).await
}

#[derive(Deserialize)]
struct FactText {
    text: String,
}

async fn edit_memory(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
    Json(body): Json<FactText>,
) -> impl IntoResponse {
    blocking(move || Ok(json!({"edited": chats.edit_memory(&id, &body.text)?}))).await
}

async fn forget(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || Ok(json!({"forgotten": chats.forget(&id)?}))).await
}

async fn undo_memory(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || Ok(json!({"undone": chats.undo_memory(&id)?}))).await
}

async fn notes(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || Ok(json!({"notes": chats.notes()?}))).await
}

async fn remove_note(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || Ok(json!({"removed": chats.remove_note(&id)?}))).await
}

#[derive(Deserialize)]
struct Sought {
    query: String,
}

/// Search_memory takes the words in the body, which keeps them out of logged addresses.
async fn search_memory(
    State(chats): State<Arc<Chats>>,
    Json(body): Json<Sought>,
) -> impl IntoResponse {
    blocking(move || Ok(json!({"results": chats.search_memory(&body.query)?}))).await
}

#[derive(Deserialize)]
struct TurnIds {
    ids: Vec<String>,
}

async fn forget_turns(
    State(chats): State<Arc<Chats>>,
    Json(body): Json<TurnIds>,
) -> impl IntoResponse {
    blocking(move || Ok(json!({"forgotten": chats.forget_turns(&body.ids)?}))).await
}

/// Set_personalization replaces every field; a field left out is saved empty.
async fn set_personalization(
    State(chats): State<Arc<Chats>>,
    ObjectJson(body): ObjectJson<Personalization>,
) -> impl IntoResponse {
    blocking(move || Ok(json!({"personalization": chats.set_personalization(&body)?}))).await
}

/// Create takes an optional `{"model": id, "effort": name}`; without a model the chat uses
/// Covalent's default, and without an effort the model's own.
async fn create(
    State(chats): State<Arc<Chats>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> impl IntoResponse {
    let Json(body) = body.map_err(invalid_json)?;
    blocking(move || {
        if !body.is_object() && !body.is_null() {
            return Err(Failure::new(
                400,
                "invalid_argument",
                "Expected a JSON object.",
            ));
        }
        let disabled = match body.get("mcp_disabled") {
            None => None,
            Some(value) => Some(serde_json::from_value(value.clone()).map_err(|_| {
                Failure::new(
                    400,
                    "invalid_server",
                    "Expected a list of MCP server names.",
                )
            })?),
        };
        let field = |name: &str| match body.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.as_str())),
            _ => Err(Failure::new(
                400,
                "invalid_argument",
                format!("{name} must be a string."),
            )),
        };
        let incognito = match body.get("incognito") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            _ => {
                return Err(Failure::new(
                    400,
                    "invalid_argument",
                    "incognito must be a boolean.",
                ))
            }
        };
        if incognito {
            // An incognito chat has no MCP servers, whatever the selection.
            let chat = chats.create_incognito(field("model")?, field("effort")?)?;
            let mut chat = serde_json::to_value(chat).unwrap_or_default();
            chat["incognito"] = json!(true);
            return Ok(json!({ "chat": chat }));
        }
        let chat = chats.create_with_mcp(field("model")?, field("effort")?, disabled)?;
        Ok(json!({ "chat": chat }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpServerBody {
    server: String,
    enabled: bool,
}

async fn set_mcp_server(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
    ObjectJson(body): ObjectJson<McpServerBody>,
) -> impl IntoResponse {
    blocking(move || {
        let chat = chats.set_mcp_server(&id, body.server, body.enabled)?;
        Ok(json!({ "chat": chat }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForkBody {
    message_id: String,
}

async fn fork(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
    ObjectJson(body): ObjectJson<ForkBody>,
) -> impl IntoResponse {
    blocking(move || {
        let chat = chats.fork(&id, &body.message_id)?;
        Ok(json!({ "chat": chat }))
    })
    .await
}

#[derive(Deserialize)]
struct ModelBody {
    model: String,
    /// effort left out means the model's default after a switch, and no change otherwise.
    effort: Option<String>,
}

async fn switch_model(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
    ObjectJson(body): ObjectJson<ModelBody>,
) -> impl IntoResponse {
    blocking(move || {
        let chat = chats.switch_model(&id, &body.model, body.effort.as_deref())?;
        Ok(json!({ "chat": chat }))
    })
    .await
}

async fn delete_chat(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || {
        if chats.incognito_known(&id) {
            chats.end_incognito(&id)?;
            return Ok(json!({}));
        }
        chats.delete(&id)?;
        Ok(json!({}))
    })
    .await
}

async fn archive(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || {
        chats.archive(&id)?;
        Ok(json!({}))
    })
    .await
}

async fn chat(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || {
        if chats.incognito_known(&id) {
            let (chat, messages) = chats.incognito_get(&id)?;
            let mut chat = serde_json::to_value(chat).unwrap_or_default();
            chat["incognito"] = json!(true);
            let previews = chats.previews(&id);
            return Ok(
                json!({"chat": chat, "messages": messages, "previews": previews, "jobs": [], "pointers": []}),
            );
        }
        let (chat, messages) = chats.get(&id)?;
        let previews = chats.previews(&id);
        let jobs = chats.jobs(&id)?;
        let pointers = chats.pointers(&id)?;
        Ok(json!({"chat": chat, "messages": messages, "previews": previews, "jobs": jobs, "pointers": pointers}))
    })
    .await
}

/// Google_redirect is the address to register with Google for the name this request used,
/// which `local` has already accepted.
fn google_redirect(headers: &HeaderMap) -> String {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let host = host.unwrap_or("localhost");
    // As in check_mcp_origin: this machine is reached over HTTP, every other name over HTTPS.
    let scheme = if known(host, &[]) { "http" } else { "https" };
    format!("{scheme}://{host}{}", crate::google::CALLBACK)
}

async fn connections(State(chats): State<Arc<Chats>>, headers: HeaderMap) -> Json<Value> {
    let redirect = google_redirect(&headers);
    Json(json!({"google": crate::google::status(chats.google(), &redirect)}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GoogleBody {
    services: Vec<String>,
}

/// Connect_google starts a sign-in and answers with the Google page to open.
async fn connect_google(
    State(chats): State<Arc<Chats>>,
    headers: HeaderMap,
    ObjectJson(body): ObjectJson<GoogleBody>,
) -> Result<Json<Value>, Failure> {
    let google = chats.google().ok_or_else(crate::chats::no_google)?;
    let url = google.begin(body.services, google_redirect(&headers))?;
    Ok(Json(json!({ "url": url })))
}

async fn disconnect_google(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || Ok(json!({"revoked": chats.disconnect_google()?}))).await
}

#[derive(Deserialize)]
struct GoogleAnswer {
    #[serde(default)]
    state: String,
    code: Option<String>,
    error: Option<String>,
}

/// Google_callback finishes a sign-in in the browser it happened in and says how it went.
async fn google_callback(
    State(chats): State<Arc<Chats>>,
    Query(answer): Query<GoogleAnswer>,
) -> Response {
    let finished = tokio::task::spawn_blocking(move || {
        let Some(code) = answer.code else {
            return Err(match answer.error.as_deref() {
                Some("access_denied") => "The sign-in was cancelled.".to_owned(),
                Some(error) => match crate::google::code(error) {
                    Some(error) => format!("Google refused the sign-in ({error})."),
                    None => "Google refused the sign-in.".into(),
                },
                None => "Google's answer was incomplete.".into(),
            });
        };
        let google = chats
            .google()
            .ok_or_else(|| crate::chats::no_google().message)?;
        let signed = google.finish(&answer.state, &code)?;
        chats.connect_google(signed).map_err(|e| e.message)
    })
    .await
    .unwrap_or_else(|_| Err("Covalent could not finish the sign-in.".into()));
    let page = |title, text: &str| Html(access::notice(title, text));
    match finished {
        Ok(()) => page(
            "Google is connected",
            "Chats can use it now. If you came from the iPhone app, close this page and go back to it.",
        )
        .into_response(),
        Err(why) => (
            StatusCode::BAD_REQUEST,
            page("Google is not connected", &why),
        )
            .into_response(),
    }
}

// Native voice can run while the WebView is suspended. It only needs the status,
// not the endpoint or arguments, and polling must not open a Session.
async fn mcp_consent_status(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    blocking(move || {
        Ok(json!({
            "enabled": !chats.chat_servers(&id)?.is_empty(),
            "pending": chats.mcp_review_pending(&id),
        }))
    })
    .await
}

async fn pending_mcp_call(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    blocking(move || {
        let pending = chats.pending_mcp_call(&id)?.map(|request| {
            let call = request.call;
            json!({
                "approval": request.approval,
                "call_id": call.call_id,
                "server": call.server,
                "endpoint": call.endpoint,
                "auth_mode": call.auth_mode,
                "tool": call.tool,
                "revision": call.revision,
                // Keep the validated payload's Rust JSON representation, not JS numbers.
                "arguments_json": call.arguments.to_string(),
            })
        });
        Ok(json!({"pending": pending}))
    })
    .await
}

// Untagged struct variants require JSON objects, not positional array forms. Specify the
// nested wire shapes as well: the library's RunRef and SessionRef allow unknown fields.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum McpConsentBody {
    Object {
        request_id: String,
        approval: McpApprovalBody,
        decision: String,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum McpApprovalBody {
    Object {
        approval_id: String,
        run: McpRunBody,
        deadline_at_ms: u64,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum McpRunBody {
    Object {
        session: McpSessionBody,
        run_id: String,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum McpSessionBody {
    Object {
        session_id: String,
        instance_id: String,
    },
}

async fn resolve_mcp_call(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
    body: Result<Json<McpConsentBody>, axum::extract::rejection::JsonRejection>,
) -> impl IntoResponse {
    let invalid = || Failure::new(400, "invalid_argument", "Invalid MCP consent body.");
    let Json(McpConsentBody::Object {
        request_id,
        approval,
        decision,
    }) = body.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Failure::new(413, "payload_too_large", "MCP consent body is too large.")
        } else {
            invalid()
        }
    })?;
    let McpApprovalBody::Object {
        approval_id,
        run,
        deadline_at_ms,
    } = approval;
    let McpRunBody::Object { session, run_id } = run;
    let McpSessionBody::Object {
        session_id,
        instance_id,
    } = session;
    let approval = McpApprovalRef {
        approval_id,
        run: RunRef {
            session: SessionRef {
                session_id,
                instance_id,
            },
            run_id,
        },
        deadline_at_ms,
    };
    let decision = match decision.as_str() {
        "allow_once" => McpDecision::AllowOnce,
        "deny" => McpDecision::Deny,
        _ => return Err(invalid()),
    };
    blocking(move || {
        let receipt = chats.resolve_mcp_call(&id, &request_id, &approval, decision)?;
        Ok(json!({"receipt": receipt}))
    })
    .await
}

async fn send(
    State(chats): State<Arc<Chats>>,
    Path(id): Path<String>,
    ObjectJson(body): ObjectJson<SendBody>,
) -> impl IntoResponse {
    blocking(move || {
        if chats.incognito_known(&id) {
            let messages = chats.send_incognito(
                &id,
                &body.request_id,
                &body.text,
                body.spoken,
                &body.attachments,
                &body.confirmation_id,
            )?;
            return Ok(json!({"messages": messages}));
        }
        if body.new_work {
            let messages = chats.send_new_work(&id, &body.request_id, &body.text)?;
            return Ok(json!({"messages": messages}));
        }
        let messages = chats.send_bound(
            &id,
            &body.request_id,
            &body.text,
            body.spoken,
            &body.attachments,
            body.confirmation_id,
        )?;
        Ok(json!({"messages": messages}))
    })
    .await
}

async fn cancel(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || {
        if chats.incognito_known(&id) {
            chats.cancel_incognito(&id)?;
            return Ok(json!({}));
        }
        chats.cancel(&id)?;
        Ok(json!({}))
    })
    .await
}

async fn voice_available(State(app): State<App>) -> Json<Value> {
    Json(json!({"available": app.voice.is_some()}))
}

fn voice(app: &App) -> Result<Voice, Failure> {
    app.voice.clone().ok_or_else(|| {
        Failure::new(
            503,
            "voice_unavailable",
            "Voice needs OPENAI_API_KEY where Covalent starts.",
        )
    })
}

/// Transcribe takes one recording as the body, typed by its Content-Type, and returns its words.
async fn transcribe(
    State(app): State<App>,
    headers: HeaderMap,
    audio: Bytes,
) -> Result<Json<Value>, Failure> {
    let voice = voice(&app)?;
    let media_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let text = voice.transcribe(audio.to_vec(), media_type).await?;
    Ok(Json(json!({ "text": text })))
}

/// Listen opens a WebSocket that carries voice mode's speech to OpenAI as it is spoken and
/// each turn's words back; OpenAI is reached first, so a failure is an ordinary error.
async fn listen(State(app): State<App>, upgrade: WebSocketUpgrade) -> Result<Response, Failure> {
    let listener = voice(&app)?.listen().await?;
    Ok(upgrade.on_upgrade(move |browser| speech::relay(browser, listener)))
}

/// Speak streams a reply read aloud as raw PCM; closing the request stops the reading.
async fn speak(
    State(app): State<App>,
    Path((id, message)): Path<(String, String)>,
) -> Result<Response, Failure> {
    let voice = voice(&app)?;
    let (chats, chat, reply) = (app.chats.clone(), id.clone(), message.clone());
    let found = tokio::task::spawn_blocking(move || {
        if chats.mcp_review_pending(&chat) {
            return Err(Failure::new(
                409,
                "mcp_consent_pending",
                "Review the external tool call in chat before using voice.",
            ));
        }
        chats.reply(&chat, &reply)
    })
    .await
    .map_err(|e| Failure::new(500, "internal", format!("request worker failed: {e}")))??;
    if found == Reply::Ended {
        return Err(Failure::new(
            409,
            "not_speakable",
            "This reply did not finish, so there is nothing to read.",
        ));
    }
    let reader = voice.open().await?;
    let (out, audio) = tokio::sync::mpsc::channel(64);
    tokio::spawn(speech::read_aloud(
        app.chats.clone(),
        reader,
        id,
        message,
        out,
    ));
    let headers = [
        (
            header::CONTENT_TYPE,
            format!("audio/pcm;rate={}", speech::RATE),
        ),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    Ok((headers, Body::from_stream(ReceiverStream::new(audio))).into_response())
}

/// Image serves one generated image; its name never changes what it holds, so browsers keep it.
async fn image(
    State(chats): State<Arc<Chats>>,
    Path(name): Path<String>,
) -> Result<Response, Failure> {
    let bytes = tokio::task::spawn_blocking(move || chats.image(&name))
        .await
        .map_err(|e| Failure::new(500, "internal", format!("request worker failed: {e}")))??;
    let headers = [
        (header::CONTENT_TYPE, "image/png"),
        (
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        ),
    ];
    Ok((headers, bytes).into_response())
}

/// Tool images are private conversation media, not files in the model's workspace.
async fn tool_image(
    State(chats): State<Arc<Chats>>,
    Path((chat, id)): Path<(String, String)>,
) -> Response {
    let response = match tokio::task::spawn_blocking(move || chats.tool_image(&chat, &id)).await {
        Ok(Ok(bytes)) => ([(header::CONTENT_TYPE, "image/png")], bytes).into_response(),
        Ok(Err(error)) => error.into_response(),
        Err(_) => Failure::new(500, "internal", "Could not read the tool image.").into_response(),
    };
    (
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        response,
    )
        .into_response()
}

async fn files(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || chats.files(&id)).await
}

/// Upload saves the request body as a new file in a chat's folder, under the name in the path
/// or a numbered one beside it, and answers with the path it used.
async fn upload(
    State(chats): State<Arc<Chats>>,
    Path((id, name)): Path<(String, String)>,
    body: Bytes,
) -> impl IntoResponse {
    blocking(move || chats.upload(&id, &name, &body)).await
}

/// File serves one file from a chat's folder. The model wrote these files, so only pictures
/// are shown in the page; anything else is a download that cannot run as part of Covalent.
async fn file(
    State(chats): State<Arc<Chats>>,
    Path((id, path)): Path<(String, String)>,
) -> Result<Response, Failure> {
    let name = path.rsplit('/').next().unwrap_or("").to_owned();
    let bytes = tokio::task::spawn_blocking(move || chats.file(&id, &path))
        .await
        .map_err(|e| Failure::new(500, "internal", format!("request worker failed: {e}")))??;
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let picture = match extension.as_deref() {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        Some("bmp") => Some("image/bmp"),
        _ => None,
    };
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    if let Some(kind) = picture {
        headers.insert(header::CONTENT_TYPE, kind.parse().unwrap());
        return Ok(response);
    }
    headers.insert(
        header::CONTENT_TYPE,
        "application/octet-stream".parse().unwrap(),
    );
    let disposition = format!("attachment; filename*=UTF-8''{}", percent(&name));
    headers.insert(
        header::CONTENT_DISPOSITION,
        disposition
            .parse()
            .map_err(|_| Failure::new(500, "internal", "unusable file name"))?,
    );
    Ok(response)
}

/// Percent encodes a file name for a Content-Disposition header.
fn percent(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn events(
    State(chats): State<Arc<Chats>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = BroadcastStream::new(chats.subscribe()).map(|item| {
        let data = match item {
            Ok(event) => serde_json::to_string(&event).unwrap(),
            Err(_) => json!({"type": "lagged"}).to_string(),
        };
        Ok(Event::default().data(data))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// Session_events streams a live view of one coding Session: a snapshot first, then changes,
/// and a fresh snapshot whenever this tab fell behind or the Session's process changed.
async fn session_events(
    State(attach): State<Arc<Attach>>,
    Path(id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Failure> {
    let mut tab = tokio::task::spawn_blocking(move || attach.subscribe(&id))
        .await
        .map_err(|e| Failure::new(500, "internal", format!("request worker failed: {e}")))??;
    let first = std::mem::take(&mut tab.first);
    // Keep the receiver subscribed before the snapshot was taken, so no later change is missed.
    let fresh = tab.events.resubscribe();
    let events = BroadcastStream::new(std::mem::replace(&mut tab.events, fresh));
    // The tab moves into the stream, so a closed page releases its subscription.
    let stream = tokio_stream::once(first)
        .chain(events.map(move |item| item.unwrap_or_else(|_| tab.snapshot())))
        .map(|event| Ok(Event::default().data(event.to_string())));
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize)]
struct SessionMessage {
    request_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmationAnswer {
    request_id: String,
    value: crate::confirmation::Value,
}

async fn respond(
    State(chats): State<Arc<Chats>>,
    Path((id, widget)): Path<(String, String)>,
    ObjectJson(body): ObjectJson<ConfirmationAnswer>,
) -> impl IntoResponse {
    blocking(move || {
        let messages = chats.respond(&id, &widget, &body.request_id, body.value)?;
        Ok(json!({"messages": messages, "response_request_id": body.request_id}))
    })
    .await
}

async fn session_send(
    State(attach): State<Arc<Attach>>,
    Path(id): Path<String>,
    ObjectJson(body): ObjectJson<SessionMessage>,
) -> impl IntoResponse {
    blocking(move || attach.send(&id, &body.request_id, &body.text)).await
}

#[derive(Deserialize)]
struct SessionApproval {
    request_id: String,
    decision: reagent::session_api::WorkspaceDecision,
    approval: reagent::session_api::WorkspaceApprovalRef,
}

async fn session_approval(
    State(attach): State<Arc<Attach>>,
    Path((id, approval)): Path<(String, String)>,
    ObjectJson(body): ObjectJson<SessionApproval>,
) -> impl IntoResponse {
    blocking(move || {
        attach.resolve(
            &id,
            &approval,
            &body.request_id,
            body.decision,
            &body.approval,
        )
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::Launch;
    use crate::store::Store;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use tower::ServiceExt;

    include!("confirmation_http_tests.rs");
    include!("widget_http_tests.rs");
    include!("widget_voice_http_tests.rs");
    include!("claude_5_6_http_tests.rs");

    const CHILD: &str = "COVALENT_TEST_CHILD";

    /// Instructions_of reads a model request's instructions, which re:agent sends to OpenAI as
    /// the first, developer, input message and to other providers as their own field.
    fn instructions_of(body: &Value) -> String {
        if let Some(text) = body["instructions"].as_str() {
            return text.to_owned();
        }
        let first = &body["input"][0];
        if first["role"] == "developer" || first["role"] == "system" {
            if let Some(text) = first["content"][0]["text"].as_str() {
                return text.to_owned();
            }
        }
        String::new()
    }

    /// With_instructions moves an OpenAI request's developer message back to `instructions`, so
    /// fixtures that look at what the user and model said do not also see the instructions.
    fn with_instructions(mut body: Value) -> Value {
        if body["instructions"].is_string() {
            return body;
        }
        let text = instructions_of(&body);
        if let Some(input) = body["input"].as_array_mut() {
            if input
                .first()
                .is_some_and(|first| first["role"] == "developer" || first["role"] == "system")
            {
                input.remove(0);
                body["instructions"] = Value::String(text);
            }
        }
        body
    }

    /// Isolated reruns a test in a child process whose HOME is a temporary directory,
    /// because re:agent writes traces below the user's cache directory.
    fn isolated(name: &str, env: &[(&str, String)]) -> bool {
        if std::env::var_os(CHILD).is_some() {
            return true;
        }
        // Coding session sockets below HOME must fit even with a long TMPDIR.
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--include-ignored"])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("XDG_CACHE_HOME", home.path().join("cache"))
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        false
    }

    const TOKEN: &str = "a-token-only-these-tests-know";

    /// Open is the router as a signed-in client meets it: every request carries the token.
    fn open(
        chats: Arc<Chats>,
        voice: Option<Voice>,
        web: &std::path::Path,
        hosts: &[String],
    ) -> Router {
        let signed = |mut request: axum::extract::Request, next: Next| async move {
            let bearer = format!("Bearer {TOKEN}").parse().unwrap();
            request.headers_mut().insert(header::AUTHORIZATION, bearer);
            next.run(request).await
        };
        router(chats, voice, web, hosts, Token(TOKEN.into())).layer(middleware::from_fn(signed))
    }

    /// Launch is a chat launch that keeps its folders in `dir` and makes no images.
    fn launch(dir: &std::path::Path) -> Launch {
        Launch {
            model: None,
            effort: None,
            title_model: None,
            title_effort: None,
            scripted: None,
            data: dir.into(),
            images: false,
            mcp_servers: Vec::new(),
            google: None,
        }
    }

    fn app(dir: &std::path::Path, replies: &[&str]) -> (Router, Arc<Chats>) {
        let script = dir.join("script.json");
        let responses: Vec<Value> = replies
            .iter()
            .map(|text| json!({"blocks": [{"kind": "text", "text": text}]}))
            .collect();
        std::fs::write(&script, serde_json::to_vec(&responses).unwrap()).unwrap();
        let launch = Launch {
            scripted: Some(script),
            ..launch(dir)
        };
        let chats = Chats::new(Store::open(&dir.join("covalent.db")).unwrap(), launch);
        (open(chats.clone(), None, &dir.join("web"), &[]), chats)
    }

    async fn call(app: &Router, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn settled(app: &Router, id: &str) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let (_, body) = call(app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
            let pending = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["status"] == "pending");
            if !pending && !body["chat"]["title"].is_null() {
                return body;
            }
            assert!(Instant::now() < end, "chat never settled: {body}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_new_chats_model_reaches_the_coding_tools() {
        if !isolated(
            "http::tests::a_new_chats_model_reaches_the_coding_tools",
            &[],
        ) {
            return;
        }
        // The reactor registry also creates a Unix socket below this directory.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let script = dir.path().join("script.json");
        let responses = json!([
            {"blocks":[{"kind":"tool_call","call":{"call_id":"c1","name":"session_list","arguments":"{}"}}]},
            {"blocks":[{"kind":"text","text":"No sessions are running."}]},
        ]);
        std::fs::write(&script, responses.to_string()).unwrap();
        let launch = Launch {
            scripted: Some(script),
            ..launch(dir.path())
        };
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch,
        );
        let app = open(chats, None, &dir.path().join("web"), &[]);
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let message = json!({"request_id": "r1", "text": "What are my sessions doing?"});
        call(&app, "POST", &format!("/api/chats/{id}/messages"), message).await;
        let body = settled(&app, &id).await;
        let reply = &body["messages"][1];
        assert_eq!(reply["text"], "No sessions are running.", "{reply}");
        assert_eq!(reply["activity"][0]["tool"], "session_list");
        assert_eq!(reply["activity"][0]["state"], "done", "{reply}");
    }

    #[tokio::test]
    async fn a_new_chat_records_the_reply_and_a_title() {
        if !isolated("http::tests::a_new_chat_records_the_reply_and_a_title", &[]) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats) = app(dir.path(), &["Sourdough needs a starter.", "unused"]);
        let mut events = chats.subscribe();
        let (status, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let (status, sent) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/messages"),
            json!({"request_id": "r1", "text": "How do I bake bread?"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let roles: Vec<_> = sent["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant"]);
        // A scripted reply can finish before the send response is built.
        assert!(matches!(
            sent["messages"][1]["status"].as_str(),
            Some("pending" | "complete")
        ));

        let body = settled(&app, &id).await;
        let reply = &body["messages"][1];
        assert_eq!(reply["status"], "complete", "{reply}");
        assert_eq!(reply["text"], "Sourdough needs a starter.");
        // A scripted title Session reads the same script from its start.
        assert_eq!(body["chat"]["title"], "Sourdough needs a starter");

        let mut kinds = Vec::new();
        while let Ok(event) = events.try_recv() {
            let event = serde_json::to_value(event).unwrap();
            if event["type"] == "admitted" {
                // Another page learns of the message, and of its reply while still pending.
                let messages = &event["messages"];
                assert_eq!(messages[0]["id"], "r1", "{event}");
                assert_eq!(messages[0]["text"], "How do I bake bread?");
                assert_eq!(messages[1]["status"], "pending", "{event}");
                assert_eq!(messages[1]["id"], body["messages"][1]["id"]);
            }
            kinds.push(event["type"].clone());
        }
        // The message is admitted before its reply finishes; the title can come at any time.
        kinds.retain(|k| k != "title");
        assert_eq!(kinds, [json!("admitted"), json!("message")]);
        let (_, listed) = call(&app, "GET", "/api/chats", Value::Null).await;
        assert_eq!(listed["chats"][0]["id"], id.as_str());
    }

    #[tokio::test]
    async fn a_retried_send_adds_no_messages() {
        if !isolated("http::tests::a_retried_send_adds_no_messages", &[]) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &["first", "second"]);
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let uri = format!("/api/chats/{id}/messages");
        let body = json!({"request_id": "same", "text": "hello"});
        call(&app, "POST", &uri, body.clone()).await;
        let (status, again) = call(&app, "POST", &uri, body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["messages"].as_array().unwrap().len(), 2);
        assert_eq!(
            settled(&app, &id).await["messages"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn requests_for_unknown_chats_and_empty_messages_are_rejected() {
        if !isolated(
            "http::tests::requests_for_unknown_chats_and_empty_messages_are_rejected",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &["unused"]);
        let (status, body) = call(&app, "GET", "/api/chats/0000000000000000", Value::Null).await;
        assert_eq!(
            (status, body["error"].clone()),
            (StatusCode::NOT_FOUND, json!("not_found"))
        );
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap();
        let (status, body) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/messages"),
            json!({"request_id": "r", "text": "  \n"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    /// PIXEL is a one-pixel PNG, base64-encoded as the Images API returns images.
    const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    /// Stream_provider answers Responses requests on a loopback port: title requests at once,
    /// and the chat reply as a web search that ends once the `searched` file next to the release
    /// file exists, then "Sourdough", then " rises." once the release file exists. Each chat
    /// request's input is appended as one line to `requests.log` next to the release file.
    /// A chat message containing "draw" is answered with a generate_image call, then with
    /// "Here is your boat." once the tool's result comes back; the same port plays the
    /// Images API, answering with a one-pixel PNG. For the color swatch test it calls
    /// view_image and logs the full Responses requests so the test can inspect the pixels.
    fn stream_provider(release: std::path::PathBuf) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let release = release.clone();
                std::thread::spawn(move || {
                    let mut request = vec![];
                    let mut byte = [0];
                    while !request.ends_with(b"\r\n\r\n") {
                        stream.read_exact(&mut byte).unwrap();
                        request.push(byte[0]);
                    }
                    let length: usize = String::from_utf8_lossy(&request)
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap();
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).unwrap();
                    let body = with_instructions(serde_json::from_slice(&body).unwrap());
                    if String::from_utf8_lossy(&request).contains("/images/generations") {
                        let reply = json!({"data": [{"b64_json": PIXEL}]}).to_string();
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                        return;
                    }
                    let title = instructions_of(&body).contains("titles");
                    if !write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").is_ok() {
                        return;
                    }
                    let mut send = |event: Value| {
                        let kind = event["type"].as_str().unwrap().to_owned();
                        write!(stream, "event: {kind}\ndata: {event}\n\n").is_ok()
                            && stream.flush().is_ok()
                    };
                    // A chat reply searches once and cites one page; a title does neither.
                    let done = |text: &str, cited: bool| {
                        let annotations = if cited {
                            json!([{"type":"url_citation","start_index":0,"end_index":9,"url":"https://bread.example/sourdough","title":"Sourdough basics"}])
                        } else {
                            json!([])
                        };
                        let message = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":text,"annotations":annotations}]});
                        let output = if cited {
                            json!([{"type":"web_search_call","id":"ws","status":"completed","action":{"type":"search","query":"sourdough"}}, message])
                        } else {
                            json!([message])
                        };
                        json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":"gpt-6.1-sol","output":output,"usage":{"input_tokens":5,"output_tokens":2}}})
                    };
                    let delta = |text: &str| json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":text});
                    if instructions_of(&body) == distill::OBSERVE {
                        send(done("{}", false));
                        return;
                    }
                    let log = if title { "titles.log" } else { "requests.log" };
                    let mut log = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(release.with_file_name(log))
                        .unwrap();
                    writeln!(log, "{}", body["input"]).unwrap();
                    if title {
                        send(done("Baking Bread", false));
                        return;
                    }
                    let input = body["input"].to_string();
                    if input.contains("Read the attached report.") {
                        if input.contains("function_call_output") {
                            let reply = if input.contains("Orchid shipment") {
                                "Orchids on page 2."
                            } else {
                                "Missing PDF text."
                            };
                            send(done(reply, false));
                        } else if input.contains("report.PDF (pdf, ")
                            && body["tools"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|t| t["name"] == "read_pdf")
                        {
                            let call = json!({"type":"function_call","id":"fc_pdf","call_id":"call_pdf","name":"read_pdf","arguments":json!({"path":"report.PDF","start_page":2}).to_string(),"status":"completed"});
                            send(
                                json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":body["model"],"output":[call],"usage":{"input_tokens":5,"output_tokens":2}}}),
                            );
                        } else {
                            send(done("Missing PDF attachment or tool.", false));
                        }
                        return;
                    }
                    if input.contains("Inspect the color swatch.") {
                        let mut log = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(release.with_file_name("view-image.log"))
                            .unwrap();
                        writeln!(log, "{body}").unwrap();
                        if input.contains("function_call_output") {
                            send(done("I see two colors.", false));
                        } else {
                            let call = json!({"type":"function_call","id":"fc_view","call_id":"call_view","name":"view_image","arguments":"{\"path\":\"color-swatch.png\"}","status":"completed"});
                            send(
                                json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":body["model"],"output":[call],"usage":{"input_tokens":5,"output_tokens":2}}}),
                            );
                        }
                        return;
                    }
                    if input.contains("function_call_output") {
                        let text = if input.contains("write_file") {
                            "Saved your list."
                        } else {
                            "Here is your boat."
                        };
                        send(done(text, false));
                        return;
                    }
                    if input.contains("attached these files") {
                        send(done("Got your files.", false));
                        return;
                    }
                    if input.contains("packing list") {
                        let call = json!({"type":"function_call","id":"fc_1","call_id":"call_1","name":"write_file","arguments":"{\"path\":\"list.md\",\"content\":\"- socks\\n\"}","status":"completed"});
                        send(
                            json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":"gpt-6.1-sol","output":[call],"usage":{"input_tokens":5,"output_tokens":2}}}),
                        );
                        return;
                    }
                    if input.contains("draw") {
                        let offered = body["tools"].to_string().contains("generate_image");
                        let call = json!({"type":"function_call","id":"fc_1","call_id":"call_1","name":"generate_image","arguments":"{\"prompt\":\"a red boat\",\"output_path\":\"boat.png\"}","status":"completed"});
                        let output = if offered { json!([call]) } else { json!([]) };
                        send(
                            json!({"type":"response.completed","response":{"id":"fixture","status":"completed","model":"gpt-6.1-sol","output":output,"usage":{"input_tokens":5,"output_tokens":2}}}),
                        );
                        return;
                    }
                    if !body["tools"]
                        .as_array()
                        .is_some_and(|tools| tools.contains(&json!({"type":"web_search"})))
                    {
                        send(done("NO SEARCH TOOL", false));
                        return;
                    }
                    send(
                        json!({"type":"response.web_search_call.searching","item_id":"ws","output_index":0}),
                    );
                    while !release.with_file_name("searched").exists() {
                        if !send(json!({"type":"keepalive"})) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    send(
                        json!({"type":"response.web_search_call.completed","item_id":"ws","output_index":0}),
                    );
                    send(delta("Sourdough"));
                    while !release.exists() {
                        if !send(json!({"type":"keepalive"})) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    send(delta(" rises."));
                    send(done("Sourdough rises.", true));
                });
            }
        });
        endpoint
    }

    #[tokio::test]
    async fn coding_status_and_reply_api_separate_full_replies_from_notices() {
        use crate::coding::{Ended, Outcome};
        use reagent::session_api::{RunRef, SessionRef};

        let dir = tempfile::tempdir().unwrap();
        let (app, chats) = app(dir.path(), &["Unused"]);
        let chat = chats.create(None, None).unwrap().id;
        let other = chats.create(None, None).unwrap().id;
        let status_uri = "/api/coding-status";
        assert_eq!(
            call(&app, "GET", status_uri, Value::Null).await,
            (StatusCode::OK, json!({"chats": {}}))
        );
        let events = Request::builder()
            .uri("/api/events")
            .body(Body::empty())
            .unwrap();
        let mut sse = app.clone().oneshot(events).await.unwrap().into_body();
        let run = RunRef {
            session: SessionRef {
                session_id: "session".into(),
                instance_id: "opening".into(),
            },
            run_id: "run".into(),
        };
        let text = "Short first line.\n\nActual implementation details.";
        chats.end_watch(
            &chat,
            &run,
            Some(Ended {
                outcome: Outcome::Completed,
                text: "re:agent finished: Short first line.".into(),
                reply: Some(text.into()),
            }),
        );
        let next_event = async |body: &mut Body| {
            let frame = tokio::time::timeout(Duration::from_secs(2), body.frame())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .into_data()
                .unwrap();
            serde_json::from_str::<Value>(
                std::str::from_utf8(&frame)
                    .unwrap()
                    .trim()
                    .strip_prefix("data: ")
                    .unwrap(),
            )
            .unwrap()
        };
        let event = next_event(&mut sse).await;
        assert_eq!(event["type"], "admitted");
        let notice = &event["messages"][0];
        assert_eq!(notice["has_coding_reply"], true);
        assert_eq!(notice["text"], "re:agent finished: Short first line.");
        assert_eq!(next_event(&mut sse).await, json!({"type": "coding_status"}));
        let id = notice["id"].as_str().unwrap();
        let expected = json!({"chats": {(&chat): {"active": false, "reply_ids": [id]}}});
        assert_eq!(call(&app, "GET", status_uri, Value::Null).await.1, expected);
        let (_, rows) = call(&app, "GET", &format!("/api/chats/{chat}"), Value::Null).await;
        assert_eq!(&rows["messages"][0], notice);
        for (owner, notice_id, status) in [
            (&chat, id, StatusCode::OK),
            (&other, id, StatusCode::NOT_FOUND),
            (&chat, "missing", StatusCode::NOT_FOUND),
            (&chat, id, StatusCode::OK),
        ] {
            let uri = format!("/api/chats/{owner}/coding-replies/{notice_id}");
            let (actual, reply) = call(&app, "GET", &uri, Value::Null).await;
            assert_eq!(actual, status);
            if status == StatusCode::OK {
                assert_eq!(reply, json!({"text": text}));
            }
        }
        assert_eq!(call(&app, "GET", status_uri, Value::Null).await.1, expected);
        chats.archive(&chat).unwrap();
        assert_eq!(
            call(&app, "GET", status_uri, Value::Null).await.1,
            json!({"chats": {}})
        );
    }

    #[tokio::test]
    async fn coding_notices_cross_only_the_next_user_admission_boundary() {
        use crate::coding::{Ended, Outcome};
        use reagent::session_api::{RunRef, SessionRef};

        let release_dir = tempfile::tempdir().unwrap();
        let release = release_dir.path().join("release");
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            ("REAGENT_OPENAI_AUTH", "key".to_owned()),
            ("REAGENT_OPENAI_BASE_URL", stream_provider(release.clone())),
            ("COVALENT_TEST_RELEASE", release.display().to_string()),
        ];
        if !isolated(
            "http::tests::coding_notices_cross_only_the_next_user_admission_boundary",
            &env,
        ) {
            return;
        }
        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            ..launch(dir.path())
        };
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch,
        );
        let app = open(chats.clone(), None, &dir.path().join("web"), &[]);
        let a = chats.create(None, None).unwrap().id;
        let b = chats.create(None, None).unwrap().id;
        // The fixture starts with an idle completion; seed the title from the earlier chat work.
        Store::open(&dir.path().join("covalent.db"))
            .unwrap()
            .set_title(&a, "Existing chat")
            .unwrap();
        let notice = |chats: &Chats, chat: &str, run: &str, excerpt: &str| {
            chats.end_watch(
                chat,
                &RunRef {
                    session: SessionRef {
                        session_id: "coding-session".into(),
                        instance_id: "opening".into(),
                    },
                    run_id: run.into(),
                },
                Some(Ended {
                    outcome: Outcome::Completed,
                    text: format!("re:agent session fix-it finished: {excerpt}"),
                    reply: None,
                }),
            );
        };
        let events = Request::builder()
            .uri("/api/events")
            .body(Body::empty())
            .unwrap();
        let mut sse = app.clone().oneshot(events).await.unwrap().into_body();
        let mut live = chats.subscribe();
        notice(&chats, &a, "run-z", "EARLY_REPORT");
        notice(&chats, &a, "run-z", "EARLY_REPORT");
        let frame = tokio::time::timeout(Duration::from_secs(2), sse.frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap();
        let event: Value = serde_json::from_str(
            std::str::from_utf8(&frame)
                .unwrap()
                .trim()
                .strip_prefix("data: ")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            event,
            serde_json::to_value(live.try_recv().unwrap()).unwrap()
        );
        assert_eq!(event["type"], "admitted");
        assert_eq!(event["chat_id"], a);
        let row = &event["messages"][0];
        assert_eq!(row["role"], "notice");
        assert_eq!(
            row["text"],
            "re:agent session fix-it finished: EARLY_REPORT"
        );
        assert_eq!(event["messages"].as_array().unwrap().len(), 1);
        assert!(
            live.try_recv().is_err(),
            "re-observation emitted another event"
        );
        drop(live);
        drop(sse);
        // Another chat can issue a different turn in the same coding session, even with
        // identical output. No viewer is attached at the time of this second completion.
        notice(&chats, &b, "run-y", "EARLY_REPORT");
        for chat in [&b, &a] {
            let (_, reopened) = call(&app, "GET", &format!("/api/chats/{chat}"), Value::Null).await;
            let rows = reopened["messages"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["chat_id"], chat.as_str());
            assert_eq!(rows[0]["role"], "notice");
            assert_eq!(reopened["previews"], json!({}));
            assert_eq!(rows[0]["id"] == row["id"], chat == &a);
            let id = rows[0]["id"].as_str().unwrap();
            assert_eq!(chats.reply(chat, id).err().unwrap().status, 404);
        }
        assert!(!release.with_file_name("requests.log").exists());

        let uri = format!("/api/chats/{a}/messages");
        let (status, _) = call(
            &app,
            "POST",
            &uri,
            json!({"request_id": "invalid", "text": "hello", "attachments": ["missing.txt"]}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let at_boundary = chats.clone();
        let id = a.clone();
        chats.after_notice_snapshot(move || notice(&at_boundary, &id, "run-b", "BOUNDARY_REPORT"));
        let first = json!({"request_id": "first", "text": "what rises", "spoken": true});
        let (status, posted) = call(&app, "POST", &uri, first.clone()).await;
        assert_eq!(status, StatusCode::OK, "{posted}");
        let rows = posted["messages"].as_array().unwrap();
        assert_eq!(rows.len(), 4, "{posted}");
        assert_eq!(rows[1]["role"], "notice");
        assert!(rows[1]["text"]
            .as_str()
            .unwrap()
            .contains("BOUNDARY_REPORT"));
        assert_eq!(rows[2]["id"], "first");
        assert_eq!(rows[3]["role"], "assistant");
        let first_reply = rows[3]["id"].as_str().unwrap();
        std::fs::write(release.with_file_name("searched"), b"").unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if chats
                .previews(&a)
                .get(first_reply)
                .is_some_and(|p| p.text == "Sourdough")
            {
                break;
            }
            assert!(Instant::now() < end, "no streamed text");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        notice(&chats, &a, "run-a", "STREAM_REPORT");
        assert_eq!(chats.previews(&a)[first_reply].text, "Sourdough");
        std::fs::write(&release, b"").unwrap();
        let done = settled(&app, &a).await;
        assert_eq!(done["messages"][3]["text"], "Sourdough rises.");
        assert_eq!(done["messages"][4]["role"], "notice");

        let second = json!({"request_id": "second", "text": "and now"});
        assert_eq!(call(&app, "POST", &uri, second).await.0, StatusCode::OK);
        settled(&app, &a).await;
        notice(&chats, &a, "run-new", "NEXT_REPORT");
        chats.after_notice_snapshot(|| panic!("recorded request reselected notices"));
        let (status, replayed) = call(&app, "POST", &uri, first).await;
        assert_eq!(status, StatusCode::OK, "{replayed}");
        assert_eq!(replayed["messages"][3]["id"], first_reply);
        assert_eq!(replayed["messages"][7]["role"], "notice");
        // Panic before submission, keeping both gates alive so the retry sees their poison
        // rather than new gates.
        let third = json!({"request_id": "third", "text": "fresh question"});
        let (pin, gates) = std::sync::mpsc::channel();
        let (at_boundary, id) = (chats.clone(), a.clone());
        chats.after_notice_snapshot(move || {
            pin.send(at_boundary.pin_send_gates(&id, "third")).unwrap();
            panic!("admission worker panicked before submission");
        });
        let (status, failed) = call(&app, "POST", &uri, third.clone()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");
        let pinned = gates.try_recv().unwrap();
        assert!(pinned.iter().all(|gate| gate.is_poisoned()));

        // Hold the retry before submission, then dispatch its twin while it cannot yet
        // have inserted the pair. Both POSTs must return the same reply.
        let (snapshotted, at_snapshot) = tokio::sync::oneshot::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        chats.after_notice_snapshot(move || {
            snapshotted.send(()).unwrap();
            paused.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let mut admissions = chats.subscribe();
        let competing = async {
            at_snapshot.await.unwrap();
            chats.after_notice_snapshot(|| panic!("competing retry selected a second note"));
            let retry = call(&app, "POST", &uri, third.clone());
            tokio::pin!(retry);
            std::future::poll_fn(|cx| {
                assert!(std::future::Future::poll(retry.as_mut(), cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            resume.send(()).unwrap();
            retry.await
        };
        let (fresh, retry) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(call(&app, "POST", &uri, third.clone()), competing)
        })
        .await
        .expect("competing POSTs did not return");
        drop(pinned);
        let mut admitted =
            std::iter::from_fn(|| admissions.try_recv().ok()).filter_map(|event| match event {
                crate::chats::Event::Admitted { chat_id, messages } => Some((chat_id, messages)),
                _ => None,
            });
        let (parent, pair) = admitted.next().expect("no admission for the fresh POST");
        assert_eq!(parent, a);
        assert!(admitted.next().is_none(), "the retry admitted another turn");
        let [user, reply] = pair.as_slice() else {
            panic!("expected a single admitted user/reply pair: {pair:?}");
        };
        assert_eq!((user.role.as_str(), user.id.as_str()), ("user", "third"));
        assert_eq!(reply.role, "assistant");
        for (status, posted) in [fresh, retry] {
            assert_eq!(status, StatusCode::OK, "{posted}");
            let rows = posted["messages"].as_array().unwrap();
            assert_eq!(rows.len(), 10, "{posted}");
            assert_eq!(rows[8]["id"], user.id);
            assert_eq!(rows[9]["id"], reply.id);
        }
        settled(&app, &a).await;

        let log = std::fs::read_to_string(release.with_file_name("requests.log")).unwrap();
        let current: Vec<_> = log
            .lines()
            .map(|line| {
                serde_json::from_str::<Value>(line)
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .last()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(current.len(), 3, "{log}");
        for (note, expected) in current.iter().zip([
            [true, false, false, false],
            [false, true, true, false],
            [false, false, false, true],
        ]) {
            for (marker, included) in [
                "EARLY_REPORT",
                "BOUNDARY_REPORT",
                "STREAM_REPORT",
                "NEXT_REPORT",
            ]
            .into_iter()
            .zip(expected)
            {
                assert_eq!(
                    note.matches(marker).count(),
                    usize::from(included),
                    "{note}"
                );
            }
        }
        assert!(current[0].contains("said this message aloud"));
        assert!(!current[1].contains("said this message aloud"));
    }

    #[tokio::test]
    async fn a_pending_reply_shows_its_text_so_far_and_then_the_final_reply() {
        let release = tempfile::tempdir().unwrap();
        let release_file = release.path().join("release");
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release_file.clone()),
            ),
            ("COVALENT_TEST_RELEASE", release_file.display().to_string()),
        ];
        if !isolated(
            "http::tests::a_pending_reply_shows_its_text_so_far_and_then_the_final_reply",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            ..launch(dir.path())
        };
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch,
        );
        let app = open(chats.clone(), None, &dir.path().join("web"), &[]);
        let mut events = chats.subscribe();
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let (_, sent) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/messages"),
            json!({"request_id": "r1", "text": "Tell me about bread."}),
        )
        .await;
        let reply = sent["messages"][1]["id"].as_str().unwrap().to_owned();
        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());

        let preview = |done: fn(&Value) -> bool| {
            let (app, id, reply) = (app.clone(), id.clone(), reply.clone());
            async move {
                let end = Instant::now() + Duration::from_secs(10);
                loop {
                    let (_, body) =
                        call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
                    if done(&body["previews"][&reply]) {
                        assert_eq!(body["messages"][1]["status"], "pending");
                        return;
                    }
                    assert!(Instant::now() < end, "no such preview: {body}");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        };
        preview(|p| p["searching"] == true).await;
        std::fs::write(release.with_file_name("searched"), b"").unwrap();
        preview(|p| p["text"] == "Sourdough" && p["searching"] == false).await;
        std::fs::write(&release, b"").unwrap();
        let body = settled(&app, &id).await;
        assert_eq!(body["messages"][1]["text"], "Sourdough rises.");
        assert_eq!(
            body["messages"][1]["sources"],
            json!([{"url":"https://bread.example/sourdough","title":"Sourdough basics"}])
        );
        assert_eq!(body["previews"], json!({}));

        let mut previews = vec![];
        let mut searched = false;
        while let Ok(event) = events.try_recv() {
            let event = serde_json::to_value(event).unwrap();
            if event["type"] == "preview" {
                searched |= event["searching"] == true;
                previews.push((
                    event["seq"].as_u64().unwrap(),
                    event["text"].as_str().unwrap().to_owned(),
                ));
            }
        }
        assert!(searched, "no preview reported the search");
        let text: String = previews.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(text, "Sourdough rises.");
        assert!(previews
            .iter()
            .enumerate()
            .all(|(i, (seq, _))| *seq == i as u64 + 1));
    }

    #[tokio::test]
    async fn an_archived_chat_leaves_the_list_and_refuses_new_messages() {
        if !isolated(
            "http::tests::an_archived_chat_leaves_the_list_and_refuses_new_messages",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &["first", "unused"]);
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let send = json!({"request_id": "r1", "text": "hello"});
        call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        settled(&app, &id).await;
        let (status, _) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/archive"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, listed) = call(&app, "GET", "/api/chats", Value::Null).await;
        assert_eq!(listed["chats"], json!([]));
        let (_, body) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert!(body["chat"]["archived_at_ms"].is_i64(), "{body}");
        assert_eq!(body["messages"].as_array().unwrap().len(), 2);
        let again = json!({"request_id": "r2", "text": "more"});
        let (status, body) = call(&app, "POST", &format!("/api/chats/{id}/messages"), again).await;
        assert_eq!(
            (status, body["error"].clone()),
            (StatusCode::CONFLICT, json!("archived"))
        );
    }

    #[tokio::test]
    async fn the_picker_offers_credentialed_models_and_switches_an_idle_chat() {
        let release = tempfile::tempdir().unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            ("ANTHROPIC_API_KEY", String::new()),
            ("GEMINI_API_KEY", "covalent-test-key".to_owned()),
            ("REAGENT_MODEL", String::new()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release.path().join("unused")),
            ),
        ];
        if !isolated(
            "http::tests::the_picker_offers_credentialed_models_and_switches_an_idle_chat",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch(dir.path()),
        );
        let app = open(chats, None, &dir.path().join("web"), &[]);
        let (_, models) = call(&app, "GET", "/api/models", Value::Null).await;
        let ids: Vec<_> = models["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(
            ["gpt-6-luna", "gpt-6.1-sol", "gpt-6.2-sol", "gpt-6.2-astra"]
                .iter()
                .all(|id| ids.contains(id)),
            "{models}"
        );
        assert!(!ids.iter().any(|id| id.starts_with("claude-")), "{models}");
        // Gemini has a key here and is still left out: its requests cannot carry web search.
        assert!(!ids.iter().any(|id| id.starts_with("gemini-")), "{models}");
        assert_eq!(models["default"], "gpt-6.2-sol");
        assert_eq!(models["default_effort"], "high");
        let newest = models["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "gpt-6.2-sol")
            .unwrap();
        assert_eq!(
            (&newest["family"], &newest["version"], &newest["effort"]),
            (&json!("Sol"), &json!("6.2"), &json!("high"))
        );
        assert_eq!(
            newest["efforts"],
            json!(["low", "medium", "high", "xhigh", "max"])
        );

        for refused in [
            json!({"model": "no-such-model"}),
            json!({"model": "gpt-6.1-sol", "effort": "none"}),
            json!({"model": "gpt-6.1-terra", "effort": ""}),
            json!({"model": "gemini-4-hydrogen"}),
        ] {
            let (status, body) = call(&app, "POST", "/api/chats", refused).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        let chosen = json!({"model": "gpt-6-luna", "effort": "max"});
        let (_, created) = call(&app, "POST", "/api/chats", chosen).await;
        assert_eq!(created["chat"]["model"], "gpt-6-luna");
        assert_eq!(created["chat"]["effort"], "max");
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let path = format!("/api/chats/{id}/model");
        let (status, switched) = call(&app, "POST", &path, json!({"model": "gpt-6.1-sol"})).await;
        assert_eq!(status, StatusCode::OK, "{switched}");
        assert_eq!(switched["chat"]["model"], "gpt-6.1-sol");
        assert_eq!(switched["chat"]["effort"], "high");
        let deeper = json!({"model": "gpt-6.1-sol", "effort": "xhigh"});
        let (status, switched) = call(&app, "POST", &path, deeper).await;
        assert_eq!(status, StatusCode::OK, "{switched}");
        assert_eq!(switched["chat"]["effort"], "xhigh");
        let both = json!({"model": "gpt-6.2-sol", "effort": "low"});
        let (status, switched) = call(&app, "POST", &path, both).await;
        assert_eq!(status, StatusCode::OK, "{switched}");
        let unlisted = json!({"model": "gpt-6.2-sol", "effort": "none"});
        let (status, body) = call(&app, "POST", &path, unlisted).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (_, body) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert_eq!(body["chat"]["model"], "gpt-6.2-sol");
        assert_eq!(body["chat"]["effort"], "low");
    }

    /// Openai_fake serves the two OpenAI routes voice uses, on a loopback port. Its "audio" is
    /// the text it was asked to read followed by "|", so a test can hear what was said. A text
    /// containing SLOW streams until the connection closes. With `reject`, both routes refuse
    /// the key, and transcription repeats it the way OpenAI repeats part of a wrong key.
    async fn openai_fake(reject: bool) -> (String, Arc<std::sync::Mutex<Vec<Value>>>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let fake = Router::new()
            .route("/v1/audio/transcriptions", post(fake_transcription))
            .route("/v1/realtime", get(fake_realtime))
            .with_state((seen.clone(), reject));
        tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
        (base, seen)
    }

    type Fake = State<(Arc<std::sync::Mutex<Vec<Value>>>, bool)>;

    fn authorization(headers: &HeaderMap) -> String {
        headers
            .get(header::AUTHORIZATION)
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    }

    async fn fake_transcription(
        State((seen, reject)): Fake,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let form = String::from_utf8_lossy(&body).into_owned();
        let after = |marker: &str, end: &str| {
            let start = form.find(marker).map(|i| i + marker.len())?;
            Some(form[start..].split(end).next()?.to_owned())
        };
        let bearer = authorization(&headers);
        seen.lock().unwrap().push(json!({
            "route": "transcription",
            "authorization": bearer,
            "model": after("name=\"model\"\r\n\r\n", "\r\n"),
            "filename": after("filename=\"", "\""),
            "audio": form.contains("FAKE-AUDIO"),
        }));
        if reject {
            let message = format!(
                "Incorrect API key provided: {}",
                bearer.trim_start_matches("Bearer ")
            );
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": {"message": message}})),
            )
                .into_response();
        }
        Json(json!({"text": "  Hello there.  ", "languages": [{"code": "en"}]})).into_response()
    }

    async fn fake_realtime(
        State((seen, reject)): Fake,
        headers: HeaderMap,
        axum::extract::RawQuery(query): axum::extract::RawQuery,
        upgrade: axum::extract::ws::WebSocketUpgrade,
    ) -> Response {
        seen.lock().unwrap().push(json!({
            "route": "realtime",
            "authorization": authorization(&headers),
            "query": query,
        }));
        if reject {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        upgrade.on_upgrade(move |socket| fake_session(socket, seen))
    }

    async fn fake_session(
        mut socket: axum::extract::ws::WebSocket,
        seen: Arc<std::sync::Mutex<Vec<Value>>>,
    ) {
        use axum::extract::ws::Message as Ws;
        use base64::Engine;
        let say = |event: Value| Ws::Text(event.to_string().into());
        let delta = |audio: &[u8]| {
            let audio = base64::engine::general_purpose::STANDARD.encode(audio);
            say(json!({"type": "response.output_audio.delta", "delta": audio}))
        };
        let _ = socket.send(say(json!({"type": "session.created"}))).await;
        // A transcription session answers each commit with the number of samples it holds.
        let (mut samples, mut items) = (0, 0);
        while let Some(Ok(Ws::Text(frame))) = socket.recv().await {
            let event: Value = serde_json::from_str(&frame).unwrap();
            seen.lock()
                .unwrap()
                .push(json!({"route": "event", "event": event}));
            match event["type"].as_str().unwrap() {
                "session.update" => {
                    let _ = socket.send(say(json!({"type": "session.updated"}))).await;
                }
                "input_audio_buffer.append" => {
                    let audio = event["audio"].as_str().unwrap();
                    samples += base64::engine::general_purpose::STANDARD
                        .decode(audio)
                        .unwrap()
                        .len()
                        / 2;
                }
                "input_audio_buffer.clear" => samples = 0,
                "input_audio_buffer.commit" => {
                    items += 1;
                    let item = format!("item{items}");
                    let committed =
                        json!({"type": "input_audio_buffer.committed", "item_id": item});
                    let _ = socket.send(say(committed)).await;
                    let words = format!(" heard {samples} samples ");
                    let completed = json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": item, "transcript": words});
                    let _ = socket.send(say(completed)).await;
                    samples = 0;
                }
                "response.create" => {
                    let text = event["response"]["input"][0]["content"][0]["text"]
                        .as_str()
                        .unwrap();
                    if text.contains("SLOW") {
                        loop {
                            tokio::select! {
                                frame = socket.recv() => if !matches!(frame, Some(Ok(Ws::Text(_)))) { break },
                                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                                    if socket.send(delta(b"..")).await.is_err() { break }
                                }
                            }
                        }
                        break;
                    }
                    let (first, second) = text.as_bytes().split_at(text.len() / 2);
                    let _ = socket.send(delta(first)).await;
                    let _ = socket.send(delta(&[second, b"|"].concat())).await;
                    let done =
                        json!({"type": "response.done", "response": {"status": "completed"}});
                    let _ = socket.send(say(done)).await;
                }
                _ => {}
            }
        }
        seen.lock().unwrap().push(json!({"route": "closed"}));
    }

    /// Stored serves one chat whose second message is a reply with the given text and status.
    fn stored(dir: &std::path::Path, text: &str, status: &str, voice: Option<Voice>) -> Router {
        use crate::store::Message;
        let store = Store::open(&dir.join("covalent.db")).unwrap();
        store
            .create_chat("chat1", "gpt-6.1-sol", "", None, 1)
            .unwrap();
        for (id, role, text, status) in [
            ("ask", "user", "Tell me.", "complete"),
            ("reply", "assistant", text, status),
        ] {
            let message = Message {
                id: id.into(),
                chat_id: "chat1".into(),
                role: role.into(),
                text: text.into(),
                status: status.into(),
                reason: None,
                created_at_ms: 1,
                sources: vec![],
                images: vec![],
                activity: vec![],
                mcp_effect_unknown: false,
                attachments: vec![],
                has_coding_reply: false,
                widget: None,
                confirmation_response: None,
            };
            store.insert_message(&message).unwrap();
        }
        open(Chats::new(store, launch(dir)), voice, &dir.join("web"), &[])
    }

    async fn upload(app: &Router, media_type: &str, audio: &[u8]) -> (StatusCode, String) {
        let request = Request::post("/api/transcribe")
            .header("content-type", media_type)
            .body(Body::from(audio.to_vec()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn listen(app: &Router, uri: &str) -> (StatusCode, String) {
        let response = app
            .clone()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    fn spoken(seen: &std::sync::Mutex<Vec<Value>>) -> Vec<Value> {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|r| r["event"]["type"] == "response.create")
            .map(|r| r["event"]["response"].clone())
            .collect()
    }

    /// Closed waits for the fake to see its Realtime session end.
    async fn closed(seen: &std::sync::Mutex<Vec<Value>>) {
        let end = Instant::now() + Duration::from_secs(5);
        while !seen.lock().unwrap().iter().any(|r| r["route"] == "closed") {
            assert!(Instant::now() < end, "the OpenAI session stayed open");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    const SPEECH: &str = "/api/chats/chat1/messages/reply/speech";

    #[tokio::test]
    async fn without_a_key_voice_is_off_and_its_routes_say_why() {
        let dir = tempfile::tempdir().unwrap();
        let app = stored(dir.path(), "Hello.", "complete", None);
        let (_, body) = call(&app, "GET", "/api/voice", Value::Null).await;
        assert_eq!(body, json!({"available": false}));
        let (status, body) = upload(&app, "audio/webm", b"FAKE-AUDIO").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            body.contains("voice_unavailable") && body.contains("OPENAI_API_KEY"),
            "{body}"
        );
        let (status, _) = listen(&app, SPEECH).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn a_recording_reaches_the_transcription_model_and_returns_its_words() {
        let (base, seen) = openai_fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let app = stored(
            dir.path(),
            "Hello.",
            "complete",
            Some(Voice::new("voice-test-key".into(), base)),
        );
        let (_, body) = call(&app, "GET", "/api/voice", Value::Null).await;
        assert_eq!(body, json!({"available": true}));

        let (status, body) = upload(&app, "audio/webm;codecs=opus", b"FAKE-AUDIO").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::OK, r#"{"text":"Hello there."}"#)
        );
        assert_eq!(
            seen.lock().unwrap()[0],
            json!({"route": "transcription", "authorization": "Bearer voice-test-key",
                   "model": "gpt-transcribe", "filename": "audio.webm", "audio": true})
        );
        let (status, body) = upload(&app, "text/plain", b"FAKE-AUDIO").await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body}");
        let (status, body) = upload(&app, "audio/mp4", b"").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let (status, _) = upload(&app, "audio/wav", &vec![0; 11 * 1024 * 1024]).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            seen.lock().unwrap().len(),
            1,
            "only the good recording reached OpenAI"
        );
    }

    #[tokio::test]
    async fn a_stored_reply_is_read_aloud_as_plain_sentences() {
        let (base, seen) = openai_fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let text = "## Rising\nSourdough needs **time**. Keep it warm ([bread.example](https://bread.example/x?utm_source=openai)).\n```\nmix()\n```\nBake at noon?";
        let app = stored(
            dir.path(),
            text,
            "complete",
            Some(Voice::new("voice-test-key".into(), base)),
        );
        let (status, audio) = listen(&app, SPEECH).await;
        assert_eq!(status, StatusCode::OK, "{audio}");
        let fake = seen;
        assert_eq!(audio, "Rising. Sourdough needs time. Keep it warm. The code is shown on screen. Bake at noon?|");

        let seen = fake.lock().unwrap().clone();
        assert_eq!(seen[0]["authorization"], "Bearer voice-test-key");
        assert_eq!(seen[0]["query"], "model=gpt-realtime-2.1-mini");
        let session = &seen[1]["event"]["session"];
        assert_eq!(
            session["audio"]["output"],
            json!({"format": {"type": "audio/pcm", "rate": 24000}, "voice": "marin"})
        );
        assert!(session["audio"]["input"]["turn_detection"].is_null());
        let response = &seen[2]["event"]["response"];
        assert_eq!(response["conversation"], "none");
        assert!(response["instructions"]
            .as_str()
            .unwrap()
            .contains("exactly as written"));
        drop(seen);
        closed(&fake).await;
    }

    #[tokio::test]
    async fn only_finished_replies_of_the_chat_can_be_read() {
        let (base, seen) = openai_fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let app = stored(
            dir.path(),
            "Half a rep",
            "cancelled",
            Some(Voice::new("k".into(), base)),
        );
        let (status, body) = listen(&app, SPEECH).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        for uri in [
            "/api/chats/chat1/messages/ask/speech",
            "/api/chats/other/messages/reply/speech",
            "/api/chats/chat1/messages/none/speech",
        ] {
            let (status, _) = listen(&app, uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing reached OpenAI");
    }

    #[tokio::test]
    async fn streamed_speech_comes_back_as_words_when_its_turn_is_committed() {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message as Frame;
        let (base, seen) = openai_fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let app = stored(
            dir.path(),
            "",
            "complete",
            Some(Voice::new("k".into(), base)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (mut browser, _) =
            tokio_tungstenite::connect_async(format!("ws://{address}/api/listen"))
                .await
                .unwrap();
        // A false start is cleared; then two 32 ms frames at 16 kHz are one turn.
        let frame = |samples: usize| Frame::Binary(vec![0; samples * 2].into());
        browser.send(frame(300)).await.unwrap();
        browser
            .send(Frame::Text(r#"{"type":"clear"}"#.into()))
            .await
            .unwrap();
        browser.send(frame(512)).await.unwrap();
        browser.send(frame(512)).await.unwrap();
        browser
            .send(Frame::Text(r#"{"type":"commit","turn":7}"#.into()))
            .await
            .unwrap();
        let reply = loop {
            match browser.next().await.unwrap().unwrap() {
                Frame::Text(text) => break serde_json::from_str::<Value>(&text).unwrap(),
                _ => continue,
            }
        };
        assert_eq!(reply, json!({"turn": 7, "text": "heard 1536 samples"}));
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0]["query"], "intent=transcription");
        assert_eq!(seen[0]["authorization"], "Bearer k");
        let input = &seen[1]["event"]["session"]["audio"]["input"];
        assert_eq!(input["format"]["rate"], 24_000);
        assert_eq!(input["transcription"]["model"], "gpt-live-transcribe");
        assert_eq!(input["turn_detection"], Value::Null);
    }

    #[tokio::test]
    async fn closing_a_speech_request_closes_the_openai_session() {
        let (base, seen) = openai_fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let app = stored(
            dir.path(),
            "A SLOW reply.",
            "complete",
            Some(Voice::new("k".into(), base)),
        );
        let response = app
            .clone()
            .oneshot(Request::get(SPEECH).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let mut body = response.into_body();
        let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(&first[..], b"..");
        drop(body);
        closed(&seen).await;
    }

    #[tokio::test]
    async fn a_rejected_key_is_reported_without_repeating_it() {
        let (base, _) = openai_fake(true).await;
        let dir = tempfile::tempdir().unwrap();
        let key = "sk-test-SECRET-0123456789";
        let app = stored(
            dir.path(),
            "Hello.",
            "complete",
            Some(Voice::new(key.into(), base)),
        );
        let (status, body) = upload(&app, "audio/webm", b"FAKE-AUDIO").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(
            body.contains("OpenAI rejected OPENAI_API_KEY") && !body.contains("SECRET"),
            "{body}"
        );
        let (status, body) = listen(&app, SPEECH).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(
            body.contains("OpenAI rejected OPENAI_API_KEY") && !body.contains("SECRET"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn a_pending_reply_is_read_aloud_as_it_is_written() {
        let release = tempfile::tempdir().unwrap();
        let release_file = release.path().join("release");
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release_file.clone()),
            ),
            ("COVALENT_TEST_RELEASE", release_file.display().to_string()),
        ];
        if !isolated(
            "http::tests::a_pending_reply_is_read_aloud_as_it_is_written",
            &env,
        ) {
            return;
        }
        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());
        std::fs::write(release.with_file_name("searched"), b"").unwrap();
        let (base, seen) = openai_fake(false).await;
        let dir = tempfile::tempdir().unwrap();
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            ..launch(dir.path())
        };
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch,
        );
        let app = open(
            chats,
            Some(Voice::new("k".into(), base)),
            &dir.path().join("web"),
            &[],
        );
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let send = json!({"request_id": "r1", "text": "Tell me about bread."});
        let (_, sent) = call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        let reply = sent["messages"][1]["id"].as_str().unwrap().to_owned();
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let (_, body) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
            if body["previews"][&reply]["text"] == "Sourdough" {
                break;
            }
            assert!(Instant::now() < end, "no preview: {body}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let uri = format!("/api/chats/{id}/messages/{reply}/speech");
        let response = app
            .clone()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let audio =
            tokio::spawn(async move { response.into_body().collect().await.unwrap().to_bytes() });
        std::fs::write(&release, b"").unwrap();
        let audio = tokio::time::timeout(Duration::from_secs(10), audio)
            .await
            .unwrap()
            .unwrap();
        // The unfinished sentence waited for the rest of the reply and was read once, whole.
        assert_eq!(&audio[..], b"Sourdough rises.|");
        assert_eq!(spoken(&seen).len(), 1);
    }

    #[tokio::test]
    async fn a_spoken_turn_asks_for_a_reply_meant_to_be_heard_and_a_typed_one_does_not() {
        let release = tempfile::tempdir().unwrap();
        let release_file = release.path().join("release");
        std::fs::write(&release_file, b"").unwrap();
        std::fs::write(release.path().join("searched"), b"").unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release_file.clone()),
            ),
            ("COVALENT_TEST_RELEASE", release_file.display().to_string()),
        ];
        if !isolated(
            "http::tests::a_spoken_turn_asks_for_a_reply_meant_to_be_heard_and_a_typed_one_does_not",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            ..launch(dir.path())
        };
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch,
        );
        let app = open(chats, None, &dir.path().join("web"), &[]);
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        let uri = format!("/api/chats/{id}/messages");
        let spoken = json!({"request_id": "r1", "text": "what rises", "spoken": true});
        call(&app, "POST", &uri, spoken).await;
        settled(&app, &id).await;
        call(
            &app,
            "POST",
            &uri,
            json!({"request_id": "r2", "text": "and typed"}),
        )
        .await;
        settled(&app, &id).await;

        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());
        let log = std::fs::read_to_string(release.with_file_name("requests.log")).unwrap();
        let inputs: Vec<Value> = log
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(inputs.len(), 2, "{log}");
        let note = "The user said this message aloud in voice mode";
        assert_eq!(
            inputs[0].to_string().matches(note).count(),
            1,
            "{}",
            inputs[0]
        );
        // The typed turn carries no note; only the earlier spoken one in history does.
        assert_eq!(
            inputs[1].to_string().matches(note).count(),
            1,
            "{}",
            inputs[1]
        );
        let last = inputs[1].as_array().unwrap().last().unwrap().to_string();
        assert!(last.contains("and typed") && !last.contains(note), "{last}");
        let (_, body) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert_eq!(body["messages"][0]["text"], "what rises");
    }

    #[tokio::test]
    async fn personalization_is_saved_trimmed_and_refused_over_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &["unused"]);
        let uri = "/api/personalization";
        let (status, empty) = call(&app, "GET", uri, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{empty}");
        let blank = json!({"instructions": "", "nickname": "", "occupation": "", "about": ""});
        assert_eq!(empty["personalization"], blank);
        let (status, saved) = call(&app, "PUT", uri, json!({"nickname": "  Sam \n"})).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let (_, read) = call(&app, "GET", uri, Value::Null).await;
        assert_eq!(read["personalization"]["nickname"], "Sam");
        assert_eq!(read, saved);
        let longest =
            json!({"nickname": "Sam", "about": "x".repeat(4000), "instructions": "y".repeat(4000)});
        let (status, body) = call(&app, "PUT", uri, longest).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for long in [
            json!({"nickname": "x".repeat(101)}),
            json!({"nickname": "Sam", "about": "x".repeat(4001)}),
        ] {
            let (status, body) = call(&app, "PUT", uri, long).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        let (_, read) = call(&app, "GET", uri, Value::Null).await;
        assert_eq!(read["personalization"]["nickname"], "Sam");
    }

    #[tokio::test]
    async fn personalization_reaches_a_chat_once_per_change_and_never_its_title() {
        let release = tempfile::tempdir().unwrap();
        let release_file = release.path().join("release");
        std::fs::write(&release_file, b"").unwrap();
        std::fs::write(release.path().join("searched"), b"").unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release_file.clone()),
            ),
            ("COVALENT_TEST_RELEASE", release_file.display().to_string()),
        ];
        if !isolated(
            "http::tests::personalization_reaches_a_chat_once_per_change_and_never_its_title",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _, id) = fake_chat(dir.path()).await;
        let personalize = |fields: Value| {
            let app = app.clone();
            async move {
                let (status, body) = call(&app, "PUT", "/api/personalization", fields).await;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
        };
        let send = |request: &'static str| {
            let (app, id) = (app.clone(), id.clone());
            async move {
                let message = json!({"request_id": request, "text": format!("turn {request}")});
                call(&app, "POST", &format!("/api/chats/{id}/messages"), message).await;
                settled(&app, &id).await;
            }
        };
        // Longer than re:agent allows a note to be.
        let about = "Bakes sourdough. ".repeat(200);
        personalize(json!({"nickname": "Sam", "occupation": "baker", "about": about})).await;
        send("r1").await;
        send("r2").await;
        personalize(json!({"nickname": "Sammy"})).await;
        send("r3").await;
        personalize(json!({})).await;
        send("r4").await;

        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());
        let log = std::fs::read_to_string(release.with_file_name("requests.log")).unwrap();
        let latest: Vec<String> = log
            .lines()
            .map(|l| {
                let input: Value = serde_json::from_str(l).unwrap();
                input.as_array().unwrap().last().unwrap().to_string()
            })
            .collect();
        assert_eq!(latest.len(), 4, "{log}");
        let head = "about themselves in Covalent's personalization settings";
        assert!(latest[0].contains(head), "{}", latest[0]);
        assert!(latest[0].contains("Call them: Sam") && latest[0].contains("Occupation: baker"));
        assert!(
            latest[0].contains(about.trim()) && latest[0].contains("[Their message]\\nturn r1")
        );
        let (_, body) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert_eq!(body["messages"][0]["text"], "turn r1");
        // An unchanged personalization is not repeated; the first note stays in history.
        assert!(!latest[1].contains(head), "{}", latest[1]);
        assert_eq!(log.lines().nth(1).unwrap().matches(head).count(), 1);
        assert!(latest[2].contains("Call them: Sammy") && !latest[2].contains("Occupation"));
        assert!(
            latest[3].contains("cleared their personalization"),
            "{}",
            latest[3]
        );
        assert!(!latest[3].contains(head));
        let titles = std::fs::read_to_string(release.with_file_name("titles.log")).unwrap();
        assert!(!titles.is_empty() && !titles.contains("Sam"), "{titles}");
    }

    /// Fetch gets a path from the app with the given headers, returning the response's
    /// status, headers and body.
    async fn fetch(
        app: &Router,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, HeaderMap, Bytes) {
        let mut request = Request::get(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        (
            parts.status,
            parts.headers,
            body.collect().await.unwrap().to_bytes(),
        )
    }

    /// Fake_chat opens a chat whose Session talks to the streaming fake provider, with images
    /// on, and returns the app, the chats, their data folder and the new chat's ID.
    async fn fake_chat(dir: &std::path::Path) -> (Router, Arc<Chats>, String) {
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            images: true,
            ..launch(dir)
        };
        let chats = Chats::new(Store::open(&dir.join("covalent.db")).unwrap(), launch);
        let app = open(chats.clone(), None, &dir.join("web"), &[]);
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        (app, chats, id)
    }

    #[tokio::test]
    async fn a_request_for_a_file_writes_it_in_the_chats_folder_and_lists_the_work() {
        let release = tempfile::tempdir().unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release.path().join("release")),
            ),
        ];
        if !isolated(
            "http::tests::a_request_for_a_file_writes_it_in_the_chats_folder_and_lists_the_work",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats, id) = fake_chat(dir.path()).await;
        let mut events = chats.subscribe();
        let send = json!({"request_id": "r1", "text": "make me a packing list"});
        call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        let body = settled(&app, &id).await;

        let reply = &body["messages"][1];
        assert_eq!(reply["text"], "Saved your list.", "{reply}");
        let row = json!({"call_id":"call_1","tool":"write_file","target":"list.md",
                         "state":"done","operation":"create","error":null});
        assert_eq!(reply["activity"], json!([row]));
        let mut announced = false;
        while let Ok(event) = events.try_recv() {
            let event = serde_json::to_value(event).unwrap();
            announced |= event["type"] == "activity" && event["activity"][0]["target"] == "list.md";
        }
        assert!(
            announced,
            "no event reported the call while the reply was pending"
        );

        let folder = dir
            .path()
            .join("workspaces")
            .join(body["chat"]["workspace"].as_str().unwrap());
        assert_eq!(std::fs::read(folder.join("list.md")).unwrap(), b"- socks\n");
        let (status, headers, bytes) =
            fetch(&app, &format!("/api/chats/{id}/files/list.md"), &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(&bytes[..], b"- socks\n");
        // A file the model wrote is never shown as a page of Covalent's own.
        assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment"));

        // Nothing outside the chat's folder is served, by a path or through a link.
        std::os::unix::fs::symlink(dir.path().join("covalent.db"), folder.join("link")).unwrap();
        for path in [
            "..%2F..%2Fcovalent.db",
            "link",
            "missing.md",
            "%2Fetc%2Fhosts",
        ] {
            let (status, _, _) = fetch(&app, &format!("/api/chats/{id}/files/{path}"), &[]).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[tokio::test]
    async fn a_request_for_a_picture_makes_an_image_that_the_reply_shows_and_the_server_serves() {
        let release = tempfile::tempdir().unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release.path().join("release")),
            ),
        ];
        if !isolated(
            "http::tests::a_request_for_a_picture_makes_an_image_that_the_reply_shows_and_the_server_serves",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats, id) = fake_chat(dir.path()).await;
        let mut events = chats.subscribe();
        let send = json!({"request_id": "r1", "text": "draw me a boat"});
        call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        let body = settled(&app, &id).await;

        let reply = &body["messages"][1];
        assert_eq!(reply["status"], "complete", "{reply}");
        assert_eq!(reply["text"], "Here is your boat.");
        assert_eq!(
            reply["images"],
            json!([{"name": "boat.png", "width": 1, "height": 1}])
        );
        assert_eq!(reply["activity"][0]["tool"], "generate_image");
        let mut generating = false;
        while let Ok(event) = events.try_recv() {
            let event = serde_json::to_value(event).unwrap();
            generating |= event["type"] == "preview" && event["generating"] == true;
        }
        assert!(generating, "no preview said an image was being made");

        let folder = dir
            .path()
            .join("workspaces")
            .join(body["chat"]["workspace"].as_str().unwrap());
        let (status, headers, bytes) =
            fetch(&app, &format!("/api/chats/{id}/files/boat.png"), &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            bytes[..],
            std::fs::read(folder.join("boat.png")).unwrap()[..]
        );
    }

    #[tokio::test]
    async fn a_picture_made_before_chats_had_folders_is_served_only_when_recorded() {
        use crate::store::{Image, Message};
        let dir = tempfile::tempdir().unwrap();
        let images = dir.path().join("images");
        std::fs::create_dir(&images).unwrap();
        for name in ["image-ab12.png", "image-0000.png"] {
            std::fs::write(images.join(name), name).unwrap();
        }
        let mut store = Store::open(&dir.path().join("covalent.db")).unwrap();
        store
            .create_chat("old", "gpt-6.1-sol", "", None, 1)
            .unwrap();
        let mut reply = Message {
            id: "reply".into(),
            chat_id: "old".into(),
            role: "assistant".into(),
            text: String::new(),
            status: "pending".into(),
            reason: None,
            created_at_ms: 1,
            sources: vec![],
            images: vec![],
            activity: vec![],
            mcp_effect_unknown: false,
            attachments: vec![],
            has_coding_reply: false,
            widget: None,
            confirmation_response: None,
        };
        store.insert_message(&reply).unwrap();
        reply.status = "complete".into();
        reply.images = vec![Image {
            name: "image-ab12.png".into(),
            width: 1,
            height: 1,
        }];
        store.finish_message(&reply, false).unwrap();
        let app = open(
            Chats::new(store, launch(dir.path())),
            None,
            &dir.path().join("web"),
            &[],
        );
        let (status, headers, bytes) = fetch(&app, "/api/images/image-ab12.png", &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(&bytes[..], b"image-ab12.png");
        // A file in the folder that no message records, and a name that is not an image's.
        for name in ["image-0000.png", "image-zz.png", "..%2Fcovalent.db"] {
            let (status, _, _) = fetch(&app, &format!("/api/images/{name}"), &[]).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
        }
        // An older chat has no folder to serve files from.
        let (status, _, _) = fetch(&app, "/api/chats/old/files/image-ab12.png", &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_chats_files_are_listed_in_path_order_up_to_the_bound() {
        if !isolated(
            "http::tests::a_chats_files_are_listed_in_path_order_up_to_the_bound",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &["unused"]);
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let id = created["chat"]["id"].as_str().unwrap();
        let folder = dir
            .path()
            .join("workspaces")
            .join(created["chat"]["workspace"].as_str().unwrap());
        let (status, empty) =
            call(&app, "GET", &format!("/api/chats/{id}/files"), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empty, json!({"files": [], "more": false}));

        std::fs::create_dir(folder.join("notes")).unwrap();
        std::fs::write(folder.join("notes/b.md"), "bee").unwrap();
        std::fs::write(folder.join("a.txt"), "a").unwrap();
        std::os::unix::fs::symlink(dir.path().join("covalent.db"), folder.join("link")).unwrap();
        let (_, listed) = call(&app, "GET", &format!("/api/chats/{id}/files"), Value::Null).await;
        let files: Vec<_> = listed["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["path"].as_str().unwrap(), f["size"].as_u64().unwrap()))
            .collect();
        assert_eq!(files, [("a.txt", 1), ("notes/b.md", 3)]);
        assert!(listed["files"][0]["modified_at_ms"].as_i64().unwrap() > 0);

        for n in 0..crate::files::MAX_LISTED {
            std::fs::write(folder.join(format!("many-{n:03}.txt")), "").unwrap();
        }
        let (_, listed) = call(&app, "GET", &format!("/api/chats/{id}/files"), Value::Null).await;
        let files = listed["files"].as_array().unwrap();
        assert_eq!(files.len(), crate::files::MAX_LISTED);
        assert_eq!(listed["more"], true);
        assert_eq!(files[0]["path"], "a.txt");

        let (status, _) = call(&app, "GET", "/api/chats/missing/files", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// Put uploads bytes as a file and returns the response's status and JSON body.
    async fn put(app: &Router, uri: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
        let request = Request::put(uri).body(Body::from(bytes)).unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn uploads_land_in_the_folder_without_replacing_and_the_message_names_them() {
        let release = tempfile::tempdir().unwrap();
        let release_file = release.path().join("release");
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release_file.clone()),
            ),
            ("COVALENT_TEST_RELEASE", release_file.display().to_string()),
        ];
        if !isolated(
            "http::tests::uploads_land_in_the_folder_without_replacing_and_the_message_names_them",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _, id) = fake_chat(dir.path()).await;
        let files = format!("/api/chats/{id}/files");
        let (status, saved) = put(&app, &format!("{files}/notes.md"), b"hello".to_vec()).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved, json!({"path": "notes.md", "size": 5}));
        let (_, again) = put(&app, &format!("{files}/notes.md"), b"other".to_vec()).await;
        assert_eq!(again["path"], "notes-2.md");
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD
            .decode(PIXEL)
            .unwrap();
        let (_, photo) = put(&app, &format!("{files}/photo.png"), png).await;
        assert_eq!(photo["path"], "photo.png");

        // Hidden names, paths and oversized bodies are refused, and nothing is replaced.
        for name in [".env", "a%2Fb.txt", "%2E%2E"] {
            let (status, _) = put(&app, &format!("{files}/{name}"), b"x".to_vec()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
        }
        let big = vec![0; crate::files::MAX_UPLOAD + 1];
        let (status, _) = put(&app, &format!("{files}/big.bin"), big).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let folder = dir.path().join("workspaces").join(
            call(&app, "GET", &format!("/api/chats/{id}"), Value::Null)
                .await
                .1["chat"]["workspace"]
                .as_str()
                .unwrap(),
        );
        assert_eq!(std::fs::read(folder.join("notes.md")).unwrap(), b"hello");
        assert!(!folder.join("big.bin").exists());

        // A message of files alone reaches the model with a note naming each one.
        let send =
            json!({"request_id": "r1", "text": "", "attachments": ["notes.md", "photo.png"]});
        let (status, sent) = call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let body = settled(&app, &id).await;
        assert_eq!(
            body["messages"][0]["attachments"],
            json!([{"path": "notes.md", "size": 5}, {"path": "photo.png", "size": photo["size"]}])
        );
        assert_eq!(body["messages"][1]["text"], "Got your files.");
        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());
        let seen = std::fs::read_to_string(release.with_file_name("requests.log")).unwrap();
        assert!(seen.contains("notes.md (text, 5 B)"), "{seen}");
        assert!(seen.contains("photo.png (image, "), "{seen}");

        // Files outside the folder, or too many, are not attached.
        let many: Vec<_> = (0..11).map(|_| "notes.md").collect();
        for attachments in [
            json!(["../covalent.db"]),
            json!(["missing.md"]),
            json!(many),
        ] {
            let send = json!({"request_id": "r2", "text": "x", "attachments": attachments});
            let (status, _) = call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{attachments}");
        }
    }

    #[tokio::test]
    async fn fork_legacy_chat_and_read_an_inherited_pdf() {
        let release = tempfile::tempdir().unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release.path().join("release")),
            ),
        ];
        if !isolated(
            "http::tests::fork_legacy_chat_and_read_an_inherited_pdf",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            ..launch(dir.path())
        };
        let folder = dir.path().join("workspaces/legacy");
        std::fs::create_dir_all(&folder).unwrap();
        let mut options = launch.chat_options(None, folder);
        options.instructions = Some("Legacy chat without PDF support.".into());
        options.host_tools.clear();
        let legacy = reagent::session_api::open_session(options).unwrap();
        let snapshot = legacy.close().unwrap();
        let id = snapshot.session.session_id;
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        store
            .create_chat(
                &id,
                &snapshot.model,
                &snapshot.reasoning_effort,
                Some("legacy"),
                1,
            )
            .unwrap();
        store.set_title(&id, "Shipping").unwrap();
        let chats = Chats::new(store, launch);
        let app = open(chats.clone(), None, &dir.path().join("web"), &[]);
        chats
            .upload(&id, "report.PDF", &crate::pdf::fixture("Orchid shipment"))
            .unwrap();
        chats
            .send(
                &id,
                "old",
                "Save this report.",
                false,
                &["report.PDF".into()],
            )
            .unwrap();
        let source = settled(&app, &id).await;
        let through = &source["messages"][1]["id"];
        let url = format!("/api/chats/{id}/fork");
        let (status, _) = call(
            &app,
            "POST",
            &url,
            json!({"message_id":through, "workspace":"other"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, body) = call(&app, "POST", &url, json!({"message_id":through})).await;
        if !cfg!(reagent_fork) {
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_eq!(chats.list().unwrap().len(), 1);
            return;
        }
        assert_eq!(status, StatusCode::OK, "{body}");
        let fork = body["chat"]["id"].as_str().unwrap();
        assert_eq!(body["chat"]["workspace"], "legacy");
        assert_eq!(body["chat"]["workspace_shared"], true);
        assert_eq!(json!(chats.get(&id).unwrap().1), source["messages"]);
        chats.delete(&id).unwrap();
        chats
            .send(fork, "new", "Read the attached report.", false, &[])
            .unwrap();
        let result = settled(&app, fork).await;
        assert_eq!(
            result["messages"][3]["text"], "Orchids on page 2.",
            "{result}"
        );
        assert_eq!(result["messages"][3]["activity"][0]["tool"], "read_pdf");
        // A tool-using reply spans several entries but remains one fork point.
        let nested = chats
            .fork(fork, result["messages"][3]["id"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            chats
                .test_session(&nested.id)
                .get_snapshot()
                .unwrap()
                .context
                .entry_count,
            6
        );
    }

    #[tokio::test]
    async fn uploaded_pdf_text_reaches_the_model_and_activity_names_the_file() {
        let release = tempfile::tempdir().unwrap();
        let env = [
            ("OPENAI_API_KEY", "covalent-test-key".to_owned()),
            (
                "REAGENT_OPENAI_BASE_URL",
                stream_provider(release.path().join("release")),
            ),
        ];
        if !isolated(
            "http::tests::uploaded_pdf_text_reaches_the_model_and_activity_names_the_file",
            &env,
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _, id) = fake_chat(dir.path()).await;
        let (status, saved) = put(
            &app,
            &format!("/api/chats/{id}/files/report.PDF"),
            crate::pdf::fixture("Orchid shipment"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let send = json!({"request_id":"r1","text":"Read the attached report.","attachments":[saved["path"]]});
        let (status, sent) = call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let body = settled(&app, &id).await;
        let reply = &body["messages"][1];
        assert_eq!(reply["text"], "Orchids on page 2.", "{body}");
        assert_eq!(reply["activity"][0]["target"], "report.PDF");
        assert_eq!(reply["activity"][0]["state"], "done");
    }

    #[tokio::test]
    async fn an_unlisted_openai_model_receives_the_pixels_of_an_uploaded_attachment() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        const MODEL: &str = "covalent-test-unlisted-openai";
        const TEST_KEY: &str = "covalent-test-key";
        // A 2×1 RGBA PNG with blue [31, 120, 200, 255] and red [219, 65, 40, 255] pixels.
        const SWATCH: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAEUlEQVR4nGOQrzjx/7ajxn8AE3IEotRJOE8AAAAASUVORK5CYII=";
        // re:agent re-encodes previews. This is the normalized PNG of the same two pixels.
        const SWATCH_PREVIEW: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAFElEQVR4AQEJAPb/AB94yP/bQSj/E3IEojQ4cK4AAAAASUVORK5CYII=";

        let fixture = tempfile::tempdir().unwrap();
        let release = fixture.path().join("unused");
        let env = [
            ("OPENAI_API_KEY", TEST_KEY.into()),
            ("REAGENT_OPENAI_AUTH", "key".into()),
            ("API_PROXY_URL", String::new()),
            ("API_PROXY_PROVIDER", String::new()),
            ("NO_PROXY", "127.0.0.1".into()),
            ("REAGENT_OPENAI_BASE_URL", stream_provider(release.clone())),
            ("COVALENT_TEST_RELEASE", release.display().to_string()),
        ];
        if !isolated(
            "http::tests::an_unlisted_openai_model_receives_the_pixels_of_an_uploaded_attachment",
            &env,
        ) {
            return;
        }

        // Fail before opening any session if the child did not get the loopback fixture.
        let endpoint = std::env::var("REAGENT_OPENAI_BASE_URL").unwrap_or_default();
        assert!(
            endpoint
                .strip_prefix("http://127.0.0.1:")
                .and_then(|rest| rest.strip_suffix("/v1"))
                .and_then(|port| port.parse::<u16>().ok())
                .is_some_and(|port| port != 0)
                && std::env::var("OPENAI_API_KEY").as_deref() == Ok(TEST_KEY)
                && std::env::var("REAGENT_OPENAI_AUTH").as_deref() == Ok("key")
                && std::env::var("API_PROXY_URL").as_deref() == Ok("")
                && std::env::var("NO_PROXY").as_deref() == Ok("127.0.0.1"),
            "OpenAI fixture must use loopback and the test key"
        );

        let dir = tempfile::tempdir().unwrap();
        let launch = Launch {
            model: Some(MODEL.into()),
            title_model: Some("gpt-6.1-sol".into()),
            ..launch(dir.path())
        };
        let chats = Chats::new(
            Store::open(&dir.path().join("covalent.db")).unwrap(),
            launch,
        );
        let app = open(chats, None, &dir.path().join("web"), &[]);
        let (status, models) = call(&app, "GET", "/api/models", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{models}");
        assert!(!models["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|model| model["id"] == MODEL));

        // The configured default can be recorded without making it a picker choice.
        let (status, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["chat"]["model"], MODEL);
        let id = created["chat"]["id"].as_str().unwrap();
        let png = STANDARD.decode(SWATCH).unwrap();
        let (status, saved) = put(
            &app,
            &format!("/api/chats/{id}/files/color-swatch.png"),
            png,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        let send = json!({"request_id": "r1", "text": "Inspect the color swatch.", "attachments": [saved["path"]]});
        let (status, sent) = call(&app, "POST", &format!("/api/chats/{id}/messages"), send).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let body = settled(&app, id).await;
        assert_eq!(body["messages"][1]["text"], "I see two colors.", "{body}");

        let release = PathBuf::from(std::env::var("COVALENT_TEST_RELEASE").unwrap());
        let log = std::fs::read_to_string(release.with_file_name("view-image.log")).unwrap();
        let requests: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let [first, next] = requests.as_slice() else {
            panic!("expected the turn and the tool follow-up: {log}");
        };
        assert_eq!(first["model"], MODEL);
        assert_eq!(next["model"], MODEL);
        assert!(
            first["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == "view_image"),
            "{first}"
        );
        assert!(
            first["input"]
                .to_string()
                .contains("color-swatch.png (image, "),
            "{first}"
        );
        let output = next["input"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["type"] == "function_call_output" && item["call_id"] == "call_view")
            .expect("view_image result in the next inference request");
        let image = output["output"]
            .as_array()
            .unwrap_or_else(|| panic!("expected a multimodal tool result: {output}"))
            .iter()
            .find(|part| part["type"] == "input_image")
            .unwrap_or_else(|| panic!("missing image pixels: {output}"));
        let encoded = image["image_url"]
            .as_str()
            .unwrap()
            .strip_prefix("data:image/png;base64,")
            .unwrap();
        assert_eq!(
            STANDARD.decode(encoded).unwrap(),
            STANDARD.decode(SWATCH_PREVIEW).unwrap(),
            "view_image preview: {encoded}"
        );
    }

    #[tokio::test]
    async fn mcp_consent_checks_the_full_origin_and_disables_caching() {
        let dir = tempfile::tempdir().unwrap();
        let (_, chats) = app(dir.path(), &[]);
        let router = router(
            chats,
            None,
            &dir.path().join("web"),
            &["mac.tail1234.ts.net".into()],
            Token(TOKEN.into()),
        );
        let cookie = format!("covalent_token={TOKEN}");
        let bearer = format!("Bearer {TOKEN}");
        let body = mcp_consent_decision().to_string();
        let cases: &[(&str, &[(&str, &str)], StatusCode)] = &[
            (
                "localhost:7420",
                &[("origin", "http://localhost:7420")],
                StatusCode::NOT_FOUND,
            ),
            (
                "mac.tail1234.ts.net:443",
                &[
                    ("origin", "https://mac.tail1234.ts.net"),
                    ("sec-fetch-site", "same-origin"),
                ],
                StatusCode::NOT_FOUND,
            ),
            (
                "mac.tail1234.ts.net:443",
                &[("origin", "https://mac.tail1234.ts.net:8443")],
                StatusCode::FORBIDDEN,
            ),
            (
                "[::1]:7420",
                &[("origin", "http://[::1]:7420")],
                StatusCode::NOT_FOUND,
            ),
            (
                "localhost:7420",
                &[("authorization", &bearer)],
                StatusCode::NOT_FOUND,
            ),
            ("localhost:7420", &[], StatusCode::FORBIDDEN),
            (
                "localhost:7420",
                &[("authorization", "Bearer wrong")],
                StatusCode::FORBIDDEN,
            ),
            (
                "localhost:7420",
                &[("origin", "http://localhost:5173")],
                StatusCode::FORBIDDEN,
            ),
            (
                "localhost:7420",
                &[
                    ("origin", "https://localhost:7420"),
                    ("x-forwarded-proto", "https"),
                ],
                StatusCode::FORBIDDEN,
            ),
            (
                "localhost:7420",
                &[("origin", "http://127.0.0.1:7420")],
                StatusCode::FORBIDDEN,
            ),
            (
                "localhost:7420",
                &[("origin", "http://localhost:7420/")],
                StatusCode::FORBIDDEN,
            ),
            (
                "localhost:7420",
                &[
                    ("origin", "http://localhost:7420"),
                    ("origin", "http://localhost:7420"),
                ],
                StatusCode::FORBIDDEN,
            ),
            (
                "localhost:7420",
                &[
                    ("origin", "http://localhost:7420"),
                    ("sec-fetch-site", "same-site"),
                ],
                StatusCode::FORBIDDEN,
            ),
        ];
        for &(host, headers, status) in cases {
            let mut request = Request::post("/api/chats/missing/mcp-consent")
                .header("host", host)
                .header("cookie", &cookie)
                .header("content-type", "application/json");
            for &(name, value) in headers {
                request = request.header(name, value);
            }
            // A valid decision reaches the missing-chat error only after origin validation.
            let response = router
                .clone()
                .oneshot(request.body(Body::from(body.clone())).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{host} {headers:?}");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        for (request_headers, expected) in [
            (&[][..], StatusCode::UNAUTHORIZED),
            (&[("host", "elsewhere.example")][..], StatusCode::FORBIDDEN),
        ] {
            let (status, headers, _) =
                fetch(&router, "/api/chats/missing/mcp-consent", request_headers).await;
            assert_eq!(status, expected);
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");

            let (status, headers, _) = fetch(&router, "/api/chats", request_headers).await;
            assert_eq!(status, expected);
            assert!(!headers.contains_key(header::CACHE_CONTROL));
        }
    }

    fn mcp_consent_decision() -> Value {
        json!({
            "request_id": "request",
            "decision": "allow_once",
            "approval": {
                "approval_id": "approval",
                "deadline_at_ms": 0,
                "run": {
                    "run_id": "run",
                    "session": {"session_id": "missing", "instance_id": "instance"},
                },
            },
        })
    }

    #[tokio::test]
    async fn mcp_consent_caps_the_post_body() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &[]);
        for (size, status) in [
            (MCP_CONSENT_BODY, StatusCode::NOT_FOUND),
            (MCP_CONSENT_BODY + 1, StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            let mut body = mcp_consent_decision().to_string().into_bytes();
            // Pad with legal JSON whitespace so only the byte limit differs.
            body.resize(size, b' ');
            let request = Request::post("/api/chats/missing/mcp-consent")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status, "{size} bytes");
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
    }

    #[tokio::test]
    async fn mcp_consent_rejects_extra_fields_in_nested_approval_refs() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &[]);
        let path = "/api/chats/missing/mcp-consent";
        let body = mcp_consent_decision();
        assert_eq!(
            call(&app, "POST", path, body.clone()).await.0,
            StatusCode::NOT_FOUND,
        );
        for target in ["/approval/run", "/approval/run/session"] {
            let mut malformed = body.clone();
            malformed.pointer_mut(target).unwrap()["extra"] = json!(true);
            let (status, error) = call(&app, "POST", path, malformed).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{target}");
            assert_eq!(error["error"], "invalid_argument");
        }
    }

    #[tokio::test]
    async fn requests_addressed_to_or_sent_from_another_site_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = app(dir.path(), &[]);
        for headers in [
            &[("host", "127.0.0.1:7420")][..],
            &[
                ("host", "localhost:5173"),
                ("origin", "http://localhost:5173"),
            ],
            &[("host", "[::1]:7420")],
            &[],
        ] {
            let (status, _, _) = fetch(&app, "/api/chats", headers).await;
            assert_eq!(status, StatusCode::OK, "{headers:?}");
        }
        for headers in [
            &[("host", "covalent.example:7420")][..],
            &[
                ("host", "127.0.0.1:7420"),
                ("origin", "https://elsewhere.example"),
            ],
            &[("host", "127.0.0.1:7420"), ("origin", "null")],
            &[("host", "localhost.example")],
            &[("host", "mac.tail1234.ts.net")],
        ] {
            let (status, _, _) = fetch(&app, "/api/chats", headers).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
        }

        // A name Covalent was given is answered too, in Host and Origin, and only that name.
        let (_, chats) = super::tests::app(dir.path(), &[]);
        let given = ["Mac.Tail1234.ts.net".to_owned()];
        let named = open(chats, None, &dir.path().join("web"), &given);
        let tailnet = [
            ("host", "mac.tail1234.ts.net"),
            ("origin", "https://mac.tail1234.ts.net"),
        ];
        let (status, _, _) = fetch(&named, "/api/chats", &tailnet).await;
        assert_eq!(status, StatusCode::OK);
        let other = [("host", "other.tail1234.ts.net")];
        let (status, _, _) = fetch(&named, "/api/chats", &other).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn work_return_paths_and_public_install_assets() {
        let dir = tempfile::tempdir().unwrap();
        let web = dir.path().join("web");
        std::fs::create_dir(&web).unwrap();
        let assets = [
            "/manifest.webmanifest",
            "/icon-192.png",
            "/icon-512.png",
            "/apple-touch-icon.png",
        ];
        for path in assets {
            std::fs::write(web.join(&path[1..]), b"public").unwrap();
        }
        let (_, chats) = app(dir.path(), &[]);
        let guarded = router(chats, None, &web, &[], Token(TOKEN.into()));
        for path in assets {
            let (status, _, body) = fetch(&guarded, path, &[]).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(&body[..], b"public");
            let (status, _, _) = fetch(&guarded, path, &[("host", "elsewhere.example")]).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        for path in [
            "/icon-192.png/other",
            "/sw.js",
            "/manifest.webmanifest.extra",
        ] {
            let (status, _, _) = fetch(&guarded, path, &[]).await;
            assert_eq!(status, StatusCode::SEE_OTHER, "{path}");
        }
        for path in ["/work", "/j/0123456789abcdef"] {
            assert_eq!(return_path(path), Some(path));
            let (status, headers, _) = fetch(&guarded, path, &[]).await;
            assert_eq!(status, StatusCode::SEE_OTHER);
            assert_eq!(headers[header::LOCATION], format!("/login?next={path}"));
        }
        for path in [
            "/work/",
            "/j/0123456789abcdeF",
            "/j/0123456789abcde",
            "/j/0123456789abcdef/extra",
            "//evil.example",
        ] {
            assert_eq!(return_path(path), None, "{path}");
        }
    }

    #[tokio::test]
    async fn without_the_token_the_api_refuses_and_a_page_goes_to_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let (_, chats) = app(dir.path(), &[]);
        let guarded = router(
            chats,
            None,
            &dir.path().join("web"),
            &[],
            Token(TOKEN.into()),
        );
        let bearer = format!("Bearer {TOKEN}");
        let cookie = format!("theme=dark; covalent_token={TOKEN}");

        // This machine's own name earns nothing: behind a proxy every request carries it.
        for headers in [
            &[][..],
            &[("host", "127.0.0.1:7420")],
            &[("authorization", "Bearer another-token")],
            &[("cookie", "covalent_token=another-token")],
            &[("cookie", "not_covalent_token=a-token-only-these-tests-know")],
        ] {
            let (status, _, body) = fetch(&guarded, "/api/chats", headers).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{headers:?}");
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["error"], "unauthorized");
            let (status, headers, _) = fetch(&guarded, "/", headers).await;
            assert_eq!(status, StatusCode::SEE_OTHER);
            assert_eq!(headers[header::LOCATION], "/login");
        }
        for headers in [
            &[("authorization", bearer.as_str())][..],
            &[("cookie", cookie.as_str())],
        ] {
            let (status, _, _) = fetch(&guarded, "/api/chats", headers).await;
            assert_eq!(status, StatusCode::OK, "{headers:?}");
        }

        let (status, _, page) = fetch(&guarded, "/login", &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(String::from_utf8_lossy(&page).contains("name=\"token\""));
    }

    #[tokio::test]
    async fn signing_in_with_the_token_sets_the_cookie_that_opens_the_api() {
        let dir = tempfile::tempdir().unwrap();
        let (_, chats) = app(dir.path(), &[]);
        let given = ["mac.tail1234.ts.net".to_owned()];
        let guarded = router(
            chats,
            None,
            &dir.path().join("web"),
            &given,
            Token(TOKEN.into()),
        );
        let post = |host: &'static str, token: &str| {
            let request = Request::post("/login")
                .header("host", host)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!("token={token}")))
                .unwrap();
            guarded.clone().oneshot(request)
        };

        let wrong = post("127.0.0.1:7420", "another-token").await.unwrap();
        assert_eq!(wrong.status(), StatusCode::OK);
        assert!(!wrong.headers().contains_key(header::SET_COOKIE));
        let page = wrong.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&page).contains("not this Covalent's token"));

        // Pasted text often brings a space or a line end with it.
        let local = post("127.0.0.1:7420", &format!("+{TOKEN}%0A"))
            .await
            .unwrap();
        assert_eq!(local.status(), StatusCode::SEE_OTHER);
        assert_eq!(local.headers()[header::LOCATION], "/");
        let cookie = local.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.contains("HttpOnly") && !cookie.contains("Secure"),
            "{cookie}"
        );
        let pair = cookie.split(';').next().unwrap();
        let (status, _, _) = fetch(&guarded, "/api/chats", &[("cookie", pair)]).await;
        assert_eq!(status, StatusCode::OK);

        // A name other than this machine's own is reached over HTTPS, and the cookie stays there.
        let named = post("mac.tail1234.ts.net", TOKEN).await.unwrap();
        let cookie = named.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.ends_with("; Secure"), "{cookie}");
    }
}
