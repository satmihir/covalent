//! Interpret an owner's chat answer, then use the same atomic delivery as the buttons.
use super::*;
use crate::coding::Coding;

fn target<'a>(jobs: &'a [Job], session: Option<&str>) -> Result<&'a Job, String> {
    let mut candidates: Vec<&Job> = jobs
        .iter()
        .filter(|j| {
            matches!(j.state.as_str(), "working" | "waiting")
                && j.question.as_ref().is_some_and(|q| q.state == "open")
        })
        .collect();
    if let Some(which) = session {
        if candidates.iter().any(|j| j.session_id == which) {
            candidates.retain(|j| j.session_id == which);
        } else {
            candidates.retain(|j| j.name == which || format!("{}/{}", j.repo, j.name) == which);
        }
    }
    match candidates.as_slice() {
        [job] => Ok(job),
        [] => Err(match session {
            Some(_) => "That session has no open question in this chat. Check the session and ask the owner what they mean.".into(),
            None => "No job has an open question in this chat. Continue the conversation normally.".into(),
        }),
        _ => Err(format!("More than one job has an open question: {}. Ask which job the owner means and provide its session ID.", candidates.iter().map(|j| format!("{} (session {}, ID {})", j.title, j.name, j.session_id)).collect::<Vec<_>>().join(", "))),
    }
}

fn prepare(jobs: &[Job], args: &Value) -> Result<(String, Value, String), String> {
    let object = args
        .as_object()
        .ok_or("Provide an answer and, if needed, a session.")?;
    if object.keys().any(|k| k != "answer" && k != "session") {
        return Err("Provide only an answer and an optional session.".into());
    }
    let answer = object
        .get("answer")
        .and_then(Value::as_str)
        .ok_or("Provide the owner's nonempty answer.")?;
    if answer.len() > CHAT_MESSAGE_LIMIT {
        return Err(TEXT_TOO_LONG.into());
    }
    let raw_answer = answer;
    let answer = raw_answer.trim();
    if answer.is_empty() {
        return Err("Provide the owner's nonempty answer.".into());
    }
    let session = match object.get("session") {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        _ => return Err("Provide a session ID or name, or omit session.".into()),
    };
    let job = target(jobs, session)?;
    let q = job.question.as_ref().expect("target has an open question");
    // Prefer a literal label, even if that label itself looks like a number.
    let index = q
        .options
        .iter()
        .position(|o| o.label.to_lowercase() == answer.to_lowercase())
        .or_else(|| {
            answer
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .filter(|n| *n < q.options.len())
        });
    let body = match index {
        Some(n) => json!({"question_id": q.id, "option": n}),
        None => json!({"question_id": q.id, "text": raw_answer}),
    };
    let selected = index
        .map(|n| q.options[n].label.clone())
        .unwrap_or_else(|| raw_answer.to_owned());
    Ok((job.id.clone(), body, selected))
}

