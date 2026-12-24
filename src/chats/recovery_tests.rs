use super::*;
use crate::coding::tests::{coding, eventually, isolated};
use reagent::session_api::EntryContent;

fn summary_in_checkpoint(session: &str, before_run: bool) {
    // The isolated reactor process is stopped before this fixture rewrites its
    // checkpoint. This models a summary retained by a compacted session.
    let path = reagent::checkpoint::directory(session)
        .unwrap()
        .join("checkpoint.json");
    let mut envelope: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let history = envelope["state"]["history"].as_array_mut().unwrap();
    let summary = json!({"kind":"summary","summary":{"text":"Earlier work","replaced_entries":1,"model":"gpt-6.1-sol"}});
    if before_run {
        history.insert(0, summary);
    } else {
        history.clear();
        history.push(summary);
    }
    let state = envelope["state"].to_string();
    envelope["sha256"] = json!(format!("{:x}", Sha256::digest(state.as_bytes())));
    std::fs::write(path, serde_json::to_vec(&envelope).unwrap()).unwrap();
}

fn launch(coding: &crate::coding::Coding) -> Launch {
    Launch {
        model: Some("gpt-6.1-sol".into()),
        effort: Some("low".into()),
        title_model: None,
        title_effort: None,
        scripted: None,
        data: coding.data.clone(),
        images: false,
        mcp_servers: vec![],
        google: None,
    }
}

#[test]
fn old_compaction_before_the_queued_answer_does_not_block_recovery() {
    let Some(root) = isolated(
        "chats::recovery_tests::old_compaction_before_the_queued_answer_does_not_block_recovery",
    ) else {
        return;
    };
    let coding = coding(&root);
    let open = || {
        Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch(&coding),
            coding.clone(),
        )
    };
    let chats = open();
    let chat = chats.create(None, None).unwrap().id;
    let (_, begun) = coding
        .start("me/proj", "old-summary", "HOLD_ME", "gpt-6.1-sol", "high")
        .unwrap();
    let run = begun.run.clone();
    chats.watch(&chat, begun);
    let ask = crate::jobs::report(
        "job_ask",
        &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
    )
    .unwrap();
    let job = chats
        .store
        .lock()
        .unwrap()
        .job_report(&run.session.instance_id, &ask)
        .unwrap()
        .remove(0);
    let q = job.question.unwrap();
    std::fs::write(root.join("release-held-model"), "").unwrap();
    eventually("the question to wait", || {
        chats.jobs(&chat).unwrap()[0].state == "waiting"
    });
    let reactor = coding.reactor().unwrap();
    reactor.stop(&run.session.instance_id).unwrap();
    summary_in_checkpoint(&run.session.session_id, true);
    assert!(reactor
        .read(&run.session.instance_id, None)
        .unwrap()
        .entries
        .iter()
        .any(|e| matches!(e.content, EntryContent::Summary { .. })));
    let id = format!("answer-{}", q.id);
    {
        let store = chats.store.lock().unwrap();
        assert!(store
            .answer_question(&job.id, &q.id, "A", now_ms())
            .unwrap());
        assert!(store
            .pending_delivery(&id)
            .unwrap()
            .unwrap()
            .prior_runs
            .contains(&run.run_id));
    }
    drop(chats);
    let chats = open();
    chats.follow_jobs().unwrap();
    eventually("the old-summary answer to arrive", || {
        chats.jobs(&chat).unwrap()[0].state == "finished"
    });
    let history = coding.read("old-summary", None).unwrap()["history"].to_string();
    assert_eq!(history.matches("Answer: A").count(), 1, "{history}");
    assert!(chats.store.lock().unwrap().delivery_was_sent(&id).unwrap());
}

