//! Notifications are decided on a private thread, never under a chat or async-runtime lock.
mod apple;
mod send;
mod store;

use crate::jobs::{Job, Left};
use apple::{Apple, Phone};
use axum::{
    extract::{rejection::JsonRejection, FromRef, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use store::{PrefsUpdate, Store};

/// Device is where a notification goes, with the key it is sent with.
#[derive(Clone)]
enum Device {
    Browser(send::Subscription, Vec<u8>),
    Phone(Phone, Arc<Apple>),
}
impl Device {
    fn address(&self) -> &str {
        match self {
            Device::Browser(sub, _) => &sub.endpoint,
            Device::Phone(phone, _) => &phone.token,
        }
    }
    /// Identity changes when a device signs up again under the same address.
    fn identity(&self) -> (String, String) {
        match self {
            Device::Browser(sub, _) => (sub.keys.p256dh.clone(), sub.keys.auth.clone()),
            Device::Phone(phone, _) => (phone.token.clone(), String::new()),
        }
    }
    fn deliver(&self, topic: &str, payload: &[u8]) -> Answer {
        match self {
            Device::Browser(sub, key) => {
                let sent = send::post(sub, key, topic, payload);
                let gone = sent.as_ref().map(ToString::to_string).unwrap_or_default();
                Answer::new(&sub.endpoint, sent.map(send::Outcome::of), &gone)
            }
            Device::Phone(phone, apple) => apple.deliver(phone, topic, payload),
        }
    }
    fn kind(&self) -> &'static str {
        match self {
            Device::Browser(..) => "browser",
            Device::Phone(..) => "iphone",
        }
    }
    /// Send delivers a notification, writes what came of it in the log, and forgets a device
    /// that is not signed up any more.
    fn send(&self, store: &Store, topic: &str, payload: &[u8]) -> send::Outcome {
        let answer = self.deliver(topic, payload);
        if let Some(reason) = &answer.reason {
            eprintln!("Push delivery failed: {reason}");
        }
        let logged = store.log(&store::Entry {
            at_ms: now_ms(),
            said: serde_json::from_slice(payload).unwrap_or_default(),
            device: self.kind().into(),
            service: answer.service,
            reason: answer.reason,
        });
        if let Err(e) = logged {
            eprintln!("Could not log a notification: {e}");
        }
        if matches!(answer.outcome, send::Outcome::Gone) {
            if let Err(e) = self.forget(store) {
                eprintln!("Could not remove expired push subscription: {e}");
            }
        }
        answer.outcome
    }
    fn forget(&self, store: &Store) -> Result<(), String> {
        match self {
            Device::Browser(sub, _) => store.remove_matching(sub),
            Device::Phone(phone, _) => store.remove_phone(&phone.token),
        }
    }
}
/// Answer is what came of one delivery.
struct Answer {
    outcome: send::Outcome,
    /// service is the host that was asked, which gives nothing of the device's address away.
    service: String,
    /// reason says why the service did not take it.
    reason: Option<String>,
}
impl Answer {
    /// New reads the answer of the service at `url`. `gone` is its word for a device that is
    /// not signed up any more.
    fn new(url: &str, sent: Result<send::Outcome, String>, gone: &str) -> Answer {
        let outcome = sent.unwrap_or_else(send::Outcome::Failed);
        let host = reqwest::Url::parse(url).ok();
        Answer {
            service: host
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default(),
            reason: match &outcome {
                send::Outcome::Delivered => None,
                send::Outcome::Gone => {
                    Some(format!("This device is not signed up any more: {gone}."))
                }
                send::Outcome::Failed(why) => Some(why.clone()),
            },
            outcome,
        }
    }
}
struct Message {
    device: Device,
    topic: String,
    payload: Vec<u8>,
}
type Workers = Arc<Mutex<HashMap<String, mpsc::Sender<Message>>>>;

pub struct Push {
    store: Arc<Store>,
    /// apple is the key for the iPhone app, or why there is none.
    apple: Result<Arc<Apple>, String>,
    jobs: Option<mpsc::Sender<Job>>,
}
impl Push {
    pub fn new(data: PathBuf) -> Arc<Push> {
        let apple = match Apple::from_env() {
            Ok(Some(apple)) => {
                if let Some(host) = apple.elsewhere() {
                    println!("covalent: iPhone notifications go to {host}");
                }
                Ok(Arc::new(apple))
            }
            Ok(None) => Err("Covalent has no Apple push key yet.".to_string()),
            Err(e) => {
                eprintln!("Could not set up iPhone notifications: {e}");
                Err(e)
            }
        };
        Push::with_apple(data, apple)
    }
    fn with_apple(data: PathBuf, apple: Result<Arc<Apple>, String>) -> Arc<Push> {
        let store = Arc::new(Store::new(data));
        let (tx, rx) = mpsc::channel();
        let work_store = store.clone();
        let work_apple = apple.clone().ok();
        let started = std::thread::Builder::new()
            .name("push-decisions".into())
            .spawn(move || {
                let workers: Workers = Arc::new(Mutex::new(HashMap::new()));
                for job in rx {
                    if let Err(e) = decide(&work_store, work_apple.as_ref(), &workers, &job) {
                        eprintln!("Could not prepare push notification: {e}");
                    }
                }
            });
        let jobs = match started {
            Ok(_) => Some(tx),
            Err(e) => {
                eprintln!("Could not start push notifications: {e}");
                None
            }
        };
        Arc::new(Push { store, apple, jobs })
    }
    pub fn saw(&self, job: &Job) {
        if let Some(sender) = &self.jobs {
            if sender.send(job.clone()).is_err() {
                eprintln!("Push notification worker is unavailable.");
            }
        }
    }
}
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}
fn time_left(left: &Left, now: i64) -> String {
    let elapsed = now.saturating_sub(left.at_ms).max(0) / 15_000 * 15_000;
    let low = left.low_ms.saturating_sub(elapsed).max(0) / 60_000;
    let remaining = left.high_ms.saturating_sub(elapsed);
    if remaining < 60_000 {
        return "Under a minute left".into();
    }
    let high = remaining.saturating_add(59_999) / 60_000;
    if low == 0 || low == high {
        format!("About {high} min left")
    } else {
        format!("About {low} to {high} min left")
    }
}
// Bound both UTF-8 and the JSON-escaped form, including the ellipsis.
fn cut(text: &str, max_bytes: usize, max_json: usize) -> String {
    let mut end = 0;
    let mut encoded = 2;
    for (i, c) in text.char_indices() {
        let n = c.len_utf8();
        let cost = match c {
            '"' | '\\' => 2,
            '\u{0000}'..='\u{001f}' => {
                if matches!(c, '\n' | '\r' | '\t' | '\u{0008}' | '\u{000c}') {
                    2
                } else {
                    6
                }
            }
            _ => n,
        };
        if i + n > max_bytes || encoded + cost > max_json {
            break;
        }
        end = i + n;
        encoded += cost;
    }
    if end == text.len() {
        return text.to_string();
    }
    while end > 0 && (end + 3 > max_bytes || encoded + 3 > max_json) {
        let (i, c) = text[..end].char_indices().next_back().unwrap();
        let cost = match c {
            '"' | '\\' => 2,
            '\u{0000}'..='\u{001f}' => {
                if matches!(c, '\n' | '\r' | '\t' | '\u{0008}' | '\u{000c}') {
                    2
                } else {
                    6
                }
            }
            _ => c.len_utf8(),
        };
        encoded -= cost;
        end = i;
    }
    format!("{}…", &text[..end])
}
fn decide(
    store: &Arc<Store>,
    apple: Option<&Arc<Apple>>,
    workers: &Workers,
    job: &Job,
) -> Result<(), String> {
    let active = matches!(job.state.as_str(), "working" | "waiting");
    if active {
        if let Some(q) = job.question.as_ref().filter(|q| q.state == "open") {
            notify(
                store,
                apple,
                workers,
                job,
                "question",
                &q.id,
                &q.text,
                q.options.iter().map(|o| o.label.clone()).collect(),
                false,
            )?;
        }
    }
    if matches!(job.state.as_str(), "finished" | "failed" | "lost") {
        let fallback = match job.state.as_str() {
            "failed" => "The job did not work out.",
            "lost" => "Covalent lost track of the job.",
            _ => "The job finished.",
        };
        let body = job
            .result
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| job.note.as_deref().filter(|s| !s.trim().is_empty()))
            .unwrap_or(fallback);
        let old = job
            .ended_at_ms
            .map(|end| now_ms().saturating_sub(end) > 3_600_000)
            .unwrap_or(false);
        // A job ends once for each stretch of work, and each ending is news.
        let ending = format!("{}:{}", job.id, job.ended_at_ms.unwrap_or(0));
        notify(
            store,
            apple,
            workers,
            job,
            "ended",
            &ending,
            body,
            vec![],
            old,
        )?;
    }
    // A session at work may be seeing to its pull request already.
    if let Some(pull) = job
        .pull
        .as_ref()
        .filter(|_| !active && job.closed_at_ms.is_none())
    {
        if let Some(body) = pull_news(pull) {
            let text = |key: &str| pull[key].as_str().unwrap_or("");
            let id = format!("{}@{}:{}", text("url"), text("head"), text("status"));
            notify(
                store,
                apple,
                workers,
                job,
                "pull",
                &id,
                &body,
                vec![],
                false,
            )?;
        }
    }
    if active {
        if let Some(left) = job.left.as_ref().filter(|left| left.slipped) {
            notify(
                store,
                apple,
                workers,
                job,
                "late",
                &format!("{}:{}", job.id, job.since_ms),
                &time_left(left, now_ms()),
                vec![],
                false,
            )?;
        }
    }
    Ok(())
}
/// NAMED bounds how many failing checks a notification names.
const NAMED: usize = 5;
/// Pull_news is what to tell the owner about a pull request that waits for them.
fn pull_news(pull: &Value) -> Option<String> {
    let failing: Vec<_> = pull["failing"].as_array().into_iter().flatten().collect();
    let named = |check: &Value| check.as_str().unwrap_or("unnamed").to_owned();
    let what = match pull["status"].as_str()? {
        "ready" => "is ready to merge.".to_string(),
        "failing" => match failing[..] {
            [one] => format!("failed a check: {}.", named(one)),
            [] => "failed a check.".into(),
            _ => {
                let names: Vec<_> = failing.iter().take(NAMED).map(|name| named(name)).collect();
                let more = match failing.len().saturating_sub(NAMED) {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                format!(
                    "failed {} checks: {}{more}.",
                    failing.len(),
                    names.join(", ")
                )
            }
        },
        "conflicts" => "has merge conflicts.".into(),
        "changes" => "got a review that asks for changes.".into(),
        _ => return None,
    };
    Some(format!("Pull request {} {what}", pull["number"]))
}
fn notify(
    store: &Arc<Store>,
    apple: Option<&Arc<Apple>>,
    workers: &Workers,
    job: &Job,
    kind: &str,
    id: &str,
    body: &str,
    options: Vec<String>,
    old: bool,
) -> Result<(), String> {
    if !store.mark_once(kind, id)? || old {
        return Ok(());
    }
    let prefs = store.prefs()?;
    if !match kind {
        "question" => prefs.question,
        "ended" => prefs.ended,
        "late" => prefs.late,
        "pull" => prefs.pull,
        _ => false,
    } {
        return Ok(());
    }
    let mut devices = Vec::new();
    let subscriptions = store.list()?;
    if !subscriptions.is_empty() {
        let key = store.key()?;
        let browser = |sub| Device::Browser(sub, key.clone());
        devices.extend(subscriptions.into_iter().map(browser));
    }
    if let Some(apple) = apple {
        let phone = |phone| Device::Phone(phone, apple.clone());
        devices.extend(store.phones()?.into_iter().map(phone));
    }
    if devices.is_empty() {
        return Ok(());
    }
    let payload = serde_json::to_vec(&json!({"kind":kind,"job":job.id,"title":cut(&job.title, 200, 300),"body":cut(body, 1500, 2200),"url":format!("/j/{}", job.id),"options": options.iter().take(4).map(|s| cut(s, 200, 300)).collect::<Vec<_>>() })).map_err(|e| e.to_string())?;
    // The encrypted record adds 103 bytes. Never exceed the usual 4096 byte service limit.
    if payload.len() > 3993 {
        return Err("Push notification is too large.".into());
    }
    for device in devices {
        enqueue(
            workers,
            store,
            Message {
                device,
                topic: job.id.clone(),
                payload: payload.clone(),
            },
        );
    }
    Ok(())
}
fn enqueue(workers: &Workers, store: &Arc<Store>, msg: Message) {
    let endpoint = msg.device.address().to_string();
    let mut map = workers.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sender) = map.get(&endpoint) {
        if sender
            .send(Message {
                device: msg.device.clone(),
                topic: msg.topic.clone(),
                payload: msg.payload.clone(),
            })
            .is_ok()
        {
            return;
        }
        map.remove(&endpoint);
    }
    let (tx, rx) = mpsc::channel();
    if tx.send(msg).is_err() {
        return;
    }
    map.insert(endpoint.clone(), tx);
    let workers = workers.clone();
    let store = store.clone();
    let endpoint_for_thread = endpoint.clone();
    let started = std::thread::Builder::new()
        .name("push-device".into())
        .spawn(move || {
            let mut expired = HashSet::new();
            loop {
                let message = {
                    let mut map = workers.lock().unwrap_or_else(|e| e.into_inner());
                    match rx.try_recv() {
                        Ok(msg) => msg,
                        Err(_) => {
                            map.remove(&endpoint_for_thread);
                            break;
                        }
                    }
                };
                let identity = message.device.identity();
                if expired.contains(&identity) {
                    continue;
                }
                let sent = message
                    .device
                    .send(&store, &message.topic, &message.payload);
                if matches!(sent, send::Outcome::Gone) {
                    expired.insert(identity);
                }
            }
        });
    if let Err(e) = started {
        map.remove(&endpoint);
        eprintln!("Could not start push delivery: {e}");
    }
}

