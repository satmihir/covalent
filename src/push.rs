//! Notifications are decided on a private thread, never under a chat or async-runtime lock.
mod send;
mod store;

use crate::jobs::{Job, Left};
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

struct Message {
    sub: send::Subscription,
    key: Vec<u8>,
    topic: String,
    payload: Vec<u8>,
}
type Workers = Arc<Mutex<HashMap<String, mpsc::Sender<Message>>>>;

pub struct Push {
    store: Arc<Store>,
    jobs: Option<mpsc::Sender<Job>>,
}
impl Push {
    pub fn new(data: PathBuf) -> Arc<Push> {
        let store = Arc::new(Store::new(data));
        let (tx, rx) = mpsc::channel();
        let work_store = store.clone();
        let started = std::thread::Builder::new()
            .name("push-decisions".into())
            .spawn(move || {
                let workers: Workers = Arc::new(Mutex::new(HashMap::new()));
                for job in rx {
                    if let Err(e) = decide(&work_store, &workers, &job) {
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
        Arc::new(Push { store, jobs })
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
fn decide(store: &Arc<Store>, workers: &Workers, job: &Job) -> Result<(), String> {
    let active = matches!(job.state.as_str(), "working" | "waiting");
    if active {
        if let Some(q) = job.question.as_ref().filter(|q| q.state == "open") {
            notify(
                store,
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
        notify(store, workers, job, "ended", &ending, body, vec![], old)?;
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
            notify(store, workers, job, "pull", &id, &body, vec![], false)?;
        }
    }
    if active {
        if let Some(left) = job.left.as_ref().filter(|left| left.slipped) {
            notify(
                store,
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
/// Pull_news is what to tell the owner about a pull request that waits for them.
fn pull_news(pull: &Value) -> Option<String> {
    let failing: Vec<_> = pull["failing"].as_array().into_iter().flatten().collect();
    let what = match pull["status"].as_str()? {
        "ready" => "is ready to merge.".to_string(),
        "failing" => match failing[..] {
            [one] => format!("failed a check: {}.", one.as_str().unwrap_or("unnamed")),
            _ => format!("failed {} checks.", failing.len()),
        },
        "conflicts" => "has merge conflicts.".into(),
        "changes" => "got a review that asks for changes.".into(),
        _ => return None,
    };
    Some(format!("Pull request {} {what}", pull["number"]))
}
fn notify(
    store: &Arc<Store>,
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
    let subscriptions = store.list()?;
    if subscriptions.is_empty() {
        return Ok(());
    }
    let key = store.key()?;
    let payload = serde_json::to_vec(&json!({"kind":kind,"job":job.id,"title":cut(&job.title, 200, 300),"body":cut(body, 1500, 2200),"url":format!("/j/{}", job.id),"options": options.iter().take(4).map(|s| cut(s, 200, 300)).collect::<Vec<_>>() })).map_err(|e| e.to_string())?;
    // The encrypted record adds 103 bytes. Never exceed the usual 4096 byte service limit.
    if payload.len() > 3993 {
        return Err("Push notification is too large.".into());
    }
    for sub in subscriptions {
        enqueue(
            workers,
            store,
            Message {
                sub,
                key: key.clone(),
                topic: job.id.clone(),
                payload: payload.clone(),
            },
        );
    }
    Ok(())
}
fn enqueue(workers: &Workers, store: &Arc<Store>, msg: Message) {
    let endpoint = msg.sub.endpoint.clone();
    let mut map = workers.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sender) = map.get(&endpoint) {
        if sender
            .send(Message {
                sub: msg.sub.clone(),
                key: msg.key.clone(),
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
                let subscription_keys = (
                    message.sub.keys.p256dh.clone(),
                    message.sub.keys.auth.clone(),
                );
                if expired.contains(&subscription_keys) {
                    continue;
                }
                match send::deliver_inner(
                    &message.sub,
                    &message.key,
                    &message.topic,
                    &message.payload,
                ) {
                    Ok(send::Outcome::Delivered) => {}
                    Ok(send::Outcome::Gone) => {
                        expired.insert(subscription_keys);
                        if let Err(e) = store.remove_matching(&message.sub) {
                            eprintln!("Could not remove expired push subscription: {e}");
                        }
                    }
                    Ok(send::Outcome::Failed(e)) | Err(e) => eprintln!("Push delivery failed: {e}"),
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
fn info(store: &Store) -> Result<Value, String> {
    Ok(json!({"key":send::public_key(&store.key()?)?, "prefs":store.prefs()?}))
}
async fn get_push(State(push): State<Arc<Push>>) -> Result<Json<Value>, ApiError> {
    blocking(move || info(&push.store)).await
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
        let prefs = push.store.update_prefs(update)?;
        Ok(json!({"key":send::public_key(&push.store.key()?)?, "prefs":prefs}))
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
/// Test_device sends one notification to the device that asks, and says what came of it.
async fn test_device(
    State(push): State<Arc<Push>>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let endpoint = map
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("Expected a subscription endpoint."))?
        .to_string();
    let refused = blocking(move || {
        let Some(sub) = push.store.list()?.into_iter().find(|s| s.endpoint == endpoint) else {
            return Ok(json!("This device is not signed up. Turn notifications on again."));
        };
        let payload = json!({"kind":"test","title":"Covalent can reach you","body":"This is how a notification looks on this device.","url":"/work"});
        let key = push.store.key()?;
        Ok(match send::deliver_inner(&sub, &key, "test", payload.to_string().as_bytes()) {
            Ok(send::Outcome::Delivered) => Value::Null,
            Ok(send::Outcome::Gone) => {
                push.store.remove_matching(&sub)?;
                json!("This device's sign-up had expired. Turn notifications on again.")
            }
            Ok(send::Outcome::Failed(e)) | Err(e) => {
                eprintln!("Push delivery failed: {e}");
                json!("The browser's notification service did not take it. Try again in a minute.")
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
        .route("/api/push/test", post(test_device))
        .route(
            "/api/push/subscriptions",
            post(subscribe).delete(unsubscribe),
        )
}

#[cfg(test)]
mod tests;