#[test]
fn already_heard_answer_after_old_compaction_is_not_repeated() {
    let Some(root) = isolated(
        "chats::recovery_tests::already_heard_answer_after_old_compaction_is_not_repeated",
    ) else {
        return;
    };
    let coding = coding(&root);
    let open = || {
        Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch(&coding),
            coding.clone(),
        )
    };
    let chats = open();
    let chat = chats.create(None, None).unwrap().id;
    let (_, begun) = coding
        .start("me/proj", "heard-summary", "HOLD_ME", "gpt-6.1-sol", "high")
        .unwrap();
    let run = begun.run.clone();
    chats.watch(&chat, begun);
    let ask = crate::jobs::report(
        "job_ask",
        &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
    )
    .unwrap();
    let job = chats
        .store
        .lock()
        .unwrap()
        .job_report(&run.session.instance_id, &ask)
        .unwrap()
        .remove(0);
    let q = job.question.unwrap();
    std::fs::write(root.join("release-held-model"), "").unwrap();
    eventually("the question to wait", || {
        chats.jobs(&chat).unwrap()[0].state == "waiting"
    });
    let reactor = coding.reactor().unwrap();
    reactor.stop(&run.session.instance_id).unwrap();
    summary_in_checkpoint(&run.session.session_id, true);
    let id = format!("answer-{}", q.id);
    let row = {
        let store = chats.store.lock().unwrap();
        assert!(store
            .answer_question(&job.id, &q.id, "A", now_ms())
            .unwrap());
        store.pending_delivery(&id).unwrap().unwrap()
    };
    reactor
        .send_once(&row.seat, &id, &row.wire_text(), Some(crate::coding::NOTE))
        .unwrap();
    eventually("the accepted answer to be recorded", || {
        coding
            .read("heard-summary", None)
            .ok()
            .is_some_and(|h| h["history"].to_string().contains("Answer: A"))
    });
    drop(chats);
    let chats = open();
    chats.follow_jobs().unwrap();
    eventually("the existing answer to be recognized", || {
        chats.store.lock().unwrap().delivery_was_sent(&id).unwrap()
    });
    let history = coding.read("heard-summary", None).unwrap()["history"].to_string();
    assert_eq!(history.matches("Answer: A").count(), 1, "{history}");
}

#[test]
fn uncertain_compaction_reopens_question_and_emits_event() {
    let Some(root) =
        isolated("chats::recovery_tests::uncertain_compaction_reopens_question_and_emits_event")
    else {
        return;
    };
    let coding = coding(&root);
    let open = || {
        Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch(&coding),
            coding.clone(),
        )
    };
    let chats = open();
    let chat = chats.create(None, None).unwrap().id;
    let (_, begun) = coding
        .start(
            "me/proj",
            "unknown-summary",
            "HOLD_ME",
            "gpt-6.1-sol",
            "high",
        )
        .unwrap();
    let run = begun.run.clone();
    chats.watch(&chat, begun);
    let ask = crate::jobs::report(
        "job_ask",
        &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
    )
    .unwrap();
    let job = chats
        .store
        .lock()
        .unwrap()
        .job_report(&run.session.instance_id, &ask)
        .unwrap()
        .remove(0);
    let q = job.question.unwrap();
    std::fs::write(root.join("release-held-model"), "").unwrap();
    eventually("the question to wait", || {
        chats.jobs(&chat).unwrap()[0].state == "waiting"
    });
    let reactor = coding.reactor().unwrap();
    reactor.stop(&run.session.instance_id).unwrap();
    let id = format!("answer-{}", q.id);
    {
        let store = chats.store.lock().unwrap();
        assert!(store
            .answer_question(&job.id, &q.id, "A", now_ms())
            .unwrap());
        // A crash can occur after steer admission but before the row is marked sent.
        store.steer_intent(&id, &run.run_id).unwrap();
        store
            .queue_message(
                "message-retry",
                &chat,
                &job.id,
                "FOLLOW_UP after uncertainty",
                now_ms(),
            )
            .unwrap();
        store.steer_intent("message-retry", &run.run_id).unwrap();
    }
    // This summary might have swallowed that steer; the old anchor is gone.
    summary_in_checkpoint(&run.session.session_id, false);
    drop(chats);
    let chats = open();
    let mut events = chats.events.subscribe();
    chats.follow_jobs().unwrap();
    let mut saw_open = false;
    eventually("the uncertain question to reopen", || {
        while let Ok(event) = events.try_recv() {
            if let Event::Job { job: changed } = event {
                if changed.id == job.id
                    && changed.question.as_ref().is_some_and(|q| q.state == "open")
                {
                    saw_open = true;
                }
            }
        }
        saw_open
    });
    assert!(chats
        .store
        .lock()
        .unwrap()
        .pending_delivery(&id)
        .unwrap()
        .is_none());
    let reopened = chats.jobs(&chat).unwrap().remove(0);
    assert_eq!(reopened.state, "waiting");
    assert_eq!(reopened.question.unwrap().answer, None);
    eventually("the uncertain message to become retryable", || {
        chats
            .store
            .lock()
            .unwrap()
            .message_request("message-retry")
            .unwrap()
            .is_none()
    });
    chats
        .message_job(
            &chat,
            &job.id,
            json!({"request_id":"retry", "text":"FOLLOW_UP after uncertainty"}),
        )
        .unwrap();
    chats
        .answer_job(&chat, &job.id, json!({"question_id":q.id,"option":1}))
        .unwrap();
    eventually("the new choice to reach the session", || {
        chats.jobs(&chat).unwrap()[0].state == "finished"
    });
    let history = coding.read("unknown-summary", None).unwrap()["history"].to_string();
    assert_eq!(history.matches("Answer: B").count(), 1, "{history}");
    assert_eq!(
        history.matches("FOLLOW_UP after uncertainty").count(),
        1,
        "{history}"
    );
}