type ApiError = (StatusCode, Json<Value>);
fn bad(message: &str) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":"invalid_argument","message":message})),
    )
}
fn internal(message: String) -> ApiError {
    eprintln!("Push storage failed: {message}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":"internal","message":"Could not access notification settings."})),
    )
}
async fn blocking<F>(f: F) -> Result<Json<Value>, ApiError>
where
    F: FnOnce() -> Result<Value, String> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| internal(e.to_string()))?
        .map(Json)
        .map_err(internal)
}
fn object(
    body: Result<Json<Value>, JsonRejection>,
) -> Result<serde_json::Map<String, Value>, ApiError> {
    match body {
        Ok(Json(Value::Object(map))) => Ok(map),
        _ => Err(bad("Expected a valid JSON object.")),
    }
}
fn info(push: &Push) -> Result<Value, String> {
    Ok(
        json!({"key":send::public_key(&push.store.key()?)?, "prefs":push.store.prefs()?, "phone":push.apple.is_ok()}),
    )
}
async fn get_push(State(push): State<Arc<Push>>) -> Result<Json<Value>, ApiError> {
    blocking(move || info(&push)).await
}
async fn prefs(
    State(push): State<Arc<Push>>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    if map.iter().any(|(k, v)| {
        !matches!(k.as_str(), "question" | "ended" | "late" | "pull") || !v.is_boolean()
    }) {
        return Err(bad("Notification preferences must be booleans."));
    }
    let update = PrefsUpdate {
        question: map.get("question").and_then(Value::as_bool),
        ended: map.get("ended").and_then(Value::as_bool),
        late: map.get("late").and_then(Value::as_bool),
        pull: map.get("pull").and_then(Value::as_bool),
    };
    blocking(move || {
        push.store.update_prefs(update)?;
        info(&push)
    })
    .await
}
async fn subscribe(
    State(push): State<Arc<Push>>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    if !map.get("keys").is_some_and(Value::is_object) {
        return Err(bad("Expected push subscription keys."));
    }
    let sub: send::Subscription = serde_json::from_value(Value::Object(map))
        .map_err(|_| bad("Expected a valid push subscription."))?;
    sub.validate().map_err(|e| bad(&e))?;
    blocking(move || {
        push.store.add(&sub)?;
        Ok(json!({}))
    })
    .await
}
/// Add_phone signs up the iPhone app, which has asked iOS for a device token.
async fn add_phone(
    State(push): State<Arc<Push>>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let text = |key: &str| {
        map.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let phone = Phone {
        token: text("token").to_ascii_lowercase(),
        app: text("app"),
    };
    phone.validate().map_err(|e| bad(&e))?;
    blocking(move || {
        push.store.add_phone(&phone)?;
        Ok(json!({}))
    })
    .await
}
/// Test_device sends one notification to the device that asks, and says what came of it.
async fn test_device(
    State(push): State<Arc<Push>>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_string);
    let (endpoint, token) = (text("endpoint"), text("phone"));
    if endpoint.is_none() && token.is_none() {
        return Err(bad("Expected a subscription endpoint or a phone's token."));
    }
    let refused = blocking(move || {
        let device = match token {
            Some(token) => {
                let apple = match &push.apple {
                    Ok(apple) => apple.clone(),
                    Err(why) => return Ok(json!(why)),
                };
                let mut phones = push.store.phones()?.into_iter();
                phones
                    .find(|p| p.token.eq_ignore_ascii_case(&token))
                    .map(|phone| Device::Phone(phone, apple))
            }
            None => {
                let key = push.store.key()?;
                let mut subs = push.store.list()?.into_iter();
                subs.find(|s| Some(&s.endpoint) == endpoint.as_ref())
                    .map(|sub| Device::Browser(sub, key))
            }
        };
        let Some(device) = device else {
            return Ok(json!("This device is not signed up. Turn notifications on again."));
        };
        let payload = json!({"kind":"test","title":"Covalent can reach you","body":"This is how a notification looks on this device.","url":"/work"});
        Ok(match device.send(&push.store, "test", payload.to_string().as_bytes()) {
            send::Outcome::Delivered => Value::Null,
            send::Outcome::Gone => {
                json!("This device's sign-up had expired. Turn notifications on again.")
            }
            send::Outcome::Failed(_) => {
                json!("The notification service did not take it. Covalent's log says why.")
            }
        })
    })
    .await?;
    match refused.0.as_str() {
        None => Ok(Json(json!({}))),
        Some(message) => Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"not_sent","message":message})),
        )),
    }
}
/// Log lists what became of the notifications sent, newest first.
async fn log(State(push): State<Arc<Push>>) -> Result<Json<Value>, ApiError> {
    blocking(move || Ok(json!({"entries": push.store.entries()?}))).await
}
async fn unsubscribe(
    State(push): State<Arc<Push>>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let endpoint = map
        .get("endpoint")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| bad("Expected a subscription endpoint."))?
        .to_string();
    blocking(move || {
        push.store.remove(&endpoint)?;
        Ok(json!({}))
    })
    .await
}
pub fn routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    Arc<Push>: FromRef<S>,
{
    Router::new()
        .route("/api/push", get(get_push))
        .route("/api/push/prefs", put(prefs))
        .route("/api/push/phones", post(add_phone))
        .route("/api/push/test", post(test_device))
        .route("/api/push/log", get(log))
        .route(
            "/api/push/subscriptions",
            post(subscribe).delete(unsubscribe),
        )
}

#[cfg(test)]
mod tests;