impl Chats {
    /// Stop a waiting card with the same serialization and side effects as its button.
    /// Coding::stop resolves names, IDs, permissions and working sessions as usual.
    pub(super) fn stop_session_from_chat(
        self: &Arc<Self>,
        coding: &Coding,
        call: &HostToolCall,
    ) -> HostToolOutcome {
        let _delivery = self.delivery.lock().unwrap();
        let which = call
            .arguments
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or("");
        let session = match coding.stop_target_id(which) {
            Ok(id) => id,
            Err(message) => {
                return HostToolOutcome {
                    ok: false,
                    message,
                    data: Value::Null,
                }
            }
        };
        let runs = match self.store.lock().unwrap().working_job_runs() {
            Ok(runs) => runs,
            Err(error) => {
                return HostToolOutcome {
                    ok: false,
                    message: format!("Could not record the stop: {error}"),
                    data: Value::Null,
                }
            }
        };
        let runs: Vec<_> = runs
            .into_iter()
            .map(|w| w.begun.run)
            .filter(|r| r.session.session_id == session)
            .collect();
        for run in &runs {
            if let Err(error) = self.store.lock().unwrap().stopped_steers(&run.run_id, true) {
                return HostToolOutcome {
                    ok: false,
                    message: format!("Could not record the stop: {error}"),
                    data: Value::Null,
                };
            }
        }
        let (mut outcome, _) = crate::tools::answer(coding, call);
        if !outcome.ok {
            for run in &runs {
                let _ = self
                    .store
                    .lock()
                    .unwrap()
                    .stopped_steers(&run.run_id, false);
            }
            return outcome;
        }
        if outcome.data["note"] != "it was not working" {
            return outcome;
        }
        let Some(session) = outcome.data["session_id"].as_str() else {
            return outcome;
        };
        let result = (|| -> rusqlite::Result<Vec<Job>> {
            let store = self.store.lock().unwrap();
            let ids = {
                let mut query = store
                    .conn
                    .prepare("SELECT id FROM jobs WHERE session_id = ?1 AND state = 'waiting'")?;
                let rows = query.query_map([session], |row| row.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut stopped = Vec::new();
            for id in ids {
                if let Some(job) = store.stop_waiting_job(&id, now_ms())? {
                    self.show_jobs(Ok(vec![job.clone()]));
                    stopped.push(job);
                }
            }
            Ok(stopped)
        })();
        match result {
            Ok(stopped) if !stopped.is_empty() => {
                if let Some(data) = outcome.data.as_object_mut() {
                    data.insert("state".into(), json!("stopped"));
                    data.remove("note");
                }
                outcome.message = "The coding session was stopped.".into();
                for job in stopped {
                    let chats = self.clone();
                    std::thread::spawn(move || chats.check_job(&job.id, &job.session_id));
                }
            }
            Ok(_) => {}
            Err(error) => {
                return HostToolOutcome {
                    ok: false,
                    message: format!("Could not stop the job: {error}"),
                    data: Value::Null,
                }
            }
        }
        outcome
    }

    pub(super) fn answer_from_chat(
        self: &Arc<Self>,
        chat_id: &str,
        coding: &Coding,
        args: &Value,
    ) -> HostToolOutcome {
        let result = (|| -> Result<Value, String> {
            coding.require_session_mutations()?;
            let jobs = self.store.lock().unwrap().reached_jobs(chat_id);
            let jobs = jobs.map_err(|e| e.to_string())?;
            let (id, body, answer) = prepare(&jobs, args)?;
            // The card may be in another chat that this one gave more to do.
            let card = jobs.iter().find(|job| job.id == id);
            let card = card.map_or(chat_id, |job| &job.chat_id);
            let job = self.answer_job(card, &id, body).map_err(|e| e.message)?;
            Ok(json!({"answer": answer, "job": job.id, "session": job.name}))
        })();
        match result {
            Ok(data) => HostToolOutcome {
                ok: true,
                message: "The answer was passed to the coding session.".into(),
                data,
            },
            Err(message) => HostToolOutcome {
                ok: false,
                message,
                data: Value::Null,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coding::tests::{coding, isolated};

    fn job(id: &str, name: &str, title: &str) -> Job {
        serde_json::from_value(json!({
            "id": id, "chat_id":"chat", "session_id":id, "backend":"re:agent", "name":name,
            "repo":"me/repo", "title":title, "state":"waiting", "has_reply":false,
            "started_at_ms":0, "charts":[], "items":[],
            "question":{"id":format!("q-{id}"), "text":"Which?", "state":"open", "asked_at_ms":0,
                "options":[{"label":"First","cost":null},{"label":"Second","cost":null}]}
        }))
        .unwrap()
    }

    #[test]
    fn choices_targeting_and_refusals() {
        let jobs = vec![
            job("id-a", "alpha", "First job"),
            job("id-b", "beta", "Second job"),
        ];
        let err = prepare(&jobs, &json!({"answer":"1"})).unwrap_err();
        for text in ["First job", "alpha", "Second job", "beta"] {
            assert!(err.contains(text), "{err}");
        }
        assert!(prepare(&[], &json!({"answer":"1"}))
            .unwrap_err()
            .contains("No job"));
        assert!(prepare(&jobs, &json!({"answer":"1", "session":"other"}))
            .unwrap_err()
            .contains("no open question"));
        for bad in [
            json!({}),
            json!({"answer":"  "}),
            json!({"answer":"yes", "session":null}),
            json!({"answer":"yes", "extra":true}),
        ] {
            assert!(prepare(&jobs, &bad).is_err());
        }
        for (session, answer, expected, label) in [
            ("alpha", "2", 1, "Second"),
            ("me/repo/beta", "sEcOnD", 1, "Second"),
            ("id-a", "first", 0, "First"),
        ] {
            let (_, body, selected) =
                prepare(&jobs, &json!({"answer":answer,"session":session})).unwrap();
            assert_eq!(body["option"], expected);
            assert_eq!(selected, label);
        }
        let (_, body, selected) =
            prepare(&jobs, &json!({"answer":"3", "session":"alpha"})).unwrap();
        assert_eq!(body["text"], "3");
        assert_eq!(selected, "3");
        let long = format!(" {} ", "long answer ".repeat(1000));
        let (_, body, selected) =
            prepare(&jobs, &json!({"answer":long,"session":"alpha"})).unwrap();
        assert_eq!(body["text"], long);
        assert_eq!(selected, long);
        assert_eq!(
            prepare(
                &jobs,
                &json!({"answer":"x".repeat(CHAT_MESSAGE_LIMIT + 1),"session":"alpha"})
            )
            .unwrap_err(),
            TEXT_TOO_LONG
        );
        let mut second = job("id-c", "alpha", "Another job");
        second.repo = "other/repo".into();
        assert!(target(&[jobs[0].clone(), second], Some("alpha"))
            .unwrap_err()
            .contains("More than one"));
    }

    #[test]
    fn session_stop_withdraws_waiting_questions_for_both_backends() {
        let Some(root) = isolated(
            "chats::job_answer::tests::session_stop_withdraws_waiting_questions_for_both_backends",
        ) else {
            return;
        };
        let coding = coding(&root).for_chat(ChatToolSchema::Native);
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            images: false,
            mcp_servers: vec![],
            google: None,
        };
        let chats = Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch,
            coding.clone(),
        );
        let chat = chats.create(None, None).unwrap().id;
        for (name, claude) in [("waiting-reagent", false), ("waiting-claude", true)] {
            let (_, begun) = if claude {
                coding
                    .start_claude(
                        ("me/proj", name, "Please work", ""),
                        "",
                        "",
                        &Default::default(),
                    )
                    .unwrap()
            } else {
                coding
                    .start("me/proj", name, "Please work", "gpt-6.1-sol", "high")
                    .unwrap()
            };
            let job = chats
                .store
                .lock()
                .unwrap()
                .begin_job(&chat, &begun, now_ms())
                .unwrap();
            let report = crate::jobs::report(
                "job_ask",
                &json!({"question":"Which?", "options":[{"label":"First"},{"label":"Second"}]}),
            )
            .unwrap();
            chats
                .store
                .lock()
                .unwrap()
                .job_report(&begun.run.session.instance_id, &report)
                .unwrap();
            let end = coding.ended(&begun).expect("finished turn");
            let waiting = chats
                .store
                .lock()
                .unwrap()
                .end_job_run(&chat, &begun.run, Some(&end), now_ms())
                .unwrap()
                .unwrap();
            assert_eq!(waiting.state, "waiting");
            let question = waiting.question.unwrap();
            let before = coding.read(name, None).unwrap()["history"].clone();
            let call = HostToolCall {
                name: "session_stop".into(),
                arguments: json!({"session":name}),
                cancelled: Default::default(),
            };
            let result = chats.stop_session_from_chat(&coding, &call);
            assert!(result.ok, "{}", result.message);
            assert_eq!(result.data["state"], "stopped");
            let stopped = chats
                .jobs(&chat)
                .unwrap()
                .into_iter()
                .find(|j| j.id == job.id)
                .unwrap();
            assert_eq!(stopped.state, "stopped");
            assert_eq!(stopped.question.unwrap().state, "withdrawn");
            let failure = chats
                .answer_job(
                    &chat,
                    &job.id,
                    json!({"question_id":question.id,"option":0}),
                )
                .unwrap_err();
            assert_eq!(failure.status, 409);
            assert_eq!(failure.code, "not_open");
            assert_eq!(coding.read(name, None).unwrap()["history"], before);
            let repeated = chats.stop_session_from_chat(&coding, &call);
            assert!(repeated.ok);
            assert_eq!(repeated.data["note"], "it was not working");
        }
    }

    #[test]
    fn chat_tool_delivers_a_long_written_answer() {
        let Some(root) =
            isolated("chats::job_answer::tests::chat_tool_delivers_a_long_written_answer")
        else {
            return;
        };
        let coding = coding(&root).for_chat(ChatToolSchema::Native);
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            images: false,
            mcp_servers: vec![],
            google: None,
        };
        let chats = Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch,
            coding.clone(),
        );
        let chat = chats.create(None, None).unwrap().id;
        let (_, begun) = coding
            .start(
                "me/proj",
                "chat-long-answer",
                "HOLD_ME",
                "gpt-6.1-sol",
                "high",
            )
            .unwrap();
        let seat = begun.run.session.instance_id.clone();
        let session = begun.run.session.session_id.clone();
        chats.watch(&chat, begun);
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        chats.store.lock().unwrap().job_report(&seat, &ask).unwrap();
        let written = format!("FOLLOW_UP {} end", "x".repeat(100_000));
        let outcome = chats.answer_from_chat(&chat, &coding, &json!({"answer":written}));
        assert!(outcome.ok, "{}", outcome.message);
        assert_eq!(outcome.data["answer"], written);
        std::fs::write(root.join("release-held-model"), "").unwrap();
        let path = reagent::checkpoint::directory(&session)
            .unwrap()
            .join("checkpoint.json");
        crate::coding::tests::eventually("the chat answer to reach the session", || {
            std::fs::read_to_string(&path).is_ok_and(|s| s.contains(&written))
        });
    }

    #[test]
    fn unknown_saved_schema_cannot_answer() {
        let Some(root) = isolated("chats::job_answer::tests::unknown_saved_schema_cannot_answer")
        else {
            return;
        };
        let coding = coding(&root);
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            images: false,
            mcp_servers: vec![],
            google: None,
        };
        let chats = Chats::with_coding(
            Store::open(&root.join("covalent.db")).unwrap(),
            launch,
            coding.clone(),
        );
        let chat = chats.create(None, None).unwrap().id;
        let refused = chats.answer_from_chat(
            &chat,
            &coding.for_chat(ChatToolSchema::Unknown),
            &json!({"answer":"1"}),
        );
        assert!(!refused.ok);
        assert!(refused.message.contains("could not verify"));
    }
}
