use super::{blocking, App};
use crate::chats::{Chats, Failure};
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/chats/{id}/jobs/{job}/stop", post(stop_job))
        .route("/api/chats/{id}/jobs/{job}/dismiss", post(dismiss_job))
        .route("/api/chats/{id}/jobs/{job}/merge", post(merge_job))
        .route("/api/jobs", get(all_jobs))
        .route("/api/jobs/{id}", get(job_detail))
        .route("/api/jobs/{id}/changes", get(changes))
        .route("/api/chats/{id}/jobs/{job}/answer", post(answer_job))
        .route("/api/chats/{id}/jobs/{job}/messages", post(message_job))
}

async fn all_jobs(State(chats): State<Arc<Chats>>) -> impl IntoResponse {
    blocking(move || Ok(json!({"jobs": chats.all_jobs()?}))).await
}

async fn job_detail(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || {
        let (job, chat_title, history) = chats.job_detail(&id)?;
        Ok(json!({"job": job, "chat_title": chat_title, "history": history}))
    })
    .await
}

async fn changes(State(chats): State<Arc<Chats>>, Path(id): Path<String>) -> impl IntoResponse {
    blocking(move || {
        let (files, more) = chats.job_changes(&id)?;
        Ok(json!({"files": files, "more": more}))
    })
    .await
}

fn job_json_error(error: JsonRejection, invalid: &str) -> Failure {
    if error.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
        Failure::new(
            413,
            "payload_too_large",
            "That text is too long. Covalent takes up to 2 MB at a time.",
        )
    } else {
        Failure::new(400, "invalid_argument", invalid)
    }
}

async fn answer_job(
    State(chats): State<Arc<Chats>>,
    Path((chat_id, job)): Path<(String, String)>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let Json(body) =
        body.map_err(|error| job_json_error(error, "Please provide a valid answer."))?;
    blocking(move || {
        chats
            .answer_job(&chat_id, &job, body)
            .map(|job| json!({"job": job}))
    })
    .await
}

async fn message_job(
    State(chats): State<Arc<Chats>>,
    Path((chat_id, job)): Path<(String, String)>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let Json(body) =
        body.map_err(|error| job_json_error(error, "Please provide a valid message."))?;
    blocking(move || {
        chats
            .message_job(&chat_id, &job, body)
            .map(|job| json!({"job": job}))
    })
    .await
}

async fn stop_job(
    State(chats): State<Arc<Chats>>,
    Path((chat_id, job)): Path<(String, String)>,
) -> impl IntoResponse {
    blocking(move || chats.stop_job(&chat_id, &job).map(|()| json!({}))).await
}

async fn merge_job(
    State(chats): State<Arc<Chats>>,
    Path((chat_id, job)): Path<(String, String)>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let invalid = "Say which commit to merge.";
    let Json(body) = body.map_err(|error| job_json_error(error, invalid))?;
    let head = body["head"].as_str().filter(|head| !head.is_empty());
    let head = head
        .ok_or_else(|| Failure::new(400, "invalid_argument", invalid))?
        .to_owned();
    blocking(move || {
        chats
            .merge_job(&chat_id, &job, &head)
            .map(|job| json!({"job": job}))
    })
    .await
}

