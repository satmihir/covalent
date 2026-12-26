use super::*;
use crate::jobs::{Choice, Question};
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::{aead, agreement, rand::SystemRandom};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use tower::ServiceExt;

fn job() -> Job {
    Job {
        id: "job123".into(),
        chat_id: "chat".into(),
        message_id: None,
        session_id: "s".into(),
        backend: "test".into(),
        name: "test".into(),
        repo: "repo".into(),
        title: "Test work".into(),
        state: "working".into(),
        doing: None,
        done: None,
        total: None,
        action: None,
        result: None,
        evidence: None,
        note: None,
        git: None,
        notice_id: None,
        has_reply: false,
        step: None,
        earlier: vec![],
        notice_ids: vec![],
        pull: None,
        closed_at_ms: None,
        since_ms: now_ms(),
        started_at_ms: now_ms(),
        ended_at_ms: None,
        question: Some(Question {
            id: "q1".into(),
            text: "Choose?".into(),
            options: vec![
                Choice {
                    label: "Yes".into(),
                    cost: None,
                },
                Choice {
                    label: "No".into(),
                    cost: None,
                },
            ],
            state: "open".into(),
            answer: None,
            asked_at_ms: now_ms(),
            answered_at_ms: None,
        }),
        left: None,
        charts: vec![],
        items: vec![],
    }
}
fn marked(dir: &std::path::Path, kind: &str, id: &str) -> bool {
    rusqlite::Connection::open(dir.join("push.db"))
        .unwrap()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sent WHERE kind=?1 AND (id=?2 OR id LIKE ?2 || ':%'))",
            [kind, id],
            |r| r.get(0),
        )
        .unwrap_or(false)
}
fn wait_until(mut test: impl FnMut() -> bool) {
    let start = Instant::now();
    while !test() {
        assert!(start.elapsed() < Duration::from_secs(30), "timed out");
        thread::sleep(Duration::from_millis(10));
    }
}
// The decision worker marks before reading preferences and subscriptions. A later,
// old-ended job acts as a barrier without producing another notification.
fn wait_for_decisions(push: &Push, dir: &std::path::Path, id: &str) {
    let mut sentinel = job();
    sentinel.id = id.into();
    sentinel.state = "failed".into();
    sentinel.question = None;
    sentinel.ended_at_ms = Some(now_ms() - 3_600_001);
    push.saw(&sentinel);
    wait_until(|| marked(dir, "ended", id));
}
struct Fake {
    sub: send::Subscription,
    seen: mpsc::Receiver<Value>,
    stop: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Fake {
    fn new(status: u16, hang: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let private =
            agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new())
                .unwrap();
        let public = private.compute_public_key().unwrap().as_ref().to_vec();
        let auth = vec![7; 16];
        let sub = send::Subscription {
            endpoint: format!("http://{}/private-token", listener.local_addr().unwrap()),
            keys: send::Keys {
                p256dh: URL_SAFE_NO_PAD.encode(&public),
                auth: URL_SAFE_NO_PAD.encode(&auth),
            },
        };
        let (tx, seen) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(!hang));
        let stop2 = stop.clone();
        let release2 = release.clone();
        let thread = thread::spawn(move || {
            let mut private = Some(private);
            while !stop2.load(Ordering::SeqCst) {
                let (mut stream, _) = match listener.accept() {
                    Ok(v) => v,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                // macOS hands the listener's nonblocking mode on to its connections.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0; 4096];
                let head = loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let headers = String::from_utf8(bytes[..head].to_vec())
                    .unwrap()
                    .to_ascii_lowercase();
                assert!(headers.contains("content-encoding: aes128gcm"));
                assert!(headers.contains("topic: job123") || headers.contains("topic: test"));
                let length: usize = headers
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                while bytes.len() < head + length {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                }
                let body = &bytes[head..head + length];
                assert!(body.len() <= 4096);
                let value = if let Some(private) = private.take() {
                    let peer =
                        agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &body[21..86]);
                    agreement::agree_ephemeral(private, &peer, |shared| {
                        let (_, key, nonce) =
                            send::derived(shared, &auth, &public, &body[21..86], &body[..16]);
                        let key = aead::LessSafeKey::new(
                            aead::UnboundKey::new(&aead::AES_128_GCM, &key).unwrap(),
                        );
                        let mut encrypted = body[86..].to_vec();
                        let plain = key
                            .open_in_place(
                                aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
                                aead::Aad::empty(),
                                &mut encrypted,
                            )
                            .unwrap();
                        assert_eq!(plain.last(), Some(&2));
                        serde_json::from_slice(&plain[..plain.len() - 1]).unwrap()
                    })
                    .unwrap()
                } else {
                    json!({"additional":true})
                };
                let _ = tx.send(value);
                while !release2.load(Ordering::SeqCst) && !stop2.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        Self {
            sub,
            seen,
            stop,
            release,
            thread: Some(thread),
        }
    }
    fn recv(&self) -> Value {
        self.seen.recv_timeout(Duration::from_secs(30)).unwrap()
    }
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.release.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[test]
fn question_end_restart_and_old_end() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let fake = Fake::new(201, false);
    push.store.add(&fake.sub).unwrap();
    let mut j = job();
    // A locked database must not block the caller of saw.
    let db = rusqlite::Connection::open(dir.path().join("push.db")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let start = Instant::now();
    for _ in 0..10 {
        push.saw(&j);
    }
    let elapsed = start.elapsed();
    db.execute_batch("COMMIT").unwrap();
    assert!(
        elapsed < Duration::from_secs(3),
        "saw blocked for {elapsed:?}"
    );
    let payload = fake.recv();
    assert_eq!(payload["kind"], "question");
    assert_eq!(payload["body"], "Choose?");
    assert_eq!(payload["options"], json!(["Yes", "No"]));
    assert_eq!(payload["url"], "/j/job123");
    j.state = "finished".into();
    j.ended_at_ms = Some(now_ms());
    j.result = Some("All done".into());
    push.saw(&j);
    assert_eq!(fake.recv()["additional"], true);
    wait_until(|| marked(dir.path(), "ended", "job123"));
    drop(push);
    let push = Push::new(dir.path().into());
    push.saw(&j);
    let mut old = j.clone();
    old.id = "old".into();
    old.ended_at_ms = Some(now_ms() - 3_600_001);
    push.saw(&old);
    wait_until(|| marked(dir.path(), "ended", "old"));
    assert!(fake.seen.recv_timeout(Duration::from_millis(300)).is_err());
}
#[test]
fn switches_stopped_late_and_gone() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let gone = Fake::new(410, false);
    push.store.add(&gone.sub).unwrap();
    push.store
        .update_prefs(PrefsUpdate {
            question: Some(false),
            ..Default::default()
        })
        .unwrap();
    let mut j = job();
    push.saw(&j);
    wait_for_decisions(&push, dir.path(), "switch-barrier");
    assert!(marked(dir.path(), "question", "q1"));
    push.store
        .update_prefs(PrefsUpdate {
            question: Some(true),
            ..Default::default()
        })
        .unwrap();
    push.saw(&j);
    j.state = "stopped".into();
    j.ended_at_ms = Some(now_ms());
    push.saw(&j);
    assert!(gone.seen.recv_timeout(Duration::from_millis(250)).is_err());
    j.state = "working".into();
    j.ended_at_ms = None;
    j.left = Some(Left {
        low_ms: 120_000,
        high_ms: 240_000,
        at_ms: now_ms(),
        slipped: true,
    });
    push.saw(&j);
    let payload = gone.recv();
    assert_eq!(payload["kind"], "late");
    assert_eq!(payload["body"], "About 2 to 4 min left");
    wait_until(|| push.store.list().unwrap().is_empty());
}
#[test]
fn ending_payload_is_encrypted_and_honest_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let fake = Fake::new(201, false);
    push.store.add(&fake.sub).unwrap();
    let mut j = job();
    j.state = "failed".into();
    j.ended_at_ms = Some(now_ms());
    push.saw(&j);
    let payload = fake.recv();
    assert_eq!(payload["kind"], "ended");
    assert_eq!(payload["body"], "The job did not work out.");
    assert_eq!(payload["options"], json!([]));
    push.saw(&j);
    assert!(fake.seen.recv_timeout(Duration::from_millis(250)).is_err());
    // The next step of the same job ends too, and that is news of its own.
    j.state = "finished".into();
    j.ended_at_ms = Some(now_ms() + 1);
    push.saw(&j);
    fake.recv();
}
#[test]
fn a_pull_request_is_news_once_for_each_commit_and_state_when_the_session_rests() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let fake = Fake::new(201, false);
    push.store.add(&fake.sub).unwrap();
    let pull = |head: &str, status: &str| {
        Some(json!({"url":"u","number":7,"head":head,"status":status,"failing":["macOS"]}))
    };
    let mut j = job();
    j.question = None;
    let silent = |push: &Push, j: &Job| {
        push.saw(j);
        assert!(fake.seen.recv_timeout(Duration::from_millis(250)).is_err());
    };
    // The session is at work, perhaps on this very failure.
    j.pull = pull("a", "failing");
    silent(&push, &j);
    j.state = "finished".into();
    j.ended_at_ms = Some(now_ms() - 3_600_001);
    push.saw(&j);
    let payload = fake.recv();
    assert_eq!(payload["kind"], "pull");
    assert_eq!(payload["body"], "Pull request 7 failed a check: macOS.");
    silent(&push, &j);
    j.pull = pull("b", "running");
    silent(&push, &j);
    j.pull = pull("b", "ready");
    push.saw(&j);
    fake.recv();
    silent(&push, &j);
    j.closed_at_ms = Some(now_ms());
    j.pull = pull("c", "ready");
    silent(&push, &j);
}
#[test]
fn muted_and_unsubscribed_events_do_not_arrive_later() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let mut j = job();
    push.store.prefs().unwrap(); // Create the database before polling it.
    push.saw(&j);
    wait_for_decisions(&push, dir.path(), "unsubscribed-barrier");
    assert!(marked(dir.path(), "question", "q1"));
    let fake = Fake::new(201, false);
    push.store.add(&fake.sub).unwrap();
    push.store
        .update_prefs(PrefsUpdate {
            ended: Some(false),
            late: Some(false),
            ..Default::default()
        })
        .unwrap();
    j.left = Some(Left {
        low_ms: 120_000,
        high_ms: 240_000,
        at_ms: now_ms(),
        slipped: true,
    });
    push.saw(&j);
    wait_until(|| marked(dir.path(), "late", "job123"));
    j.state = "failed".into();
    j.ended_at_ms = Some(now_ms());
    push.saw(&j);
    wait_for_decisions(&push, dir.path(), "muted-barrier");
    assert!(marked(dir.path(), "ended", "job123"));
    push.store
        .update_prefs(PrefsUpdate {
            ended: Some(true),
            late: Some(true),
            ..Default::default()
        })
        .unwrap();
    push.saw(&j);
    assert!(fake.seen.recv_timeout(Duration::from_millis(300)).is_err());
}
#[test]
fn large_text_stays_within_service_limit() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let fake = Fake::new(201, false);
    push.store.add(&fake.sub).unwrap();
    let mut j = job();
    j.title = "\u{0001}🙂".repeat(2000);
    let q = j.question.as_mut().unwrap();
    q.text = "\u{0002}🙂".repeat(2000);
    q.options = (0..4)
        .map(|_| Choice {
            label: "\u{0003}🙂".repeat(500),
            cost: None,
        })
        .collect();
    push.saw(&j);
    let payload = fake.recv();
    assert!(payload["body"].as_str().unwrap().ends_with('…'));
    assert!(payload["title"].as_str().unwrap().ends_with('…'));
    assert!(payload["options"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v.as_str().unwrap().ends_with('…')));
}
#[test]
fn queued_messages_are_dropped_after_gone() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let fake = Fake::new(410, true);
    push.store.add(&fake.sub).unwrap();
    let mut j = job();
    push.saw(&j);
    assert_eq!(fake.recv()["kind"], "question");
    j.state = "finished".into();
    j.ended_at_ms = Some(now_ms());
    push.saw(&j);
    wait_for_decisions(&push, dir.path(), "queued-barrier");
    assert!(marked(dir.path(), "ended", "job123"));
    fake.release.store(true, Ordering::SeqCst);
    wait_until(|| push.store.list().unwrap().is_empty());
    assert!(fake.seen.recv_timeout(Duration::from_millis(300)).is_err());
}
#[test]
fn slow_service_does_not_block_another() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let slow = Fake::new(201, true);
    let fast = Fake::new(201, false);
    push.store.add(&slow.sub).unwrap();
    push.store.add(&fast.sub).unwrap();
    let j = job();
    push.saw(&j);
    assert_eq!(slow.recv()["kind"], "question");
    // Less than the delivery client's 10-second timeout, so waiting for the
    // slow endpoint to time out cannot make a serial implementation pass.
    assert_eq!(
        fast.seen.recv_timeout(Duration::from_secs(8)).unwrap()["kind"],
        "question"
    );
    slow.release.store(true, Ordering::SeqCst);
}
#[test]
fn truncation_and_countdown() {
    let text = "\u{0001}🙂".repeat(2000);
    let cut = cut(&text, 1500, 2200);
    assert!(cut.ends_with('…'));
    assert!(cut.len() <= 1500);
    assert!(serde_json::to_vec(&cut).unwrap().len() <= 2200);
    assert_eq!(
        time_left(
            &Left {
                low_ms: 0,
                high_ms: 120_000,
                at_ms: 1000,
                slipped: true
            },
            1000
        ),
        "About 2 min left"
    );
    assert_eq!(
        time_left(
            &Left {
                low_ms: 0,
                high_ms: 59_999,
                at_ms: 1000,
                slipped: true
            },
            1000
        ),
        "Under a minute left"
    );
}
async fn request(app: Router, method: &str, path: &str, value: Value) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(value.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 100_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
#[tokio::test]
async fn a_test_reaches_only_the_device_that_asks_and_says_what_went_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let app = routes::<Arc<Push>>().with_state(push.clone());
    let (asking, other) = (Fake::new(201, false), Fake::new(201, false));
    let (gone, broken) = (Fake::new(410, false), Fake::new(500, false));
    for fake in [&asking, &other, &gone, &broken] {
        push.store.add(&fake.sub).unwrap();
    }
    let test = |endpoint: &str| {
        request(
            app.clone(),
            "POST",
            "/api/push/test",
            json!({"endpoint": endpoint}),
        )
    };
    assert_eq!(test(&asking.sub.endpoint).await.0, StatusCode::OK);
    assert_eq!(asking.recv()["kind"], "test");
    assert!(other.seen.try_recv().is_err());
    for (endpoint, says) in [
        (gone.sub.endpoint.as_str(), "expired"),
        (broken.sub.endpoint.as_str(), "did not take it"),
        ("https://example.com/unknown", "not signed up"),
    ] {
        let (status, body) = test(endpoint).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["message"].as_str().unwrap().contains(says), "{body}");
    }
    assert_eq!(push.store.list().unwrap().len(), 3);
}
/// Fake_apple stands in for Apple's service: `known` is the token it takes, and any other it
/// answers with `refusal`. It passes on each request's headers and body.
fn fake_apple(
    known: &str,
    refusal: (u16, &'static str),
) -> (String, mpsc::Receiver<(http::HeaderMap, Value)>) {
    let known = format!("/3/device/{known}");
    let (tx, rx) = mpsc::channel();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            while let Ok((socket, _)) = listener.accept().await {
                let mut connection = h2::server::handshake(socket).await.unwrap();
                while let Some(Ok((request, mut respond))) = connection.accept().await {
                    let (known, tx) = (known.clone(), tx.clone());
                    // The connection has to be polled on for the body to arrive.
                    tokio::spawn(async move {
                        let (parts, mut body) = request.into_parts();
                        let mut bytes = Vec::new();
                        while let Some(chunk) = body.data().await {
                            bytes.extend_from_slice(&chunk.unwrap());
                        }
                        let (status, reason) = if parts.uri.path() == known {
                            (200, "")
                        } else {
                            refusal
                        };
                        let _ = tx.send((parts.headers, serde_json::from_slice(&bytes).unwrap()));
                        let response = http::Response::builder().status(status).body(()).unwrap();
                        let mut stream = respond.send_response(response, false).unwrap();
                        stream
                            .send_data(json!({"reason": reason}).to_string().into(), true)
                            .unwrap();
                    });
                }
            }
        });
    });
    (host, rx)
}
/// Apple_pem is a key in the form Apple gives out, which also names its curve inside.
fn apple_pem() -> String {
    let der = send::generate_key().unwrap();
    // The algorithm, then the EC key inside: a version and the private key, then the public key.
    let (algorithm, private, public) = (&der[3..27], &der[31..68], &der[68..]);
    let curve = [
        0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07,
    ];
    let der = [
        &[0x30, 0x81, 0x93][..],
        algorithm,
        &[0x04, 0x79, 0x30, 0x77],
        private,
        &curve,
        public,
    ]
    .concat();
    assert_eq!(der.len(), 150);
    let text = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<_> = text
        .as_bytes()
        .chunks(64)
        .map(|l| std::str::from_utf8(l).unwrap())
        .collect();
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        lines.join("\n")
    )
}
#[tokio::test]
async fn the_iphone_app_is_reached_through_apple() {
    let (known, lost) = ("a1".repeat(32), "b2".repeat(32));
    // The first host does not know the app's token, as when it came from TestFlight.
    let (sandbox, first) = fake_apple("none", (400, "BadDeviceToken"));
    let (production, second) = fake_apple(&known, (410, "Unregistered"));
    let apple = Apple::new(
        &apple_pem(),
        "KEY1234567",
        "TEAM123456",
        [sandbox, production],
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let push = Push::with_apple(dir.path().into(), Ok(Arc::new(apple)));
    let app = routes::<Arc<Push>>().with_state(push.clone());
    assert_eq!(
        request(app.clone(), "GET", "/api/push", json!({})).await.1["phone"],
        true
    );
    for body in [
        json!({"token":"xyz","app":"a.b"}),
        json!({"token":known}),
        json!({"token":known,"app":"a/b"}),
    ] {
        assert_eq!(
            request(app.clone(), "POST", "/api/push/phones", body)
                .await
                .0,
            400
        );
    }
    for token in [&known.to_uppercase(), &lost] {
        let body = json!({"token":token,"app":"local.covalent.app"});
        assert_eq!(
            request(app.clone(), "POST", "/api/push/phones", body)
                .await
                .0,
            StatusCode::OK
        );
    }
    let (status, _) = request(
        app.clone(),
        "POST",
        "/api/push/test",
        json!({"phone":known}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    let (headers, body) = second.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(headers["apns-topic"], "local.covalent.app");
    assert_eq!(headers["apns-push-type"], "alert");
    let bearer = headers["authorization"]
        .to_str()
        .unwrap()
        .strip_prefix("bearer ")
        .unwrap();
    let part = |n: usize| -> Value {
        let text = bearer.split('.').nth(n).unwrap();
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(text).unwrap()).unwrap()
    };
    assert_eq!(
        (&part(0)["kid"], &part(1)["iss"]),
        (&json!("KEY1234567"), &json!("TEAM123456"))
    );
    assert_eq!(body["aps"]["alert"]["title"], "Covalent can reach you");
    assert_eq!(body["url"], "/work");

    // A job reaches both phones, and the one that has gone is forgotten.
    push.saw(&job());
    let (headers, body) = second.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(headers["apns-collapse-id"], "job123");
    assert_eq!(body["aps"]["alert"]["body"], "Choose?");
    assert_eq!(body["url"], "/j/job123");
    wait_until(|| push.store.phones().unwrap().len() == 1);
    assert_eq!(push.store.phones().unwrap()[0].token, known);
}
#[tokio::test]
async fn the_log_says_what_became_of_each_notification() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    let (taken, gone) = (Fake::new(201, false), Fake::new(410, false));
    // Nothing listens at the third one's address any more.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut unreached = Fake::new(201, false).sub.clone();
    unreached.endpoint = format!("http://{}/private-token", closed.local_addr().unwrap());
    drop(closed);
    for sub in [&taken.sub, &gone.sub, &unreached] {
        push.store.add(sub).unwrap();
    }
    push.saw(&job());
    wait_until(|| push.store.entries().unwrap().len() == 3);
    let mut j = job();
    j.id = "muted".into();
    let off = PrefsUpdate {
        question: Some(false),
        ended: None,
        late: None,
        pull: None,
    };
    push.store.update_prefs(off).unwrap();
    push.saw(&j);
    wait_for_decisions(&push, dir.path(), "log-barrier");

    // Another start still has them.
    drop(push);
    let push = Push::new(dir.path().into());
    let app = routes::<Arc<Push>>().with_state(push.clone());
    let (status, body) = request(app, "GET", "/api/push/log", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    for entry in entries {
        assert_eq!(
            (&entry["kind"], &entry["job"], &entry["body"], &entry["url"]),
            (
                &json!("question"),
                &json!("job123"),
                &json!("Choose?"),
                &json!("/j/job123")
            )
        );
        assert_eq!(
            (&entry["device"], &entry["service"]),
            (&json!("browser"), &json!("127.0.0.1"))
        );
        assert_eq!(entry["accepted"], entry["reason"].is_null());
    }
    let reasons: Vec<_> = entries
        .iter()
        .filter_map(|e| e["reason"].as_str())
        .collect();
    assert_eq!(reasons.len(), 2);
    assert!(reasons.iter().any(|reason| reason.contains("410")));
    assert!(reasons.iter().any(|reason| reason.contains("reach")));
    assert!(!body.to_string().contains("private-token"));
}
#[test]
fn the_log_keeps_the_latest_entries() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let entry = |n: i64| store::Entry {
        at_ms: n,
        said: json!({"kind":"test","title":"t","body":"b","url":"/work"}),
        device: "iphone".into(),
        service: "api.push.apple.com".into(),
        reason: Some("400 BadDeviceToken".into()),
    };
    store.log(&entry(1)).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("push.db")).unwrap();
    db.execute("UPDATE log SET id = -1999", []).unwrap();
    drop(db);
    for n in 2..5 {
        store.log(&entry(n)).unwrap();
    }
    let entries = store.entries().unwrap();
    let at: Vec<_> = entries
        .iter()
        .map(|e| e["at_ms"].as_i64().unwrap())
        .collect();
    assert_eq!(at, [4, 3, 2]);
    assert!(entries[0]["job"].is_null());
    assert_eq!(entries[0]["accepted"], false);
}
#[test]
fn failed_checks_are_named() {
    let news =
        |failing: Value| pull_news(&json!({"number": 7, "status": "failing", "failing": failing}));
    assert!(news(json!(["macOS"])).unwrap().contains("macOS"));
    let several = news(json!(["a", "b", "c", "d", "e", "f"])).unwrap();
    assert!(
        several.contains("6 checks: a, b, c, d, e and 1 more"),
        "{several}"
    );
}
#[tokio::test]
async fn one_address_can_take_the_place_of_both_of_apples() {
    let phone = "b2".repeat(32);
    let (host, seen) = fake_apple("none", (400, "BadDeviceToken"));
    let apple = Apple::new(
        &apple_pem(),
        "KEY1234567",
        "TEAM123456",
        [host.clone(), host.clone()],
    )
    .unwrap();
    assert_eq!(apple.elsewhere(), Some(host.as_str()));
    let dir = tempfile::tempdir().unwrap();
    let push = Push::with_apple(dir.path().into(), Ok(Arc::new(apple)));
    let app = routes::<Arc<Push>>().with_state(push.clone());
    let body = json!({"token":phone,"app":"local.covalent.app"});
    request(app.clone(), "POST", "/api/push/phones", body).await;
    request(app, "POST", "/api/push/test", json!({"phone":phone})).await;
    seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        seen.recv_timeout(Duration::from_millis(200)).is_err(),
        "asked once"
    );
    let entries = push.store.entries().unwrap();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(
        (&entry["kind"], &entry["job"], &entry["device"]),
        (&json!("test"), &Value::Null, &json!("iphone"))
    );
    assert!(entry["reason"].as_str().unwrap().contains("BadDeviceToken"));
    assert!(!entry.to_string().contains(&phone));
}
#[tokio::test]
async fn routes_validate_and_persist() {
    let dir = tempfile::tempdir().unwrap();
    let push = Push::new(dir.path().into());
    assert!(!dir.path().join("push.db").exists());
    let app = routes::<Arc<Push>>().with_state(push.clone());
    let (status, info) = request(app.clone(), "GET", "/api/push", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        info["prefs"],
        json!({"question":true,"ended":true,"late":true,"pull":true})
    );
    assert_eq!(info["phone"], false);
    for value in [
        json!([]),
        json!(null),
        json!({"question":null}),
        json!({"unknown":true}),
        json!({"ended":1}),
    ] {
        let (status, body) = request(app.clone(), "PUT", "/api/push/prefs", value).await;
        assert_eq!(status, 400);
        assert!(body["message"].is_string());
    }
    let (_, value) = request(
        app.clone(),
        "PUT",
        "/api/push/prefs",
        json!({"question":false}),
    )
    .await;
    assert_eq!(value["prefs"]["question"], false);
    assert_eq!(value["key"], info["key"]);
    for value in [
        json!([]),
        json!({}),
        json!({"endpoint":"http://bad/", "keys":{}}),
        json!({"endpoint":"http://bad/", "keys":[]}),
    ] {
        assert_eq!(
            request(app.clone(), "POST", "/api/push/subscriptions", value)
                .await
                .0,
            400
        );
    }
    let fake = Fake::new(201, false);
    let sub = serde_json::to_value(&fake.sub).unwrap();
    assert_eq!(
        request(app.clone(), "POST", "/api/push/subscriptions", sub.clone())
            .await
            .0,
        200
    );
    assert_eq!(
        request(app.clone(), "POST", "/api/push/subscriptions", sub)
            .await
            .0,
        200
    );
    assert_eq!(push.store.list().unwrap().len(), 1);
    assert_eq!(
        request(
            app.clone(),
            "DELETE",
            "/api/push/subscriptions",
            json!({"endpoint":fake.sub.endpoint})
        )
        .await
        .0,
        200
    );
    assert!(push.store.list().unwrap().is_empty());
}
