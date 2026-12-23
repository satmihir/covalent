mod confirmation_admission {
    use super::*;
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn fixture(root: &std::path::Path) -> (Arc<Chats>, Chat) {
        let script = root.join("confirmation-admission.json");
        let question = |id: &str| {
            json!({"blocks":[{"kind":"tool_call","call":{
            "call_id":id,"name":"show_confirmation","arguments":"{\"prompt\":\"Continue?\"}"}}]})
        };
        let text = |text: &str| json!({"blocks":[{"kind":"text","text":text}]});
        std::fs::write(
            &script,
            serde_json::to_vec(&json!([
                text("Hello"),
                question("q1"),
                text("Continue?\n\nReply Yes or No."),
                text("Answer received"),
                question("q2"),
                text("Continue?\n\nReply Yes or No.")
            ]))
            .unwrap(),
        )
        .unwrap();
        let chats = Chats::new(
            Store::open(&root.join("confirmations.db")).unwrap(),
            Launch {
                data: root.into(),
                model: Some("gpt-6-sol".into()),
                effort: Some("low".into()),
                title_model: None,
                title_effort: None,
                scripted: Some(script),
                images: false,
                mcp_servers: Vec::new(),
                google: None,
            },
        );
        let chat = chats.create(None, None).unwrap();
        chats.send(&chat.id, "hello", "Hello", false, &[]).unwrap();
        settled(&chats, &chat.id);
        (chats, chat)
    }

    fn settled(chats: &Chats, id: &str) -> Vec<Message> {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let messages = chats.get(id).unwrap().1;
            if messages.iter().all(|m| m.status != "pending") {
                return messages;
            }
            assert!(Instant::now() < until, "reply did not settle");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn question(chats: &Arc<Chats>, id: &str) -> confirmation::Widget {
        chats.send(id, "ask", "Ask me", false, &[]).unwrap();
        settled(chats, id).last().unwrap().widget.clone().unwrap()
    }

    #[test]
    fn rejected_claim_is_terminal_and_replay_never_resubmits() {
        let Some(root) = crate::coding::tests::isolated("chats::tests::confirmation_admission::rejected_claim_is_terminal_and_replay_never_resubmits") else { return; };
        let (chats, chat) = fixture(&root);
        let widget = question(&chats, &chat.id);
        // Close after snapshot/preflight but before the durable claim and Session call.
        let api = chats.session(&chat.id).unwrap();
        chats.after_notice_snapshot(move || {
            api.close().unwrap();
        });
        let error = chats
            .respond(&chat.id, &widget.id, "answer", AnswerValue::Yes)
            .unwrap_err();
        assert_eq!(error.code, "unavailable");
        let receipt = chats
            .store
            .lock()
            .unwrap()
            .confirmation_receipt("answer")
            .unwrap()
            .unwrap();
        assert_eq!(receipt.widget.state, "stale");
        assert_eq!(receipt.widget.reason.as_deref(), Some("admission_rejected"));
        assert_eq!(chats.get(&chat.id).unwrap().1.len(), 4);
        assert_eq!(
            chats
                .respond(&chat.id, &widget.id, "answer", AnswerValue::Yes)
                .unwrap_err()
                .code,
            "widget_admission_rejected"
        );
        assert_eq!(
            chats
                .respond(&chat.id, &widget.id, "answer", AnswerValue::No)
                .unwrap_err()
                .code,
            "request_conflict"
        );
    }

    #[test]
    fn pair_commit_failure_retains_an_uncertain_claim() {
        let Some(root) = crate::coding::tests::isolated(
            "chats::tests::confirmation_admission::pair_commit_failure_retains_an_uncertain_claim",
        ) else {
            return;
        };
        let (chats, chat) = fixture(&root);
        let widget = question(&chats, &chat.id);
        let conn = rusqlite::Connection::open(root.join("confirmations.db")).unwrap();
        conn.execute_batch("CREATE TRIGGER fail_answer BEFORE INSERT ON messages WHEN NEW.id = 'answer' BEGIN SELECT RAISE(FAIL, 'injected persistence failure'); END;").unwrap();
        assert!(chats
            .respond(&chat.id, &widget.id, "answer", AnswerValue::Yes)
            .is_err());
        let receipt = chats
            .store
            .lock()
            .unwrap()
            .confirmation_receipt("answer")
            .unwrap()
            .unwrap();
        assert_eq!(receipt.widget.state, "unresolved");
        assert_eq!(chats.get(&chat.id).unwrap().1.len(), 4);
        conn.execute_batch("DROP TRIGGER fail_answer;").unwrap();
        assert_eq!(
            chats
                .respond(&chat.id, &widget.id, "answer", AnswerValue::Yes)
                .unwrap_err()
                .code,
            "widget_unresolved"
        );
        let api = chats.session(&chat.id).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !api.get_snapshot().unwrap().live_runs.is_empty() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(chats.get(&chat.id).unwrap().1.len(), 4);
    }

    #[test]
    fn failed_newer_intent_makes_a_late_finalized_question_stale() {
        let Some(root) = crate::coding::tests::isolated("chats::tests::confirmation_admission::failed_newer_intent_makes_a_late_finalized_question_stale") else { return; };
        let (chats, chat) = fixture(&root);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        *chats.before_reply_finish.lock().unwrap() = Some(Box::new(move || {
            ready_tx.send(()).unwrap();
            finish_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        chats.send(&chat.id, "ask", "Ask me", false, &[]).unwrap();
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let api = chats.session(&chat.id).unwrap();
        chats.after_notice_snapshot(move || {
            api.close().unwrap();
        });
        assert_eq!(
            chats
                .send(&chat.id, "changed", "Actually, never mind", false, &[])
                .unwrap_err()
                .code,
            "unavailable"
        );
        finish_tx.send(()).unwrap();
        let messages = settled(&chats, &chat.id);
        assert_eq!(messages.len(), 4, "the failed new intent has no user row");
        let widget = messages.last().unwrap().widget.as_ref().unwrap();
        assert_eq!(widget.state, "stale");
        assert_eq!(widget.reason.as_deref(), Some("superseded"));
    }
}
