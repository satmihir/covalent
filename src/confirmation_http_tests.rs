mod confirmations {
    use super::*;

    const PROMPT: &str = "Would you like a shorter version?";

    fn text(words: &str) -> Value {
        json!({"blocks": [{"kind": "text", "text": words}]})
    }

    fn tool(id: &str, arguments: Value) -> Value {
        json!({"blocks": [{"kind": "tool_call", "call": {
            "call_id": id, "name": "show_confirmation", "arguments": arguments.to_string()
        }}]})
    }

    fn script(dir: &std::path::Path, responses: Vec<Value>) -> Launch {
        let path = dir.join("confirmation-script.json");
        std::fs::write(&path, serde_json::to_vec(&responses).unwrap()).unwrap();
        Launch {
            scripted: Some(path),
            ..launch(dir)
        }
    }

    fn scripted_app(dir: &std::path::Path, responses: Vec<Value>) -> (Router, Arc<Chats>) {
        let chats = Chats::new(
            Store::open(&dir.join("covalent.db")).unwrap(),
            script(dir, responses),
        );
        (open(chats.clone(), None, &dir.join("web"), &[]), chats)
    }

    fn question_script(prompt: &str) -> Vec<Value> {
        vec![
            // The independent title Session also starts here, without calling a tool.
            text("Confirmation test"),
            tool("question", json!({"prompt": prompt})),
            text(&format!("{prompt}\n\nReply Yes or No.")),
            text("Answer received."),
            text("Next ordinary reply."),
        ]
    }

    async fn send(app: &Router, chat: &str, body: Value) -> Value {
        let (status, result) =
            call(app, "POST", &format!("/api/chats/{chat}/messages"), body).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        result
    }

    async fn begin(app: &Router) -> (String, Value) {
        let (status, created) = call(app, "POST", "/api/chats", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        send(
            app,
            &id,
            json!({"request_id": reagent::types::new_id(), "text": "Hello"}),
        )
        .await;
        settled(app, &id).await;
        send(
            app,
            &id,
            json!({"request_id": reagent::types::new_id(), "text": "Ask your question"}),
        )
        .await;
        let snapshot = settled(app, &id).await;
        (id, snapshot)
    }

    fn widget(snapshot: &Value) -> &Value {
        &snapshot["messages"][3]["widget"]
    }

    fn response_uri(chat: &str, widget: &Value) -> String {
        format!(
            "/api/chats/{chat}/widgets/{}/responses",
            widget["id"].as_str().unwrap()
        )
    }

    fn assert_error(result: (StatusCode, Value), status: StatusCode, code: &str) {
        assert_eq!(result.0, status, "{}", result.1);
        assert_eq!(result.1["error"], code, "{}", result.1);
    }

    /// Read the actual HTTP SSE encoding rather than only the internal broadcast channel.
    struct Events {
        body: Body,
        buffer: String,
    }

    impl Events {
        async fn open(app: &Router, uri: &str) -> Self {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/event-stream"
            );
            Self {
                body: response.into_body(),
                buffer: String::new(),
            }
        }

        async fn next(&mut self) -> Value {
            loop {
                if let Some(end) = self.buffer.find("\n\n") {
                    let block: String = self.buffer.drain(..end + 2).collect();
                    if let Some(data) = block.lines().find_map(|line| line.strip_prefix("data: ")) {
                        return serde_json::from_str(data).unwrap();
                    }
                    continue;
                }
                let frame = tokio::time::timeout(Duration::from_secs(10), self.body.frame())
                    .await
                    .expect("no SSE frame within 10 seconds")
                    .expect("SSE ended")
                    .unwrap();
                if let Ok(data) = frame.into_data() {
                    self.buffer.push_str(std::str::from_utf8(&data).unwrap());
                }
            }
        }
    }

    #[tokio::test]
    async fn maximum_prompt_survives_entries_and_button_response_events() {
        if !isolated("http::tests::confirmations::maximum_prompt_survives_entries_and_button_response_events", &[]) { return; }
        let dir = tempfile::tempdir().unwrap();
        // Multibyte text at the exact byte limit exercises the dependency's full entry payload.
        let prompt = format!("{}?", "é".repeat(1023) + "a");
        assert_eq!(prompt.len(), 2048);
        let (app, _chats) = scripted_app(dir.path(), question_script(&prompt));
        let mut events = Events::open(&app, "/api/events").await;
        let (id, initial) = begin(&app).await;
        let pending = widget(&initial);
        assert_eq!(
            initial["messages"][3]["text"],
            format!("{prompt}\n\nReply Yes or No.")
        );
        assert_eq!(pending["type"], "confirmation");
        assert_eq!(pending["version"], 1);
        assert_eq!(pending["revision"], 1);
        assert_eq!(pending["state"], "pending");
        assert_eq!(pending["prompt"], prompt);
        assert!(pending["response"].is_null());
        assert!(pending["reason"].is_null());
        for message in &initial["messages"].as_array().unwrap()[..3] {
            assert!(message.get("widget").is_none(), "{message}");
        }
        let uri = response_uri(&id, pending);
        let (status, accepted) = call(
            &app,
            "POST",
            &uri,
            json!({"request_id":"button-yes", "value":"yes"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["response_request_id"], "button-yes");
        let snapshot = settled(&app, &id).await;
        let resolved = widget(&snapshot);
        assert_eq!(resolved["id"], pending["id"]);
        assert_eq!(resolved["state"], "resolved");
        assert_eq!(resolved["revision"], 3);
        assert_eq!(
            resolved["response"],
            json!({
                "request_id":"button-yes", "value":"yes", "source":"button",
                "user_message_id":"button-yes", "reply_message_id":snapshot["messages"][5]["id"]
            })
        );
        assert_eq!(snapshot["messages"].as_array().unwrap().len(), 6);
        assert_eq!(snapshot["messages"][4]["text"], "Yes");
        assert_eq!(
            snapshot["messages"][4]["confirmation_response"],
            json!({
                "widget_id":pending["id"], "value":"yes", "source":"button"
            })
        );
        assert_eq!(snapshot["messages"][5]["text"], "Answer received.");
        let mut transitions = vec![];
        loop {
            let event = events.next().await;
            if event["type"] == "message" && event["message"]["id"] == initial["messages"][3]["id"]
            {
                let w = &event["message"]["widget"];
                transitions.push((w["state"].clone(), w["revision"].clone()));
            }
            if event["type"] == "admitted" && event["messages"][0]["id"] == "button-yes" {
                assert_eq!(
                    transitions,
                    vec![
                        (json!("pending"), json!(1)),
                        (json!("submitting"), json!(2)),
                        (json!("resolved"), json!(3))
                    ]
                );
                assert_eq!(
                    event["messages"][0]["confirmation_response"],
                    snapshot["messages"][4]["confirmation_response"]
                );
                assert_eq!(event["messages"][1]["status"], "pending");
                break;
            }
        }
        send(
            &app,
            &id,
            json!({"request_id":"ordinary-next", "text":"Now explain something else"}),
        )
        .await;
        let next = settled(&app, &id).await;
        assert_eq!(next["messages"][7]["text"], "Next ordinary reply.");
        assert!(next["messages"][6].get("confirmation_response").is_none());
        assert_eq!(widget(&next), resolved);
    }

    #[tokio::test]
    async fn button_replays_and_conflicts_do_not_dispatch_another_turn() {
        if !isolated(
            "http::tests::confirmations::button_replays_and_conflicts_do_not_dispatch_another_turn",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats) = scripted_app(dir.path(), question_script(PROMPT));
        let (id, initial) = begin(&app).await;
        let uri = response_uri(&id, widget(&initial));
        let answer = json!({"request_id":"answer", "value":"no"});
        let (status, _) = call(&app, "POST", &uri, answer.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let canonical = settled(&app, &id).await;
        assert_eq!(canonical["messages"][4]["text"], "No");
        assert_eq!(canonical["messages"][5]["text"], "Answer received.");
        let mut events = chats.subscribe();
        let (status, replay) = call(&app, "POST", &uri, answer).await;
        assert_eq!(status, StatusCode::OK, "{replay}");
        assert_eq!(replay["response_request_id"], "answer");
        assert_eq!(replay["messages"], canonical["messages"]);
        assert_error(
            call(
                &app,
                "POST",
                &uri,
                json!({"request_id":"answer", "value":"yes"}),
            )
            .await,
            StatusCode::CONFLICT,
            "request_conflict",
        );
        assert_error(
            call(
                &app,
                "POST",
                &uri,
                json!({"request_id":"duplicate-no", "value":"no"}),
            )
            .await,
            StatusCode::CONFLICT,
            "widget_already_answered",
        );
        assert_error(
            call(
                &app,
                "POST",
                &uri,
                json!({"request_id":"changed-to-yes", "value":"yes"}),
            )
            .await,
            StatusCode::CONFLICT,
            "widget_answer_conflict",
        );
        assert_eq!(settled(&app, &id).await["messages"], canonical["messages"]);
        assert!(
            events.try_recv().is_err(),
            "replays must not publish another turn"
        );
        send(
            &app,
            &id,
            json!({"request_id":"next", "text":"Continue normally"}),
        )
        .await;
        assert_eq!(
            settled(&app, &id).await["messages"][7]["text"],
            "Next ordinary reply."
        );
    }

    #[tokio::test]
    async fn typed_and_native_voice_answers_preserve_text_and_bind_exactly() {
        if !isolated("http::tests::confirmations::typed_and_native_voice_answers_preserve_text_and_bind_exactly", &[]) { return; }
        for (words, spoken, explicit, value) in [
            ("\u{2003} YES \t", false, false, "yes"),
            ("No.", false, true, "no"),
            ("Yes!", true, false, "yes"),
            (" nO? ", true, true, "no"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (app, _chats) = scripted_app(dir.path(), question_script(PROMPT));
            let (id, initial) = begin(&app).await;
            let mut answer = json!({"request_id":"answer", "text":words, "spoken":spoken});
            if explicit {
                answer["confirmation_id"] = widget(&initial)["id"].clone();
            }
            send(&app, &id, answer.clone()).await;
            let canonical = settled(&app, &id).await;
            let source = if spoken { "voice" } else { "text" };
            assert_eq!(canonical["messages"][4]["text"], words);
            assert_eq!(
                canonical["messages"][4]["confirmation_response"],
                json!({
                    "widget_id":widget(&initial)["id"], "value":value, "source":source
                })
            );
            assert_eq!(widget(&canonical)["state"], "resolved");
            assert_eq!(widget(&canonical)["response"]["source"], source);
            let replay = send(&app, &id, answer.clone()).await;
            assert_eq!(replay["messages"], canonical["messages"]);
            for field in ["text", "spoken", "confirmation_id"] {
                let mut changed = answer.clone();
                changed[field] = match field {
                    "text" => json!(if value == "yes" { "Yes" } else { "No" }),
                    "spoken" => json!(!spoken),
                    _ => {
                        if explicit {
                            Value::Null
                        } else {
                            widget(&initial)["id"].clone()
                        }
                    }
                };
                assert_error(
                    call(&app, "POST", &format!("/api/chats/{id}/messages"), changed).await,
                    StatusCode::CONFLICT,
                    "request_conflict",
                );
            }
        }
    }

    #[tokio::test]
    async fn null_binding_invalid_fields_and_wrong_chat_leave_question_pending() {
        if !isolated("http::tests::confirmations::null_binding_invalid_fields_and_wrong_chat_leave_question_pending", &[]) { return; }
        let dir = tempfile::tempdir().unwrap();
        let (app, _chats) = scripted_app(dir.path(), question_script(PROMPT));
        let (id, initial) = begin(&app).await;
        let uri = response_uri(&id, widget(&initial));
        let messages = format!("/api/chats/{id}/messages");
        assert_error(
            call(
                &app,
                "POST",
                &messages,
                json!({"request_id":"unbound", "text":"Yes!", "confirmation_id":null}),
            )
            .await,
            StatusCode::CONFLICT,
            "confirmation_context_changed",
        );
        for body in [
            json!({"request_id":"bad", "value":"allow"}),
            json!({"request_id":"bad", "value":"yes", "approval":{}}),
            json!({"request_id":"bad", "value":"no", "prompt":"a different question"}),
            json!({"request_id":"", "value":"yes"}),
            json!({"request_id":" ", "value":"yes"}),
            json!({"request_id":"x".repeat(129), "value":"yes"}),
            json!({"request_id":"bad"}),
        ] {
            assert_error(
                call(&app, "POST", &uri, body).await,
                StatusCode::BAD_REQUEST,
                "invalid_argument",
            );
        }
        for body in [
            json!({"request_id":"bad-text", "text":"yes please", "confirmation_id":widget(&initial)["id"]}),
            json!({"request_id":"bad-type", "text":"Yes", "confirmation_id":17}),
            json!({"request_id":"bad-file", "text":"Yes", "confirmation_id":widget(&initial)["id"], "attachments":["missing.txt"]}),
        ] {
            assert_error(
                call(&app, "POST", &messages, body).await,
                StatusCode::BAD_REQUEST,
                "invalid_argument",
            );
        }
        let (_, another) = call(&app, "POST", "/api/chats", Value::Null).await;
        let other = another["chat"]["id"].as_str().unwrap();
        let (status, _) = call(
            &app,
            "POST",
            &response_uri(other, widget(&initial)),
            json!({"request_id":"wrong-chat", "value":"yes"}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/widgets/missing/responses"),
            json!({"request_id":"missing", "value":"yes"}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(settled(&app, &id).await["messages"], initial["messages"]);
        // Invalid attempts must not consume their request IDs or mutate the original question.
        let (status, _) = call(
            &app,
            "POST",
            &uri,
            json!({"request_id":"bad", "value":"yes"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        settled(&app, &id).await;
        send(
            &app,
            &id,
            json!({"request_id":"plain-null", "text":"No", "confirmation_id":null}),
        )
        .await;
        let next = settled(&app, &id).await;
        assert!(next["messages"][6].get("confirmation_response").is_none());
        assert_eq!(next["messages"][7]["text"], "Next ordinary reply.");
    }

    #[tokio::test]
    async fn nonbinary_text_and_attachments_supersede_without_answering() {
        if !isolated("http::tests::confirmations::nonbinary_text_and_attachments_supersede_without_answering", &[]) { return; }
        for (words, attached) in [
            ("yes please", false),
            ("yes!!", false),
            ("`yes`", false),
            ("yes, but not yet", false),
            ("Yes", true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (app, _chats) = scripted_app(dir.path(), question_script(PROMPT));
            let (id, initial) = begin(&app).await;
            let mut body = json!({"request_id":"ordinary", "text":words});
            if attached {
                let (status, _) = put(
                    &app,
                    &format!("/api/chats/{id}/files/notes.txt"),
                    b"not an answer".to_vec(),
                )
                .await;
                assert_eq!(status, StatusCode::OK);
                body["attachments"] = json!(["notes.txt"]);
            }
            send(&app, &id, body).await;
            let snapshot = settled(&app, &id).await;
            assert_eq!(widget(&snapshot)["state"], "stale");
            assert_eq!(widget(&snapshot)["reason"], "superseded");
            assert_eq!(widget(&snapshot)["revision"], 2);
            assert!(widget(&snapshot)["response"].is_null());
            assert!(snapshot["messages"][4]
                .get("confirmation_response")
                .is_none());
            assert_error(
                call(
                    &app,
                    "POST",
                    &response_uri(&id, widget(&initial)),
                    json!({"request_id":"late", "value":"yes"}),
                )
                .await,
                StatusCode::CONFLICT,
                "widget_stale",
            );
            assert_error(call(&app, "POST", &format!("/api/chats/{id}/messages"), json!({"request_id":"late-text", "text":"Yes", "confirmation_id":widget(&initial)["id"]})).await, StatusCode::CONFLICT, "widget_stale");
            assert_eq!(settled(&app, &id).await["messages"], snapshot["messages"]);
        }
    }

    #[tokio::test]
    async fn concurrent_button_and_voice_claim_only_one_answer() {
        if !isolated(
            "http::tests::confirmations::concurrent_button_and_voice_claim_only_one_answer",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, _chats) = scripted_app(dir.path(), question_script(PROMPT));
        let (id, initial) = begin(&app).await;
        let uri = response_uri(&id, widget(&initial));
        let messages = format!("/api/chats/{id}/messages");
        let (button, voice) = tokio::join!(
            call(
                &app,
                "POST",
                &uri,
                json!({"request_id":"button", "value":"no"})
            ),
            call(
                &app,
                "POST",
                &messages,
                json!({"request_id":"voice", "text":"Yes!", "spoken":true, "confirmation_id":widget(&initial)["id"]})
            )
        );
        assert_eq!(
            [button.0, voice.0]
                .iter()
                .filter(|s| **s == StatusCode::OK)
                .count(),
            1,
            "{button:?} {voice:?}"
        );
        let loser = if button.0 == StatusCode::OK {
            voice
        } else {
            button
        };
        assert_eq!(loser.0, StatusCode::CONFLICT, "{loser:?}");
        let snapshot = settled(&app, &id).await;
        assert_eq!(snapshot["messages"].as_array().unwrap().len(), 6);
        assert_eq!(widget(&snapshot)["state"], "resolved");
        assert_eq!(
            widget(&snapshot)["response"]["user_message_id"],
            snapshot["messages"][4]["id"]
        );
        assert_eq!(snapshot["messages"][5]["text"], "Answer received.");
    }

    #[tokio::test]
    async fn malformed_tools_stay_plain_and_last_complete_question_is_published() {
        if !isolated("http::tests::confirmations::malformed_tools_stay_plain_and_last_complete_question_is_published", &[]) { return; }
        let fallback = format!("{PROMPT}\n\nReply Yes or No.");
        for (index, calls) in [
            vec![
                tool(
                    "invalid",
                    json!({"prompt":PROMPT, "approval_ref":"not-authority"}),
                ),
                text(&fallback),
            ],
            vec![
                tool("oversized", json!({"prompt":"x".repeat(2049)})),
                text(&fallback),
            ],
            vec![
                tool("valid", json!({"prompt":PROMPT})),
                text("Actually, do something different."),
            ],
            vec![
                tool("one", json!({"prompt":PROMPT})),
                tool("two", json!({"prompt":PROMPT})),
                text(&fallback),
            ],
            // Prose alone is never parsed as an interactive question.
            vec![text(&fallback)],
        ].into_iter().enumerate() {
            let dir = tempfile::tempdir().unwrap();
            let mut responses = vec![text("Confirmation test")];
            responses.extend(calls);
            let (app, _chats) = scripted_app(dir.path(), responses);
            let (_id, snapshot) = begin(&app).await;
            assert_eq!(snapshot["messages"][3]["status"], "complete", "{snapshot}");
            if index == 2 || index == 3 {
                assert_eq!(snapshot["messages"][3]["widget"]["prompt"], PROMPT, "{snapshot}");
                if index == 2 {
                    assert!(snapshot["messages"][3]["text"].as_str().unwrap().contains("Actually, do something different."));
                }
            } else {
                assert!(snapshot["messages"][3].get("widget").is_none(), "{snapshot}");
            }
        }
    }

    #[tokio::test]
    async fn old_answer_replay_never_binds_to_a_new_question() {
        if !isolated(
            "http::tests::confirmations::old_answer_replay_never_binds_to_a_new_question",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let second = "Would you also like an example?";
        let mut responses = question_script(PROMPT);
        responses.truncate(3);
        responses.extend([
            tool("second", json!({"prompt":second})),
            text(&format!("{second}\n\nReply Yes or No.")),
            text("Second answer received."),
        ]);
        let (app, _chats) = scripted_app(dir.path(), responses);
        let (id, initial) = begin(&app).await;
        let answer = json!({"request_id":"old-legacy-answer", "text":"Yes!", "spoken":true});
        send(&app, &id, answer.clone()).await;
        let canonical = settled(&app, &id).await;
        assert_eq!(canonical["messages"][5]["widget"]["state"], "pending");
        assert_ne!(
            canonical["messages"][5]["widget"]["id"],
            widget(&initial)["id"]
        );
        let replay = send(&app, &id, answer).await;
        assert_eq!(replay["messages"], canonical["messages"]);
        assert_eq!(replay["messages"][5]["widget"]["state"], "pending");
        let uri = response_uri(&id, &canonical["messages"][5]["widget"]);
        assert_error(
            call(
                &app,
                "POST",
                &uri,
                json!({"request_id":"old-legacy-answer", "value":"yes"}),
            )
            .await,
            StatusCode::CONFLICT,
            "request_conflict",
        );
        let (status, _) = call(
            &app,
            "POST",
            &uri,
            json!({"request_id":"new-answer", "value":"no"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            settled(&app, &id).await["messages"][7]["text"],
            "Second answer received."
        );
    }

    #[tokio::test]
    async fn conversation_yes_cannot_resolve_a_live_workspace_approval() {
        use crate::coding::tests::{coding, eventually};
        use reagent::session_api::{read_saved_entries, saved_sessions, EntryContent};
        let Some(root) = crate::coding::tests::isolated(
            "http::tests::confirmations::conversation_yes_cannot_resolve_a_live_workspace_approval",
        ) else {
            return;
        };
        let coding = coding(&root);
        std::fs::create_dir(root.join("protected")).unwrap();
        let (started, begun) = coding
            .start(
                "me/proj",
                "approval-isolation",
                "FOLLOW_UP: hello",
                "gpt-6.1-sol",
                "high",
            )
            .unwrap();
        let session = started["session_id"].as_str().unwrap().to_owned();
        assert!(coding.ended(&begun).is_some());
        let mut options = script(&root, question_script(PROMPT));
        options.data = coding.data.clone();
        let chats = Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            options,
            coding,
        );
        let app = open(chats, None, &root.join("web"), &[]);
        let (id, initial) = begin(&app).await;
        let events_uri = format!("/api/coding-sessions/{session}/events");
        let mut events = Events::open(&app, &events_uri).await;
        let first = events.next().await;
        assert_eq!(first["view"]["approvals"]["available"], true, "{first}");
        let (status, sent) = call(
            &app,
            "POST",
            &format!("/api/coding-sessions/{session}/messages"),
            json!({
                "request_id":"request-real-permission", "text":"CONSENT_FIXTURE protected"
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let consent = loop {
            let event = events.next().await;
            let view = event.get("view").unwrap_or(&event);
            if view.get("consent").is_some_and(|v| !v.is_null()) {
                break view["consent"].clone();
            }
        };
        let (status, answer) = call(
            &app,
            "POST",
            &response_uri(&id, widget(&initial)),
            json!({
                "request_id":"conversation-yes", "value":"yes"
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(widget(&settled(&app, &id).await)["state"], "resolved");
        // A legacy spoken Yes is also just a conversation turn, never permission dispatch.
        send(
            &app,
            &id,
            json!({"request_id":"spoken-yes", "text":"Yes!", "spoken":true}),
        )
        .await;
        settled(&app, &id).await;
        let mut other = Events::open(&app, &events_uri).await;
        let still_waiting = other.next().await;
        assert_eq!(still_waiting["view"]["consent"], consent, "{still_waiting}");
        assert_eq!(
            still_waiting["view"]["run"]["activity"],
            "workspace_consent"
        );
        // Only the existing privileged endpoint, with its exact reference, resolves it.
        let (status, approved) = call(
            &app,
            "POST",
            &format!(
                "/api/coding-sessions/{session}/approvals/{}",
                consent["approval_id"].as_str().unwrap()
            ),
            json!({
                "request_id":"actual-approval", "decision":"allow", "approval":consent["approval"]
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{approved}");
        loop {
            let event = events.next().await;
            let view = event.get("view").unwrap_or(&event);
            if view["resolved"]["approval_id"] == consent["approval_id"] {
                assert_eq!(view["resolved"]["state"], "allowed");
                break;
            }
        }
        eventually(
            "the workspace tool to receive the privileged approval",
            || {
                read_saved_entries(&session, None, 100).is_ok_and(|page| {
                    page.entries.iter().any(|entry| {
                        matches!(&entry.content, EntryContent::Tool { name, outcome, .. }
                    if name.bytes == b"request_workspace_access" && outcome.ok)
                    })
                })
            },
        );
        drop(other);
        drop(events);
        eventually("the fixture coding process to exit", || {
            saved_sessions()
                .unwrap()
                .iter()
                .all(|s| s.session_id != session || !s.open)
        });
    }
}
