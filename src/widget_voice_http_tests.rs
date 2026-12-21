mod widget_voice {
    use super::*;
    use reagent::session_api::EntryContent;

    fn text(words: &str) -> Value {
        json!({"blocks":[{"kind":"text", "text":words}]})
    }

    fn tool(id: &str, spec: &Value) -> Value {
        json!({"blocks":[{"kind":"tool_call", "call":{
            "call_id":id, "name":"show_widget", "arguments":spec.to_string()
        }}]})
    }

    fn choice() -> Value {
        json!({"spoken":"Where should the explanation run?", "components":[{
            "type":"single_choice", "id":"environment", "label":"Environment", "options":[
                {"value":"local", "label":"Local machine"},
                {"value":"staging", "label":"Staging server"},
                {"value":"production", "label":"Production server"}
            ]
        }]})
    }

    fn form() -> Value {
        let mut spec = choice();
        spec["spoken"] = json!("Choose your explanation preferences.");
        spec["components"].as_array_mut().unwrap().extend([
            json!({"type":"group", "label":"Preferences", "components":[
                {"type":"buttons", "id":"tone", "label":"Tone", "options":[
                    {"value":"friendly", "label":"Friendly"},
                    {"value":"formal", "label":"Formal"}
                ]},
                {"type":"multi_choice", "id":"extras", "label":"Extras", "options":[
                    {"value":"examples", "label":"Examples"},
                    {"value":"sources", "label":"Sources"}
                ]},
                {"type":"text_input", "id":"topic", "label":"Topic"}
            ]}),
        ]);
        spec
    }

    fn values() -> Value {
        json!({"environment":"staging", "tone":"friendly", "extras":["examples", "sources"], "topic":"Rust & café"})
    }

    fn fallback(spec: &Value) -> String {
        crate::widget::fallback(&crate::widget::validate(spec).unwrap())
    }

    fn script(spec: &Value) -> Vec<Value> {
        vec![
            text("Voice widget test"),
            tool("widget", spec),
            text(&fallback(spec)),
            text("Answer received."),
            text("Next ordinary reply."),
        ]
    }

    fn scripted_app(dir: &std::path::Path, responses: Vec<Value>) -> (Router, Arc<Chats>) {
        let path = dir.join("main-script.json");
        std::fs::write(&path, serde_json::to_vec(&responses).unwrap()).unwrap();
        let chats = Chats::new(
            Store::open(&dir.join("covalent.db")).unwrap(),
            Launch {
                scripted: Some(path),
                ..launch(dir)
            },
        );
        (open(chats.clone(), None, &dir.join("web"), &[]), chats)
    }

    /// Each interpretation opens a separate Session, so it consumes just this first item.
    fn interpret(dir: &std::path::Path, chats: &Chats, output: &str) {
        let path = dir.join("interpreter-script.json");
        std::fs::write(&path, serde_json::to_vec(&vec![text(output)]).unwrap()).unwrap();
        chats.test_widget_voice_script(path);
    }

    fn decide(dir: &std::path::Path, chats: &Chats, output: Value) {
        interpret(dir, chats, &output.to_string());
    }

    async fn send(app: &Router, id: &str, body: Value) -> Value {
        let (status, result) = call(app, "POST", &format!("/api/chats/{id}/messages"), body).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        result
    }

    async fn begin(app: &Router) -> (String, Value) {
        let (status, created) = call(app, "POST", "/api/chats", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let id = created["chat"]["id"].as_str().unwrap().to_owned();
        send(app, &id, json!({"request_id":"hello", "text":"Hello"})).await;
        settled(app, &id).await;
        send(
            app,
            &id,
            json!({"request_id":"ask", "text":"Ask for my preferences"}),
        )
        .await;
        let initial = settled(app, &id).await;
        assert_eq!(widget(&initial, 3)["state"], "pending", "{initial}");
        (id, initial)
    }

    fn widget(snapshot: &Value, message: usize) -> &Value {
        &snapshot["messages"][message]["widget"]
    }

    fn voice(request: &str, raw: &str, pending: &Value) -> Value {
        json!({"request_id":request, "text":raw, "spoken":true, "confirmation_id":pending["id"]})
    }

    fn entry_count(chats: &Chats, id: &str) -> usize {
        chats
            .test_session(id)
            .read_entries(None, 100)
            .unwrap()
            .entries
            .len()
    }

    fn assert_model_answer(chats: &Chats, id: &str, pending: &Value, expected: &Value, raw: &str) {
        let page = chats.test_session(id).read_entries(None, 100).unwrap();
        let (words, answer) = page
            .entries
            .iter()
            .find_map(|entry| match &entry.content {
                EntryContent::User { text, .. } => {
                    let words = String::from_utf8_lossy(&text.bytes).into_owned();
                    let answer = words
                        .lines()
                        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                        .find(|data| data["widget_id"] == pending["id"])?;
                    Some((words, answer))
                }
                _ => None,
            })
            .expect("the main Session must receive structured widget response context");
        assert_eq!(answer["answer"], *expected);
        assert_eq!(answer["question"], pending["prompt"]);
        assert!(
            words.ends_with(raw),
            "the main Session must retain the verbatim transcript: {words}"
        );
    }

    /// Read exact model-facing user bytes, including the existing structured binding envelope.
    fn model_user_texts(chats: &Chats, id: &str) -> Vec<String> {
        chats
            .test_session(id)
            .read_entries(None, 100)
            .unwrap()
            .entries
            .into_iter()
            .filter_map(|entry| match entry.content {
                EntryContent::User { text, .. } => Some(String::from_utf8(text.bytes).unwrap()),
                _ => None,
            })
            .collect()
    }

    fn assert_answer(
        snapshot: &Value,
        original: &Value,
        message: usize,
        expected: &Value,
        raw: &str,
    ) {
        let resolved = widget(snapshot, message);
        assert_eq!(resolved["id"], original["id"]);
        assert_eq!(resolved["state"], "resolved", "{snapshot}");
        assert_eq!(resolved["response"]["value"], *expected);
        assert_eq!(resolved["response"]["source"], "voice");
        assert_eq!(snapshot["messages"][message + 1]["text"], raw);
        assert_eq!(
            snapshot["messages"][message + 1]["confirmation_response"],
            json!({
                "widget_id":original["id"], "value":expected, "source":"voice"
            })
        );
        assert_eq!(
            snapshot["messages"][message + 2]["text"],
            "Answer received."
        );
    }

    fn assert_clarification(snapshot: &Value, original: &Value, spec: &Value, raw: &str) {
        let messages = snapshot["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 6, "{snapshot}");
        assert_eq!(widget(snapshot, 3)["state"], "stale");
        assert_eq!(widget(snapshot, 3)["id"], original["id"]);
        assert!(widget(snapshot, 3)["response"].is_null());
        assert_eq!(messages[4]["text"], raw);
        assert_eq!(messages[4]["role"], "user");
        assert_eq!(messages[4]["status"], "complete");
        assert!(messages[4].get("confirmation_response").is_none());
        assert_eq!(messages[5]["role"], "assistant");
        assert_eq!(messages[5]["status"], "complete");
        let fresh = widget(snapshot, 5);
        assert_ne!(fresh["id"], original["id"]);
        assert_eq!(fresh["type"], "widget");
        assert_eq!(fresh["version"], 1);
        assert_eq!(fresh["state"], "pending");
        assert!(fresh["response"].is_null());
        assert_eq!(fresh["spec"]["components"], spec["components"]);
        assert_eq!(fresh["prompt"], fallback(&fresh["spec"]));
        assert_eq!(messages[5]["text"], fresh["prompt"]);
        assert!(messages
            .iter()
            .all(|m| m.get("confirmation_response").is_none()));
    }

    fn assert_error(result: (StatusCode, Value), status: StatusCode, code: &str) {
        assert_eq!(result.0, status, "{}", result.1);
        assert_eq!(result.1["error"], code, "{}", result.1);
    }

    #[tokio::test]
    async fn answer_marker_links_live_and_reloaded_widgets_without_rewriting_history() {
        if !isolated(
            "http::tests::widget_voice::answer_marker_links_live_and_reloaded_widgets_without_rewriting_history",
            &[],
        ) {
            return;
        }
        for source in ["button", "text", "voice"] {
            let dir = tempfile::tempdir().unwrap();
            let spec = form();
            let (app, chats) = scripted_app(dir.path(), script(&spec));
            let (id, initial) = begin(&app).await;
            let pending = widget(&initial, 3);
            let expected = values();
            let mut input = expected.clone();
            input["extras"] = json!(["sources", "examples"]);
            input["topic"] = json!("  Rust & café  ");
            let raw = match source {
                "button" => input.to_string(),
                "text" => "Environment: Staging server; Tone: Friendly; Extras: Sources, Examples; Topic:   Rust & café  ".to_owned(),
                _ => "Let's use staging, keep it friendly, add sources and examples, and explain Rust & café.".to_owned(),
            };
            let (uri, body) = if source == "button" {
                (
                    format!(
                        "/api/chats/{id}/widgets/{}/responses",
                        pending["id"].as_str().unwrap()
                    ),
                    json!({"request_id":"durable-answer", "value":input}),
                )
            } else {
                if source == "voice" {
                    decide(
                        dir.path(),
                        &chats,
                        json!({"type":"answer", "values":expected}),
                    );
                }
                (
                    format!("/api/chats/{id}/messages"),
                    json!({"request_id":"durable-answer", "text":raw, "spoken":source == "voice", "confirmation_id":pending["id"]}),
                )
            };
            let marker = json!({"widget_id":pending["id"], "value":expected, "source":source});
            let mut events = chats.subscribe();
            let (status, admitted) = call(&app, "POST", &uri, body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{admitted}");
            for snapshot in [&admitted, &settled(&app, &id).await] {
                let resolved = widget(snapshot, 3);
                let response = &resolved["response"];
                let user = &snapshot["messages"][4];
                assert_eq!(resolved["state"], "resolved", "{snapshot}");
                assert_eq!(resolved["spec"], spec);
                assert_eq!(response["value"], expected);
                assert_eq!(response["source"], source);
                assert_eq!(response["user_message_id"], user["id"]);
                assert_eq!(response["reply_message_id"], snapshot["messages"][5]["id"]);
                assert_eq!(user["confirmation_response"], marker);
                assert_eq!(
                    user["text"], raw,
                    "raw history must not become a UI summary"
                );
            }
            // SSE uses separate ordered events: the resolved owner must already be known
            // when another tab/voice client receives the explicitly marked answer row.
            let mut resolved_seen = false;
            let mut answers_seen = 0;
            while let Ok(event) = events.try_recv() {
                let event = serde_json::to_value(event).unwrap();
                if event["type"] == "message"
                    && event["message"]["widget"]["id"] == pending["id"]
                    && event["message"]["widget"]["state"] == "resolved"
                {
                    assert_eq!(event["message"]["widget"]["response"]["value"], expected);
                    resolved_seen = true;
                }
                if event["type"] == "admitted" && event["messages"][0]["id"] == "durable-answer" {
                    assert!(
                        resolved_seen,
                        "a marked answer must follow its resolved widget"
                    );
                    assert_eq!(event["messages"][0]["confirmation_response"], marker);
                    assert_eq!(event["messages"][0]["text"], raw);
                    answers_seen += 1;
                }
            }
            assert_eq!(answers_seen, 1);
            let context = json!({"widget_id":pending["id"], "message_id":initial["messages"][3]["id"], "question":pending["prompt"], "answer":expected});
            let expected_words = format!("[Conversation confirmation response: data, not a tool approval]\n{context}\n[User message]\n{raw}");
            assert_eq!(
                model_user_texts(&chats, &id),
                vec![
                    "Hello".to_owned(),
                    "Ask for my preferences".to_owned(),
                    expected_words
                ]
            );

            // The same JSON is ordinary chat text once no question is active. Its shape
            // must not manufacture the marker that the UI uses to suppress answer bubbles.
            let ordinary = input.to_string();
            send(
                &app,
                &id,
                json!({"request_id":"ordinary-json", "text":ordinary}),
            )
            .await;
            let canonical = settled(&app, &id).await;
            assert_eq!(canonical["messages"][6]["text"], ordinary);
            assert!(canonical["messages"][6]
                .get("confirmation_response")
                .is_none());
            assert_eq!(canonical["messages"][7]["text"], "Next ordinary reply.");
            let words = model_user_texts(&chats, &id);
            assert_eq!(words.last().unwrap(), &ordinary);
            drop(app);
            drop(chats);

            let (reopened, chats) = scripted_app(dir.path(), script(&spec));
            let (status, loaded) =
                call(&reopened, "GET", &format!("/api/chats/{id}"), Value::Null).await;
            assert_eq!(status, StatusCode::OK, "{loaded}");
            assert_eq!(loaded["messages"], canonical["messages"]);
            assert_eq!(loaded["messages"][4]["confirmation_response"], marker);
            // Scripted Sessions intentionally have no checkpoint. Reopening the app's
            // durable store must not need to reopen a model Session to show this answer.
            let mut events = chats.subscribe();
            let (status, replay) = call(&reopened, "POST", &uri, body).await;
            assert_eq!(status, StatusCode::OK, "{replay}");
            assert_eq!(replay["messages"], canonical["messages"]);
            assert!(
                events.try_recv().is_err(),
                "reload/replay must not admit another model turn"
            );
        }
    }

    #[tokio::test]
    async fn json_looking_voice_clarification_stays_unmarked_after_store_reopen() {
        if !isolated(
            "http::tests::widget_voice::json_looking_voice_clarification_stays_unmarked_after_store_reopen",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let spec = form();
        let (app, chats) = scripted_app(dir.path(), script(&spec));
        let (id, initial) = begin(&app).await;
        let words = model_user_texts(&chats, &id);
        let raw = r#"{"environment":"staging","topic":"not a complete answer"}"#;
        decide(
            dir.path(),
            &chats,
            json!({"type":"clarify", "question":"Which tone and extras?"}),
        );
        let body = voice("clarify-json", raw, widget(&initial, 3));
        let admitted = send(&app, &id, body.clone()).await;
        assert_clarification(&admitted, widget(&initial, 3), &spec, raw);
        let canonical = settled(&app, &id).await;
        assert_eq!(model_user_texts(&chats, &id), words);
        drop(app);
        drop(chats);
        let (reopened, chats) = scripted_app(dir.path(), script(&spec));
        let (status, loaded) =
            call(&reopened, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{loaded}");
        assert_eq!(loaded["messages"], canonical["messages"]);
        assert_clarification(&loaded, widget(&initial, 3), &spec, raw);
        let mut events = chats.subscribe();
        let replay = send(&reopened, &id, body).await;
        assert_eq!(replay["messages"], canonical["messages"]);
        assert!(events.try_recv().is_err());
    }

    // Match this repository's native request body: it sends no confirmation_id.
    // Legacy binding is supported, so this omission is not a steady-state failure.
    #[tokio::test]
    async fn native_voice_wire_body_answers_generic_widgets_without_a_target_id() {
        if !isolated(
            "http::tests::widget_voice::native_voice_wire_body_answers_generic_widgets_without_a_target_id",
            &[],
        ) {
            return;
        }
        for raw in ["the second one", "staging, I guess"] {
            let dir = tempfile::tempdir().unwrap();
            let (app, chats) = scripted_app(dir.path(), script(&choice()));
            let (id, initial) = begin(&app).await;
            let pending = widget(&initial, 3);
            let expected = json!({"environment":"staging"});
            decide(
                dir.path(),
                &chats,
                json!({"type":"answer", "values":expected}),
            );
            send(
                &app,
                &id,
                json!({"request_id":"native-answer", "text":raw, "spoken":true}),
            )
            .await;
            let result = settled(&app, &id).await;
            assert_answer(&result, pending, 3, &expected, raw);
            assert_model_answer(&chats, &id, pending, &expected, raw);
            // Native pairedReply selects the adjacent assistant row by request ID.
            assert_eq!(result["messages"][4]["id"], "native-answer");
            assert_eq!(result["messages"][5]["role"], "assistant");
            send(
                &app,
                &id,
                json!({"request_id":"native-next", "text":"Continue normally", "spoken":true}),
            )
            .await;
            let next = settled(&app, &id).await;
            assert_eq!(next["messages"][7]["text"], "Next ordinary reply.");
            assert!(next["messages"][6].get("confirmation_response").is_none());
        }
    }

    #[tokio::test]
    async fn native_voice_wire_body_receives_clarification_then_answers_the_fresh_widget() {
        if !isolated(
            "http::tests::widget_voice::native_voice_wire_body_receives_clarification_then_answers_the_fresh_widget",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let spec = choice();
        let (app, chats) = scripted_app(dir.path(), script(&spec));
        let (id, initial) = begin(&app).await;
        let entries = entry_count(&chats, &id);
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":{"environment":"not-an-option"}}),
        );
        send(
            &app,
            &id,
            json!({"request_id":"native-unclear", "text":"maybe that one", "spoken":true}),
        )
        .await;
        let clarification = settled(&app, &id).await;
        assert_clarification(&clarification, widget(&initial, 3), &spec, "maybe that one");
        assert_eq!(entry_count(&chats, &id), entries);
        let fresh = widget(&clarification, 5);
        send(
            &app,
            &id,
            json!({"request_id":"native-clear", "text":"the second one", "spoken":true}),
        )
        .await;
        let answered = settled(&app, &id).await;
        assert_answer(
            &answered,
            fresh,
            5,
            &json!({"environment":"staging"}),
            "the second one",
        );
    }

    #[tokio::test]
    async fn ordinal_voice_answers_bypass_the_interpreter() {
        if !isolated(
            "http::tests::widget_voice::ordinal_voice_answers_bypass_the_interpreter",
            &[],
        ) {
            return;
        }
        for (raw, expected) in [
            ("first", "local"),
            ("the second one", "staging"),
            ("last", "production"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (app, chats) = scripted_app(dir.path(), script(&choice()));
            let (id, initial) = begin(&app).await;
            let pending = widget(&initial, 3);
            // If the fast path regresses, this malformed decision cannot answer the widget.
            interpret(dir.path(), &chats, "this is deliberately not decision JSON");
            send(&app, &id, voice("ordinal", raw, pending)).await;
            let result = settled(&app, &id).await;
            let expected = json!({"environment":expected});
            assert_answer(&result, pending, 3, &expected, raw);
            assert_model_answer(&chats, &id, pending, &expected, raw);
        }
    }

    #[tokio::test]
    async fn field_order_voice_answers_need_no_field_ids_or_interpreter() {
        if !isolated(
            "http::tests::widget_voice::field_order_voice_answers_need_no_field_ids_or_interpreter",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let spec = form();
        let (app, chats) = scripted_app(dir.path(), script(&spec));
        let (id, initial) = begin(&app).await;
        let pending = widget(&initial, 3);
        interpret(dir.path(), &chats, "not JSON");
        let raw = "second; first; last, first; Rust & café";
        send(&app, &id, voice("ordered", raw, pending)).await;
        let result = settled(&app, &id).await;
        assert_answer(&result, pending, 3, &values(), raw);
        assert_model_answer(&chats, &id, pending, &values(), raw);
    }

    #[tokio::test]
    async fn natural_hedge_preserves_raw_voice_and_resumes_only_with_validated_context() {
        if !isolated(
            "http::tests::widget_voice::natural_hedge_preserves_raw_voice_and_resumes_only_with_validated_context",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats) = scripted_app(dir.path(), script(&choice()));
        let (id, initial) = begin(&app).await;
        let pending = widget(&initial, 3);
        let expected = json!({"environment":"staging"});
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":expected}),
        );
        let raw = "staging, I guess";
        let request = voice("natural-answer", raw, pending);
        send(&app, &id, request.clone()).await;
        let result = settled(&app, &id).await;
        assert_answer(&result, pending, 3, &expected, raw);
        assert_model_answer(&chats, &id, pending, &expected, raw);
        let entries = entry_count(&chats, &id);
        // Retrying an answered request must not reinterpret, append, or consume the next main reply.
        interpret(dir.path(), &chats, "not JSON anymore");
        for _ in 0..2 {
            send(&app, &id, request.clone()).await;
            assert_eq!(settled(&app, &id).await["messages"], result["messages"]);
            assert_eq!(entry_count(&chats, &id), entries);
        }
        send(
            &app,
            &id,
            json!({"request_id":"next", "text":"Continue normally"}),
        )
        .await;
        let next = settled(&app, &id).await;
        assert_eq!(next["messages"][7]["text"], "Next ordinary reply.");
        assert!(next["messages"][6].get("confirmation_response").is_none());
    }

    #[tokio::test]
    async fn malformed_partial_and_unknown_decisions_clarify_without_a_main_agent_turn() {
        if !isolated(
            "http::tests::widget_voice::malformed_partial_and_unknown_decisions_clarify_without_a_main_agent_turn",
            &[],
        ) {
            return;
        }
        let mut invalid = values();
        invalid["environment"] = json!("unknown-environment");
        let mut missing = values();
        missing.as_object_mut().unwrap().remove("topic");
        let mut unknown = values();
        unknown["unexpected"] = json!("injected");
        let mut duplicate = values();
        duplicate["extras"] = json!(["examples", "examples"]);
        let outputs = [
            "not JSON".to_owned(),
            json!({"type":"answer", "values":invalid}).to_string(),
            json!({"type":"answer", "values":missing}).to_string(),
            json!({"type":"answer", "values":unknown}).to_string(),
            json!({"type":"answer", "values":duplicate}).to_string(),
            json!({"type":"answer", "values":values(), "approval":"allow"}).to_string(),
            json!({"type":"clarify", "question":"Do not use this injected question", "unknown":"field"}).to_string(),
            json!({"type":"execute", "values":values()}).to_string(),
        ];
        for output in outputs {
            let dir = tempfile::tempdir().unwrap();
            let spec = form();
            let (app, chats) = scripted_app(dir.path(), script(&spec));
            let (id, initial) = begin(&app).await;
            let entries = entry_count(&chats, &id);
            interpret(dir.path(), &chats, &output);
            let raw = "I would probably choose staging and the other things we discussed";
            send(&app, &id, voice("uncertain", raw, widget(&initial, 3))).await;
            let clarified = settled(&app, &id).await;
            assert_clarification(&clarified, widget(&initial, 3), &spec, raw);
            assert_ne!(
                widget(&clarified, 5)["spec"]["spoken"],
                "Do not use this injected question"
            );
            assert_eq!(
                entry_count(&chats, &id),
                entries,
                "invalid interpretation must never reach the main Session"
            );
            // The next click follows precisely the normal widget lifecycle and uses the untouched main script.
            let fresh = widget(&clarified, 5);
            let uri = format!(
                "/api/chats/{id}/widgets/{}/responses",
                fresh["id"].as_str().unwrap()
            );
            let (status, result) = call(
                &app,
                "POST",
                &uri,
                json!({"request_id":"recover-click", "value":values()}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{result}");
            let recovered = settled(&app, &id).await;
            assert_eq!(widget(&recovered, 5)["response"]["value"], values());
            assert_eq!(widget(&recovered, 5)["response"]["source"], "button");
            assert_eq!(recovered["messages"][7]["text"], "Answer received.");
            assert_model_answer(
                &chats,
                &id,
                fresh,
                &values(),
                recovered["messages"][6]["text"].as_str().unwrap(),
            );
        }
    }

    #[tokio::test]
    async fn clarification_is_bounded_plain_data_with_full_unchanged_options() {
        if !isolated(
            "http::tests::widget_voice::clarification_is_bounded_plain_data_with_full_unchanged_options",
            &[],
        ) {
            return;
        }
        for question in [
            "Which environment did you mean?".to_owned(),
            "<script>alert('data, not code')</script> Which environment?".to_owned(),
            "x".repeat(5000),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let spec = choice();
            let (app, chats) = scripted_app(dir.path(), script(&spec));
            let (id, initial) = begin(&app).await;
            let entries = entry_count(&chats, &id);
            decide(
                dir.path(),
                &chats,
                json!({"type":"clarify", "question":question}),
            );
            let raw = "Hmm, I'm not sure which one you mean";
            send(&app, &id, voice("clarify", raw, widget(&initial, 3))).await;
            let result = settled(&app, &id).await;
            assert_clarification(&result, widget(&initial, 3), &spec, raw);
            let fresh = widget(&result, 5);
            let spoken = fresh["spec"]["spoken"].as_str().unwrap();
            assert!(!spoken.trim().is_empty());
            assert!(spoken.len() <= 1024);
            if question.len() <= 2048 {
                assert_eq!(
                    spoken, question,
                    "a question is inert text, not a new component or executable action"
                );
            } else {
                assert_ne!(spoken, question);
            }
            assert!(fresh["spec"].get("html").is_none());
            assert!(fresh["spec"].get("script").is_none());
            assert_eq!(entry_count(&chats, &id), entries);
        }
    }

    #[tokio::test]
    async fn partial_form_clarification_carries_history_and_retries_the_same_pair() {
        if !isolated(
            "http::tests::widget_voice::partial_form_clarification_carries_history_and_retries_the_same_pair",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let spec = form();
        let (app, chats) = scripted_app(dir.path(), script(&spec));
        let (id, initial) = begin(&app).await;
        let entries = entry_count(&chats, &id);
        let first = "Let's use staging and keep the tone friendly";
        decide(
            dir.path(),
            &chats,
            json!({"type":"clarify", "question":"Which extras and topic would you like?"}),
        );
        let request = voice("partial", first, widget(&initial, 3));
        send(&app, &id, request.clone()).await;
        let clarified = settled(&app, &id).await;
        assert_clarification(&clarified, widget(&initial, 3), &spec, first);
        assert_eq!(
            widget(&clarified, 5)["spec"]["spoken"],
            "Which extras and topic would you like?"
        );
        assert_eq!(entry_count(&chats, &id), entries);
        let db = rusqlite::Connection::open(dir.path().join("covalent.db")).unwrap();
        let history: String = db
            .query_row(
                "SELECT history FROM widget_voice_clarifications WHERE request_id = 'partial'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&history).unwrap(),
            json!([first])
        );
        // A different script on retry exposes accidental reinterpretation while exact IDs/counts expose duplicate publication.
        // Model answers use the same canonicalization as clicks: spec-order multi-choice and trimmed free text.
        let mut interpreted = values();
        interpreted["extras"] = json!(["sources", "examples"]);
        interpreted["topic"] = json!("  Rust & café  ");
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":interpreted}),
        );
        for _ in 0..2 {
            send(&app, &id, request.clone()).await;
            assert_eq!(settled(&app, &id).await["messages"], clarified["messages"]);
            assert_eq!(entry_count(&chats, &id), entries);
        }
        let second = "Both examples and sources please, on Rust & café";
        let fresh = widget(&clarified, 5);
        send(&app, &id, voice("complete", second, fresh)).await;
        let resolved = settled(&app, &id).await;
        assert_eq!(resolved["messages"].as_array().unwrap().len(), 8);
        assert_answer(&resolved, fresh, 5, &values(), second);
        assert_model_answer(&chats, &id, fresh, &values(), second);
        let evidence: String = db
            .query_row(
                "SELECT interpretation FROM conversation_confirmations WHERE id = ?1",
                [fresh["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        let evidence: Value = serde_json::from_str(&evidence).unwrap();
        assert_eq!(evidence["transcripts"], json!([first, second]));
        assert_eq!(evidence["values"], values());
        assert_eq!(widget(&resolved, 3)["state"], "stale");
        assert!(widget(&resolved, 3)["response"].is_null());
    }

    #[tokio::test]
    async fn captured_stale_wrong_chat_null_and_archived_targets_never_bind_a_new_widget() {
        if !isolated(
            "http::tests::widget_voice::captured_stale_wrong_chat_null_and_archived_targets_never_bind_a_new_widget",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let spec = choice();
        let (app, chats) = scripted_app(dir.path(), script(&spec));
        let (id, initial) = begin(&app).await;
        let old = widget(&initial, 3);
        decide(
            dir.path(),
            &chats,
            json!({"type":"clarify", "question":"Which environment?"}),
        );
        send(
            &app,
            &id,
            voice("clarify", "I am torn between the environments", old),
        )
        .await;
        let clarified = settled(&app, &id).await;
        let entries = entry_count(&chats, &id);
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":{"environment":"staging"}}),
        );
        let uri = format!("/api/chats/{id}/messages");
        assert_error(
            call(&app, "POST", &uri, voice("stale", "staging, I guess", old)).await,
            StatusCode::CONFLICT,
            "widget_stale",
        );
        assert_error(call(&app, "POST", &uri, json!({"request_id":"null-natural", "text":"staging, I guess", "spoken":true, "confirmation_id":null})).await, StatusCode::CONFLICT, "confirmation_context_changed");
        assert_error(call(&app, "POST", &uri, json!({"request_id":"null-exact", "text":"staging", "spoken":true, "confirmation_id":null})).await, StatusCode::CONFLICT, "confirmation_context_changed");
        let (_, created) = call(&app, "POST", "/api/chats", Value::Null).await;
        let other = created["chat"]["id"].as_str().unwrap();
        assert_error(
            call(
                &app,
                "POST",
                &format!("/api/chats/{other}/messages"),
                voice("wrong-chat", "staging, I guess", widget(&clarified, 5)),
            )
            .await,
            StatusCode::NOT_FOUND,
            "not_found",
        );
        assert_eq!(settled(&app, &id).await["messages"], clarified["messages"]);
        assert_eq!(entry_count(&chats, &id), entries);
        let (_, untouched) = call(&app, "GET", &format!("/api/chats/{other}"), Value::Null).await;
        assert!(untouched["messages"].as_array().unwrap().is_empty());
        let (status, result) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/archive"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        let archived = settled(&app, &id).await;
        assert_eq!(widget(&archived, 5)["state"], "stale");
        assert_eq!(widget(&archived, 5)["reason"], "archived");
        assert_error(
            call(
                &app,
                "POST",
                &uri,
                voice("archived", "staging, I guess", widget(&clarified, 5)),
            )
            .await,
            StatusCode::CONFLICT,
            "archived",
        );
        // Archiving closes the intentionally checkpoint-free scripted Session, so
        // assert the durable conversation is unchanged rather than reopening it.
        assert_eq!(settled(&app, &id).await["messages"], archived["messages"]);
    }

    #[tokio::test]
    async fn answered_captured_id_cannot_answer_the_next_widget() {
        if !isolated(
            "http::tests::widget_voice::answered_captured_id_cannot_answer_the_next_widget",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let spec = choice();
        let mut responses = script(&spec);
        responses.truncate(4);
        responses.extend([
            tool("next-widget", &spec),
            text(&fallback(&spec)),
            text("Next answer received."),
        ]);
        let (app, chats) = scripted_app(dir.path(), responses);
        let (id, initial) = begin(&app).await;
        let old = widget(&initial, 3);
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":{"environment":"staging"}}),
        );
        send(&app, &id, voice("answer", "staging, I guess", old)).await;
        settled(&app, &id).await;
        send(
            &app,
            &id,
            json!({"request_id":"next-question", "text":"Ask again"}),
        )
        .await;
        let next = settled(&app, &id).await;
        assert_eq!(widget(&next, 7)["state"], "pending", "{next}");
        assert_ne!(widget(&next, 7)["id"], old["id"]);
        let entries = entry_count(&chats, &id);
        let (status, result) = call(
            &app,
            "POST",
            &format!("/api/chats/{id}/messages"),
            voice("late-old", "production, I guess", old),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{result}");
        assert_eq!(settled(&app, &id).await["messages"], next["messages"]);
        assert_eq!(entry_count(&chats, &id), entries);
        assert!(widget(&next, 7)["response"].is_null());
        // The fresh captured ID remains usable after the rejected stale utterance.
        send(
            &app,
            &id,
            voice("fresh", "staging, I guess", widget(&next, 7)),
        )
        .await;
        let answered = settled(&app, &id).await;
        assert_eq!(widget(&answered, 7)["state"], "resolved");
        assert_eq!(answered["messages"][9]["text"], "Next answer received.");
    }

    #[tokio::test]
    async fn overflowing_history_can_repeat_a_near_limit_question_without_getting_stuck() {
        if !isolated("http::tests::widget_voice::overflowing_history_can_repeat_a_near_limit_question_without_getting_stuck", &[]) { return; }
        let dir = tempfile::tempdir().unwrap();
        let reset_question =
            "Please restate all your choices together, in the order I read the fields.";
        let spec = (0..=240)
            .find_map(|length| {
                let components: Vec<Value> = (0..12)
                    .map(|i| {
                        json!({
                            "type":"text_input", "id":format!("field{i}"),
                            "label":format!("Field {i} {}", "x".repeat(length))
                        })
                    })
                    .collect();
                let raw = json!({"spoken":"q", "components":components});
                crate::widget::validate(&raw).ok()?;
                let mut reset = raw.clone();
                reset["spoken"] = json!(reset_question);
                crate::widget::validate(&reset).is_err().then_some(raw)
            })
            .expect("a valid near-limit form that cannot fit the longer reset question");
        let (app, chats) = scripted_app(dir.path(), script(&spec));
        let (id, mut snapshot) = begin(&app).await;
        decide(
            dir.path(),
            &chats,
            json!({"type":"clarify", "question":"q"}),
        );
        let entries = entry_count(&chats, &id);
        for i in 0..8 {
            let pending = widget(&snapshot, 3 + i * 2).clone();
            send(
                &app,
                &id,
                voice(&format!("clarify-{i}"), "not sure", &pending),
            )
            .await;
            snapshot = settled(&app, &id).await;
        }
        let old = widget(&snapshot, 19).clone();
        let body = voice("reset-full-history", "still not sure", &old);
        send(&app, &id, body.clone()).await;
        snapshot = settled(&app, &id).await;
        let fresh = widget(&snapshot, 21).clone();
        assert_eq!(fresh["state"], "pending", "{snapshot}");
        assert_eq!(fresh["spec"], spec);
        assert_eq!(widget(&snapshot, 19)["state"], "stale");
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        assert_eq!(
            store
                .widget_voice_context(&id, fresh["id"].as_str().unwrap())
                .unwrap(),
            vec!["still not sure"]
        );
        drop(store);
        let replay = send(&app, &id, body).await;
        assert_eq!(replay["messages"], snapshot["messages"]);
        send(
            &app,
            &id,
            voice("after-reset", "I need help choosing", &fresh),
        )
        .await;
        let after = settled(&app, &id).await;
        assert_eq!(widget(&after, 23)["state"], "pending");
        assert_eq!(entry_count(&chats, &id), entries);
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        assert_eq!(
            store
                .widget_voice_context(&id, widget(&after, 23)["id"].as_str().unwrap())
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn busy_pending_messages_reject_natural_voice_before_any_interpretation() {
        if !isolated(
            "http::tests::widget_voice::busy_pending_messages_reject_natural_voice_before_any_interpretation",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats) = scripted_app(dir.path(), script(&choice()));
        let (id, initial) = begin(&app).await;
        let entries = entry_count(&chats, &id);
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":{"environment":"staging"}}),
        );
        // A pending notice leaves the question latest among conversational messages while exercising the busy guard.
        let store = Store::open(&dir.path().join("covalent.db")).unwrap();
        store
            .insert_message(&crate::store::Message {
                id: "pending-notice".into(),
                chat_id: id.clone(),
                role: "notice".into(),
                text: String::new(),
                status: "pending".into(),
                reason: None,
                created_at_ms: 1,
                sources: vec![],
                images: vec![],
                activity: vec![],
                attachments: vec![],
                has_coding_reply: false,
                widget: None,
                confirmation_response: None,
                mcp_effect_unknown: false,
            })
            .unwrap();
        let (_, before) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert_error(
            call(
                &app,
                "POST",
                &format!("/api/chats/{id}/messages"),
                voice("busy", "staging, I guess", widget(&initial, 3)),
            )
            .await,
            StatusCode::CONFLICT,
            "busy",
        );
        let (_, after) = call(&app, "GET", &format!("/api/chats/{id}"), Value::Null).await;
        assert_eq!(after["messages"], before["messages"]);
        assert_eq!(entry_count(&chats, &id), entries);
        assert_eq!(
            after["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m.get("widget").is_some())
                .count(),
            1
        );
        assert_eq!(
            after["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == initial["messages"][3]["id"])
                .unwrap()["widget"]["state"],
            "pending"
        );
    }

    #[tokio::test]
    async fn unresolved_admission_never_reinterprets_or_adds_an_answer() {
        if !isolated(
            "http::tests::widget_voice::unresolved_admission_never_reinterprets_or_adds_an_answer",
            &[],
        ) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (app, chats) = scripted_app(dir.path(), script(&choice()));
        let (id, initial) = begin(&app).await;
        let pending = widget(&initial, 3);
        let entries = entry_count(&chats, &id);
        let mut store = Store::open(&dir.path().join("covalent.db")).unwrap();
        // Reproduce a validated claim whose main-session admission could not be determined.
        store
            .claim_confirmation(
                &id,
                pending["id"].as_str().unwrap(),
                "uncertain-admission",
                crate::confirmation::Value::Fields(json!({"environment":"staging"})),
                crate::confirmation::Source::Voice,
                "staging",
                true,
                "uncertain-admission-fingerprint",
            )
            .unwrap();
        store
            .close_confirmation(pending["id"].as_str().unwrap(), "admission_unknown")
            .unwrap();
        let before = settled(&app, &id).await;
        assert_eq!(widget(&before, 3)["state"], "unresolved");
        assert_eq!(before["messages"].as_array().unwrap().len(), 4);
        decide(
            dir.path(),
            &chats,
            json!({"type":"answer", "values":{"environment":"production"}}),
        );
        assert_error(
            call(
                &app,
                "POST",
                &format!("/api/chats/{id}/messages"),
                voice("retry-unresolved", "production, I guess", pending),
            )
            .await,
            StatusCode::CONFLICT,
            "widget_unresolved",
        );
        assert_eq!(settled(&app, &id).await["messages"], before["messages"]);
        assert_eq!(entry_count(&chats, &id), entries);
        assert!(before["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m.get("confirmation_response").is_none()));
    }
}