#[test]
fn uncertain_pending_steer_review_reopens_instead_of_stranding_the_answer() {
    let Some(root) = isolated("chats::recovery_tests::uncertain_pending_steer_review_reopens_instead_of_stranding_the_answer") else { return };
    let coding = coding(&root);
    let chats = Chats::with_coding(
        Store::open(&root.join("covalent.db")).unwrap(),
        launch(&coding),
        coding.clone(),
    );
    let chat = chats.create(None, None).unwrap().id;
    let (_, begun) = coding
        .start("me/proj", "unknown-steer", "HOLD_ME", "gpt-6.1-sol", "high")
        .unwrap();
    let run = begun.run.clone();
    chats.watch(&chat, begun);
    let ask = crate::jobs::report(
        "job_ask",
        &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
    )
    .unwrap();
    let job = chats
        .store
        .lock()
        .unwrap()
        .job_report(&run.session.instance_id, &ask)
        .unwrap()
        .remove(0);
    let q = job.question.unwrap();
    std::fs::write(root.join("release-held-model"), "").unwrap();
    eventually("the question to wait", || {
        chats.jobs(&chat).unwrap()[0].state == "waiting"
    });
    coding
        .reactor()
        .unwrap()
        .stop(&run.session.instance_id)
        .unwrap();
    let id = format!("answer-{}", q.id);
    {
        let store = chats.store.lock().unwrap();
        assert!(store
            .answer_question(&job.id, &q.id, "A", now_ms())
            .unwrap());
        store.steer_intent(&id, &run.run_id).unwrap();
    }
    summary_in_checkpoint(&run.session.session_id, false);
    let mut events = chats.events.subscribe();
    chats.review_steers(&chat, &run);
    assert_eq!(
        chats.jobs(&chat).unwrap()[0]
            .question
            .as_ref()
            .unwrap()
            .state,
        "open"
    );
    assert!(chats
        .store
        .lock()
        .unwrap()
        .pending_delivery(&id)
        .unwrap()
        .is_none());
    assert!(events.try_recv().is_ok_and(
        |e| matches!(e, Event::Job { job } if job.question.as_ref().is_some_and(|q| q.state == "open"))
    ));
    chats
        .answer_job(&chat, &job.id, json!({"question_id":q.id, "option":1}))
        .unwrap();
    eventually("the new answer to finish", || {
        chats.jobs(&chat).unwrap()[0].state == "finished"
    });
    assert_eq!(
        coding.read("unknown-steer", None).unwrap()["history"]
            .to_string()
            .matches("Answer: B")
            .count(),
        1
    );
}

#[test]
fn first_send_records_a_working_run_only_after_its_input_is_visible() {
    let Some(root) = isolated(
        "chats::recovery_tests::first_send_records_a_working_run_only_after_its_input_is_visible",
    ) else {
        return;
    };
    let coding = coding(&root);
    let chats = Chats::with_coding(
        Store::open(&root.join("covalent.db")).unwrap(),
        launch(&coding),
        coding.clone(),
    );
    let chat = chats.create(None, None).unwrap().id;
    let (_, begun) = coding
        .start("me/proj", "visible-run", "HOLD_ME", "gpt-6.1-sol", "high")
        .unwrap();
    let run = begun.run.clone();
    chats.watch(&chat, begun);
    eventually("the run's starting message to be saved", || {
        coding
            .read("visible-run", None)
            .ok()
            .is_some_and(|h| h["history"].to_string().contains("HOLD_ME"))
    });
    let ask = crate::jobs::report(
        "job_ask",
        &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
    )
    .unwrap();
    let job = chats
        .store
        .lock()
        .unwrap()
        .job_report(&run.session.instance_id, &ask)
        .unwrap()
        .remove(0);
    let q = job.question.unwrap();
    chats
        .answer_job(&chat, &job.id, json!({"question_id":q.id,"option":0}))
        .unwrap();
    let recorded: String = chats
        .store
        .lock()
        .unwrap()
        .conn
        .query_row(
            "SELECT prior_runs FROM job_outbox WHERE request_id = ?1",
            [format!("answer-{}", q.id)],
            |r| r.get(0),
        )
        .unwrap();
    let anchors: Vec<String> = serde_json::from_str(&recorded).unwrap();
    assert!(anchors.contains(&run.run_id));
    std::fs::write(root.join("release-held-model"), "").unwrap();
    eventually("the answer to finish", || {
        chats.jobs(&chat).unwrap()[0].state == "finished"
    });
}