async fn dismiss_job(
    State(chats): State<Arc<Chats>>,
    Path((chat_id, job)): Path<(String, String)>,
) -> impl IntoResponse {
    blocking(move || {
        chats
            .dismiss_job(&chat_id, &job)
            .map(|job| json!({"job": job}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{chats::Launch, store::Store};
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    fn setup(dir: &std::path::Path) -> Router {
        let store = Store::open(&dir.join("covalent.db")).unwrap();
        for id in ["visible", "archived"] {
            store.create_chat(id, "model", "low", None, 1).unwrap();
        }
        store.archive("archived", 2).unwrap();
        let db = rusqlite::Connection::open(dir.join("covalent.db")).unwrap();
        for n in 0..55 {
            db.execute("INSERT INTO jobs (id, chat_id, seat, session_id, backend, name, repo, title, state, started_at_ms, ended_at_ms) VALUES (?1, 'visible', ?1, ?1, 'reagent', 'task', 'me/project', 'Work', 'finished', 1, ?2)", rusqlite::params![format!("done{n}"), n]).unwrap();
        }
        for (id, chat) in [("active", "visible"), ("hidden", "archived")] {
            db.execute("INSERT INTO jobs (id, chat_id, seat, session_id, backend, name, repo, title, state, started_at_ms) VALUES (?1, ?2, ?1, ?1, 'reagent', 'task', 'me/project', 'Work', 'working', 1)", rusqlite::params![id, chat]).unwrap();
        }
        let launch = Launch {
            model: None,
            effort: None,
            title_model: None,
            title_effort: None,
            scripted: None,
            data: dir.into(),
            mcp_servers: vec![],
            google: None,
            images: false,
        };
        let chats = Chats::new(store, launch);
        Router::new()
            .route("/api/jobs", get(all_jobs))
            .route("/api/jobs/{id}", get(job_detail))
            .route("/api/jobs/{id}/changes", get(changes))
            .with_state(chats)
    }

    async fn get_json(app: &Router, path: &str) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn long_job_requests_reach_the_session_and_oversized_requests_leave_no_claim() {
        use crate::coding::tests::{coding_idle, eventually, isolated};
        let Some(root) = isolated("http::jobs::tests::long_job_requests_reach_the_session_and_oversized_requests_leave_no_claim") else { return };
        let coding = coding_idle(&root, std::time::Duration::from_secs(60));
        let (_, begun) = coding
            .start("me/proj", "long-job", "HOLD_ME", "gpt-6.1-sol", "high")
            .unwrap();
        let seat = begun.run.session.instance_id.clone();
        let session_id = begun.run.session.session_id.clone();
        let mut store = Store::open(&root.join("covalent.db")).unwrap();
        store.create_chat("chat", "model", "low", None, 1).unwrap();
        let job = store.begin_job("chat", &begun, 1).unwrap();
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        let question = store.job_report(&seat, &ask).unwrap()[0]
            .question
            .clone()
            .unwrap()
            .id;
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            mcp_servers: vec![],
            google: None,
            images: false,
        };
        let chats = Chats::with_coding(store, launch, coding.clone());
        chats.follow_jobs().unwrap();
        let app = Router::new()
            .route("/api/chats/{id}/jobs/{job}/messages", post(message_job))
            .route("/api/chats/{id}/jobs/{job}/answer", post(answer_job))
            .with_state(chats.clone());
        async fn post_json(
            app: &Router,
            path: &str,
            body: &serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let response = app
                .clone()
                .oneshot(
                    Request::post(path)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let data = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice(&data).unwrap())
        }
        let messages = format!("/api/chats/chat/jobs/{}/messages", job.id);
        let answer = format!("/api/chats/chat/jobs/{}/answer", job.id);
        let too_long = "x".repeat(2 << 20);
        for (path, body) in [
            (&messages, json!({"request_id":"same", "text":too_long})),
            (&answer, json!({"question_id":question, "text":too_long})),
        ] {
            let (status, data) = post_json(&app, path, &body).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            assert_eq!(
                data,
                json!({"error":"payload_too_large", "message":"That text is too long. Covalent takes up to 2 MB at a time."})
            );
        }
        let db = rusqlite::Connection::open(root.join("covalent.db")).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM job_messages WHERE request_id='message-same'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            chats.jobs("chat").unwrap()[0]
                .question
                .as_ref()
                .unwrap()
                .state,
            "open"
        );
        let message_base = json!({"request_id":"same", "text":""}).to_string().len();
        let message_len = (2 << 20) - message_base;
        let message = format!(
            "FOLLOW_UP {} end-message",
            "m".repeat(message_len - "FOLLOW_UP  end-message".len())
        );
        assert_eq!(
            json!({"request_id":"same", "text":message})
                .to_string()
                .len(),
            2 << 20
        );
        let (status, data) = post_json(
            &app,
            &messages,
            &json!({"request_id":"same", "text":message}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{data}");
        let (status, _) = post_json(
            &app,
            &messages,
            &json!({"request_id":"same", "text":message}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the long steer to reach the waiting boundary", || {
            chats.jobs("chat").unwrap()[0].state == "waiting"
        });
        let path = reagent::checkpoint::directory(&session_id)
            .unwrap()
            .join("checkpoint.json");
        eventually("the whole steer in the checkpoint", || {
            std::fs::read_to_string(&path).is_ok_and(|s| s.contains(&message))
        });
        let answer_base = json!({"question_id":question, "text":""}).to_string().len();
        let written = format!(" {} ", "a".repeat((2 << 20) - answer_base - 2));
        assert_eq!(
            json!({"question_id":question, "text":written})
                .to_string()
                .len(),
            2 << 20
        );
        let (status, data) = post_json(
            &app,
            &answer,
            &json!({"question_id":question, "text":written}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{data}");
        assert_eq!(data["job"]["question"]["answer"], written);
        eventually("the whole answer in the checkpoint", || {
            std::fs::read_to_string(&path).is_ok_and(|s| s.contains(&written))
        });
        let (_, _, history) = chats.job_detail(&job.id).unwrap();
        assert!(history
            .iter()
            .filter(|h| h.kind == "message" || h.kind == "answered")
            .all(|h| h.text.len() < 2000));
        eventually("the answer turn to finish", || {
            chats.jobs("chat").unwrap()[0].state == "finished"
        });
        drop(app);
        drop(chats);
        let answer_id = format!("answer-{question}");
        db.execute(
            "UPDATE job_outbox SET state='pending', steer_run=NULL WHERE request_id IN (?1, ?2)",
            rusqlite::params!["message-same", answer_id],
        )
        .unwrap();
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            mcp_servers: vec![],
            google: None,
            images: false,
        };
        let recovered = Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch,
            coding,
        );
        recovered.follow_jobs().unwrap();
        eventually("long pending messages to recover", || {
            db.query_row(
                "SELECT count(*) FROM job_outbox WHERE request_id IN (?1, ?2) AND state='sent'",
                rusqlite::params!["message-same", answer_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
                == 2
        });
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved.matches(&message).count(), 1);
        assert_eq!(saved.matches(&written).count(), 1);
    }

    #[tokio::test]
    async fn job_detail_reads_durable_history_and_archived_or_old_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let app = setup(dir.path());
        drop(app);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        store.set_title("visible", "Project chat").unwrap();
        for (at, kind, text) in [
            (1, "started", "Build it"),
            (2, "update", "Reading"),
            (3, "update", "Reading"),
            (4, "asked", "Which?"),
            (5, "answered", "A"),
            (6, "message", "Keep going"),
            (7, "ended", "Done"),
        ] {
            store.add_history("done0", kind, text, at).unwrap();
        }
        drop(store);
        // Reopen the store as the server does after a restart, without opening a session.
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        let launch = Launch {
            model: None,
            effort: None,
            title_model: None,
            title_effort: None,
            scripted: None,
            data: dir.path().into(),
            mcp_servers: vec![],
            google: None,
            images: false,
        };
        let chats = Chats::new(store, launch);
        let app = Router::new()
            .route("/api/jobs/{id}", get(job_detail))
            .with_state(chats);
        let (status, body) = get_json(&app, "/api/jobs/done0").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["job"]["id"], "done0");
        assert_eq!(body["chat_title"], "Project chat");
        assert_eq!(
            body["history"],
            json!([
                {"at_ms":1,"kind":"started","text":"Build it"},
                {"at_ms":2,"kind":"update","text":"Reading"},
                {"at_ms":4,"kind":"asked","text":"Which?"},
                {"at_ms":5,"kind":"answered","text":"A"},
                {"at_ms":6,"kind":"message","text":"Keep going"},
                {"at_ms":7,"kind":"ended","text":"Done"}
            ])
        );
        let (status, hidden) = get_json(&app, "/api/jobs/hidden").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(hidden["chat_title"], "New chat");
        assert_eq!(hidden["history"], json!([]));
        let (status, missing) = get_json(&app, "/api/jobs/missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(missing["error"], "not_found");
        assert!(missing["message"].is_string());
    }

    #[tokio::test]
    async fn lists_visible_jobs_and_reads_changes_without_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let app = setup(dir.path());
        let (status, body) = get_json(&app, "/api/jobs").await;
        assert_eq!(status, StatusCode::OK);
        let jobs = body["jobs"].as_array().unwrap();
        assert_eq!(jobs.len(), 51);
        assert_eq!(jobs[0]["id"], "active");
        assert_eq!(jobs[0]["chat_title"], "New chat");
        assert_eq!(jobs[1]["id"], "done54");
        assert_eq!(jobs[50]["id"], "done5");
        let (status, body) = get_json(&app, "/api/jobs/missing/changes").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "not_found");
        assert!(body["message"].is_string());
        let (_, body) = get_json(&app, "/api/jobs/active/changes").await;
        assert_eq!(body, json!({"files": [], "more": false}));

        let path = dir.path().join("worktrees/me/project/task");
        std::fs::create_dir_all(&path).unwrap();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(&path)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.test"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(path.join("tracked"), "before\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        std::fs::write(path.join("tracked"), "after\n").unwrap();
        std::fs::write(path.join("new"), "new\n").unwrap();
        let (status, body) = get_json(&app, "/api/jobs/active/changes").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let files = body["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert!(files
            .iter()
            .any(|f| f["path"] == "tracked" && f["patch"].as_str().unwrap().contains("+after")));
        assert!(files.iter().any(|f| f["path"] == "new"));
        assert_eq!(body["more"], false);
    }
}
