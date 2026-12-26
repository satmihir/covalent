//! Answering and durable delivery of words to a job's coding session.
use super::*;
use crate::coding::{BACKEND, CLAUDE_CODE, NOTE};
use reagent::session_api::SessionRef;

impl Chats {
    pub fn message_job(
        self: &Arc<Self>,
        chat: &str,
        id: &str,
        body: Value,
    ) -> Result<Job, Failure> {
        let bad = || {
            Failure::new(
                400,
                "invalid_argument",
                "Please provide a request ID and a message.",
            )
        };
        let object = body.as_object().ok_or_else(bad)?;
        if object
            .keys()
            .any(|k| !["request_id", "text"].contains(&k.as_str()))
        {
            return Err(bad());
        }
        let request = object
            .get("request_id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty() && s.len() <= 256)
            .ok_or_else(bad)?;
        let text = object
            .get("text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(bad)?;
        if text.len() > CHAT_MESSAGE_LIMIT {
            return Err(Failure::new(413, "payload_too_large", TEXT_TOO_LONG));
        }
        let request = format!("message-{request}");
        let _delivery = self.delivery.lock().unwrap();
        let recovering = {
            let store = self.store.lock().unwrap();
            store
                .job(id)?
                .filter(|job| job.chat_id == chat)
                .ok_or_else(|| Failure::new(404, "not_found", "That job could not be found."))?;
            if let Some((source, prior, target)) = store.message_request(&request)? {
                if source != id || prior != text {
                    return Err(Failure::new(
                        409,
                        "conflict",
                        "That request ID was already used for another message.",
                    ));
                }
                if let Some(target) = target {
                    return store.job(&target)?.ok_or_else(|| {
                        Failure::new(404, "not_found", "That job could not be found.")
                    });
                }
                true
            } else {
                store.queue_message(&request, chat, id, text, now_ms())?;
                false
            }
        };
        if let Err(error) = self.deliver_locked(&request, recovering) {
            self.store.lock().unwrap().discard_message(&request)?;
            eprintln!("covalent: message delivery: {error}");
            return Err(Failure::new(
                503,
                "unreachable",
                "The coding session could not be reached. Please try again.",
            ));
        }
        let store = self.store.lock().unwrap();
        let target = store
            .message_request(&request)?
            .and_then(|(_, _, target)| target)
            .ok_or_else(|| {
                Failure::new(
                    503,
                    "unreachable",
                    "The coding session could not be reached. Please try again.",
                )
            })?;
        store
            .job(&target)?
            .ok_or_else(|| Failure::new(404, "not_found", "That job could not be found."))
    }

    pub fn answer_job(self: &Arc<Self>, chat: &str, id: &str, body: Value) -> Result<Job, Failure> {
        let bad = || {
            Failure::new(
                400,
                "invalid_argument",
                "Choose an option or write an answer.",
            )
        };
        let object = body.as_object().ok_or_else(bad)?;
        if object
            .keys()
            .any(|k| !["question_id", "option", "text"].contains(&k.as_str()))
        {
            return Err(bad());
        }
        let question_id = object
            .get("question_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(bad)?;
        let option = object.get("option");
        let text = object.get("text");
        if option.is_some() == text.is_some() {
            return Err(bad());
        }
        let chosen_text = match text {
            Some(v) => {
                let text = v
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(bad)?;
                if text.len() > CHAT_MESSAGE_LIMIT {
                    return Err(Failure::new(413, "payload_too_large", TEXT_TOO_LONG));
                }
                Some(text.to_owned())
            }
            None => None,
        };
        let index = match option {
            Some(v) => Some(
                v.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(bad)?,
            ),
            None => None,
        };
        let request = format!("answer-{question_id}");
        let _delivery = self.delivery.lock().unwrap();
        {
            let store = self.store.lock().unwrap();
            let job = store
                .job(id)?
                .filter(|j| j.chat_id == chat)
                .ok_or_else(|| Failure::new(404, "not_found", "That job could not be found."))?;
            let question = match job.question.as_ref().filter(|q| q.id == question_id) {
                Some(question) => question,
                None if store.knows_job_question(id, question_id)? => {
                    return Err(Failure::new(
                        409,
                        "not_open",
                        "This question is no longer open.",
                    ));
                }
                None => {
                    return Err(Failure::new(
                        404,
                        "not_found",
                        "That question could not be found.",
                    ))
                }
            };
            if question.state != "open" {
                return Err(Failure::new(
                    409,
                    "not_open",
                    "This question is no longer open.",
                ));
            }
            let answer = if let Some(index) = index {
                question.options.get(index).ok_or_else(bad)?.label.clone()
            } else {
                chosen_text.unwrap()
            };
            if !store.answer_question(id, question_id, &answer, now_ms())? {
                return Err(Failure::new(
                    409,
                    "not_open",
                    "This question is no longer open.",
                ));
            }
            self.show_jobs(store.job(id).map(Vec::from_iter));
        }
        if let Err(error) = self.deliver_locked(&request, false) {
            let store = self.store.lock().unwrap();
            store.reopen_question(id, question_id)?;
            self.show_jobs(store.job(id).map(Vec::from_iter));
            eprintln!("covalent: answer delivery: {error}");
            return Err(Failure::new(
                503,
                "unreachable",
                "The coding session could not be reached. Please try again.",
            ));
        }
        self.store
            .lock()
            .unwrap()
            .job(id)?
            .ok_or_else(|| Failure::new(404, "not_found", "That job could not be found."))
    }

    /// Make an indeterminate pending delivery answerable/retryable again.
    pub(super) fn release_uncertain(&self, request_id: &str) -> Result<(), String> {
        let store = self.store.lock().unwrap();
        let job = store
            .abandon_uncertain(request_id)
            .map_err(|e| e.to_string())?;
        self.show_jobs(Ok(Vec::from_iter(job)));
        Ok(())
    }

    /// Deliver a pending row once, without holding the store during reactor operations.
    pub(super) fn deliver(
        self: &Arc<Self>,
        request_id: &str,
        recovering: bool,
    ) -> Result<(), String> {
        let _delivery = self.delivery.lock().unwrap();
        self.deliver_locked(request_id, recovering)
    }

    fn deliver_locked(self: &Arc<Self>, request_id: &str, recovering: bool) -> Result<(), String> {
        let (row, job, run, steer_active) = {
            let store = self.store.lock().unwrap();
            let Some(row) = store
                .pending_delivery(request_id)
                .map_err(|e| e.to_string())?
            else {
                return if store
                    .delivery_was_sent(request_id)
                    .map_err(|e| e.to_string())?
                {
                    Ok(())
                } else {
                    Err("The job stopped before the answer could be delivered.".into())
                };
            };
            let job = store
                .job(&row.job_id)
                .map_err(|e| e.to_string())?
                .ok_or("The job no longer exists")?;
            let working = store.working_job_runs().map_err(|e| e.to_string())?;
            let steer_active = row.steer_run.as_ref().is_some_and(|id| {
                working.iter().any(|w| {
                    w.chat_id == row.chat_id
                        && w.begun.run.session.instance_id == row.seat
                        && &w.begun.run.run_id == id
                })
            });
            let run = working
                .into_iter()
                .find(|w| w.chat_id == row.chat_id && w.begun.run.session.instance_id == row.seat)
                .map(|w| w.begun.run);
            (row, job, run, steer_active)
        };
        // The owner's own words are the job's next step; an answer goes on with the one it is in.
        let asked = if row.message {
            let store = self.store.lock().unwrap();
            let message = store.message_request(&row.request_id);
            let message = message.map_err(|e| e.to_string())?;
            message.map_or_else(|| job.title.clone(), |(_, text, _)| text)
        } else {
            job.title.clone()
        };
        let reactor = match self.coding.reactor() {
            Ok(reactor) => reactor,
            Err(error) => {
                if recovering && !steer_active {
                    self.release_uncertain(&row.request_id)?;
                }
                return Err(error);
            }
        };
        let wire = row.wire_text();
        if !recovering {
            // A queued run need not have started when the row was inserted. A
            // saved attributed input observed here, before any dispatch, is safe.
            if let Some(anchor) =
                super::delivery_history::visible_run(&reactor, &row, &job.session_id)
            {
                self.store
                    .lock()
                    .unwrap()
                    .note_prior_run(&row.request_id, &anchor)
                    .map_err(|e| e.to_string())?;
            }
        }
        if recovering {
            let found = match super::delivery_history::search(&reactor, &row, &job.session_id) {
                super::delivery_history::Search::Found(entry) => Some(entry),
                super::delivery_history::Search::Absent
                    if !steer_active && row.retry_key.is_none() =>
                {
                    None
                }
                super::delivery_history::Search::Absent
                | super::delivery_history::Search::Uncertain
                    if steer_active =>
                {
                    return Err(
                        "The previous steering admission is being checked before retrying.".into(),
                    );
                }
                super::delivery_history::Search::Absent
                | super::delivery_history::Search::Uncertain => {
                    self.release_uncertain(&row.request_id)?;
                    return Err(
                        "Covalent could not confirm delivery; please answer or send again.".into(),
                    );
                }
            };
            if let Some(entry) = found {
                let recorded_run = entry.run.as_ref().or_else(|| match &entry.content {
                    EntryContent::User {
                        attribution: Some(attribution),
                        ..
                    } => Some(&attribution.target),
                    _ => None,
                });
                let target = if row.message {
                    if let Some(run) = recorded_run {
                        let mut target = self
                            .store
                            .lock()
                            .unwrap()
                            .job_for_run(&row.chat_id, &run.run_id)
                            .map_err(|e| e.to_string())?;
                        if target.is_none() {
                            // The process accepted the turn just before Covalent stopped,
                            // before watch recorded it. Reattach that exact run.
                            self.watch(
                                &row.chat_id,
                                Begun {
                                    name: job.name.clone(),
                                    backend: if job.backend == CLAUDE_CODE {
                                        CLAUDE_CODE
                                    } else {
                                        BACKEND
                                    },
                                    repo: job.repo.clone(),
                                    title: asked.clone(),
                                    run: RunRef {
                                        session: SessionRef {
                                            session_id: job.session_id.clone(),
                                            instance_id: row.seat.clone(),
                                        },
                                        run_id: run.run_id.clone(),
                                    },
                                },
                            );
                            target = self
                                .store
                                .lock()
                                .unwrap()
                                .job_for_run(&row.chat_id, &run.run_id)
                                .map_err(|e| e.to_string())?;
                        }
                        target
                    } else if job.state == "working" || job.state == "waiting" {
                        Some(job.clone())
                    } else {
                        return Err(
                            "The session could not identify which turn received the message."
                                .into(),
                        );
                    }
                } else {
                    None
                };
                if row.message && target.is_none() {
                    return Err("The coding turn could not be recorded.".into());
                }
                self.delivery_marked(&row.request_id, target.as_ref().map(|j| j.id.as_str()))?;
                return Ok(());
            }
            if row.steer_run.is_some() {
                self.store
                    .lock()
                    .unwrap()
                    .clear_steer(&row.request_id)
                    .map_err(|e| e.to_string())?;
            }
        }
        if let Some(run) = run {
            self.store
                .lock()
                .unwrap()
                .steer_intent(&row.request_id, &run.run_id)
                .map_err(|e| e.to_string())?;
            if self.coding.steer(&run, &wire)?.is_some() {
                let target = if row.message {
                    self.store
                        .lock()
                        .unwrap()
                        .job_for_run(&row.chat_id, &run.run_id)
                        .map_err(|e| e.to_string())?
                } else {
                    None
                };
                self.delivery_marked(&row.request_id, target.as_ref().map(|j| j.id.as_str()))?;
                return Ok(());
            }
            self.store
                .lock()
                .unwrap()
                .clear_steer(&row.request_id)
                .map_err(|e| e.to_string())?;
        }
        {
            let store = self.store.lock().unwrap();
            if store
                .pending_delivery(request_id)
                .map_err(|e| e.to_string())?
                .is_none()
            {
                return Err("The job ended before the answer could be delivered.".into());
            }
        }
        let run_id = reactor
            .send_once(&row.seat, &row.request_id, &wire, Some(NOTE))
            .map_err(|e| e.message)?;
        let begun = Begun {
            name: job.name,
            backend: if job.backend == CLAUDE_CODE {
                CLAUDE_CODE
            } else {
                BACKEND
            },
            repo: job.repo,
            title: asked,
            run: RunRef {
                session: SessionRef {
                    session_id: job.session_id,
                    instance_id: row.seat,
                },
                run_id,
            },
        };
        let run_id = begun.run.run_id.clone();
        self.watch(&row.chat_id, begun);
        let target = if row.message {
            self.store
                .lock()
                .unwrap()
                .job_for_run(&row.chat_id, &run_id)
                .map_err(|e| e.to_string())?
        } else {
            None
        };
        if row.message && target.is_none() {
            return Err("The coding turn could not be recorded.".into());
        }
        self.delivery_marked(&row.request_id, target.as_ref().map(|j| j.id.as_str()))?;
        Ok(())
    }

    pub(super) fn delivery_marked(
        &self,
        request_id: &str,
        target: Option<&str>,
    ) -> Result<(), String> {
        let store = self.store.lock().unwrap();
        let job = store
            .delivery_sent(request_id, target, now_ms())
            .map_err(|e| e.to_string())?;
        self.show_jobs(Ok(Vec::from_iter(job.clone())));
        drop(store);
        if let (Some(job), Some(chats)) = (job, self.me.upgrade()) {
            std::thread::spawn(move || chats.check_job(&job.id, &job.session_id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coding::tests::{coding, coding_idle, eventually, isolated};

    #[test]
    fn claude_receives_long_messages_and_answers_and_recovers_without_duplicates() {
        let Some(root) = isolated("chats::answer::tests::claude_receives_long_messages_and_answers_and_recovers_without_duplicates") else { return };
        let coding = coding_idle(&root, Duration::from_secs(60));
        let script = root.join("claude");
        let original = std::fs::read_to_string(&script).unwrap();
        let instrumented = original.replace(
            "while IFS= read -r line; do",
            "while IFS= read -r line; do\n  printf '%s\\n' \"$line\" >> \"$root/claude-input\"",
        );
        assert_ne!(instrumented, original);
        std::fs::write(&script, instrumented).unwrap();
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
            .start_claude(
                ("me/proj", "long-claude", "HOLD_ME", ""),
                "",
                "",
                &Default::default(),
            )
            .unwrap();
        let seat = begun.run.session.instance_id.clone();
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
            .job_report(&seat, &ask)
            .unwrap()
            .remove(0);
        let question = job.question.unwrap().id;
        let message = format!("{} end-claude-message", "m".repeat(2_096_000));
        chats
            .message_job(
                &chat,
                &job.id,
                json!({"request_id":"long-claude", "text":message}),
            )
            .unwrap();
        eventually("Claude to receive the entire steer", || {
            std::fs::read_to_string(root.join("claude-input")).is_ok_and(|s| s.contains(&message))
        });
        eventually("Claude to wait on its question", || {
            chats
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "waiting")
        });
        let answer = format!("{} end-claude-answer", "a".repeat(2_096_000));
        chats
            .answer_job(
                &chat,
                &job.id,
                json!({"question_id":question,"text":answer}),
            )
            .unwrap();
        eventually("Claude to receive the entire answer", || {
            std::fs::read_to_string(root.join("claude-input")).is_ok_and(|s| s.contains(&answer))
        });
        eventually("Claude's answer turn to end", || {
            chats
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "finished")
        });
        let answer_id = format!("answer-{question}");
        {
            let store = chats.store.lock().unwrap();
            store.conn.execute("UPDATE job_outbox SET state='pending', steer_run=NULL WHERE request_id IN (?1, ?2)", rusqlite::params!["message-long-claude", answer_id]).unwrap();
        }
        chats.deliver("message-long-claude", true).unwrap();
        chats.deliver(&answer_id, true).unwrap();
        let input = std::fs::read_to_string(root.join("claude-input")).unwrap();
        assert_eq!(input.matches(&message).count(), 1);
        assert_eq!(input.matches(&answer).count(), 1);
        let rows = chats.store.lock().unwrap().history(&job.id).unwrap();
        assert!(rows
            .iter()
            .filter(|r| r.kind == "message" || r.kind == "answered")
            .all(|r| r.text.len() < 2000));
    }

    #[test]
    fn replaced_questions_remain_known_to_their_job_after_upgrade_and_restart() {
        use crate::coding::BACKEND;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("covalent.db");
        let mut store = Store::open(&path).unwrap();
        store.create_chat("chat", "model", "low", None, 1).unwrap();
        let begun = |seat: &str| Begun {
            name: seat.into(),
            backend: BACKEND,
            repo: "me/proj".into(),
            title: "Work".into(),
            run: RunRef {
                session: SessionRef {
                    session_id: seat.into(),
                    instance_id: seat.into(),
                },
                run_id: seat.into(),
            },
        };
        let job = store.begin_job("chat", &begun("one"), 1).unwrap();
        let other = store.begin_job("chat", &begun("two"), 1).unwrap();
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Choose?","options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        let old = store.job_report("one", &ask).unwrap()[0]
            .question
            .as_ref()
            .unwrap()
            .id
            .clone();
        // Simulate a database last opened before question IDs were recorded.
        store.conn.execute("DROP TABLE job_questions", []).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let next = store.job_report("one", &ask).unwrap()[0]
            .question
            .as_ref()
            .unwrap()
            .id
            .clone();
        assert!(store.answer_question(&job.id, &next, "A", 2).unwrap());
        let newest = store.job_report("one", &ask).unwrap()[0]
            .question
            .as_ref()
            .unwrap()
            .id
            .clone();
        drop(store);
        let store = Store::open(&path).unwrap();
        let launch = Launch {
            model: None,
            effort: None,
            title_model: None,
            title_effort: None,
            scripted: None,
            data: root.path().into(),
            images: false,
            mcp_servers: vec![],
            google: None,
        };
        let chats = Chats::new(store, launch);
        for id in [&old, &next] {
            let e = chats
                .answer_job("chat", &job.id, json!({"question_id":id,"option":0}))
                .unwrap_err();
            assert_eq!((e.status, e.code.as_str()), (409, "not_open"));
        }
        for (target, id) in [
            (&job.id, "unknown"),
            (&other.id, old.as_str()),
            (&other.id, newest.as_str()),
        ] {
            let e = chats
                .answer_job("chat", target, json!({"question_id":id,"option":0}))
                .unwrap_err();
            assert_eq!((e.status, e.code.as_str()), (404, "not_found"));
        }
        let current = chats
            .store
            .lock()
            .unwrap()
            .job(&job.id)
            .unwrap()
            .unwrap()
            .question
            .unwrap();
        assert_eq!((current.id, current.state.as_str()), (newest, "open"));
    }

    #[test]
    fn recovery_does_not_confuse_identical_answers_to_different_questions() {
        let Some(root) = isolated("chats::answer::tests::recovery_does_not_confuse_identical_answers_to_different_questions") else { return };
        let coding = coding(&root);
        let open = || {
            Chats::with_coding(
                Store::open(&root.join("covalent.db")).unwrap(),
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
                },
                coding.clone(),
            )
        };
        let chats = open();
        let chat = chats.create(None, None).unwrap().id;
        let (_, begun) = coding
            .start("me/proj", "repeat-answer", "HOLD_ME", "gpt-6.1-sol", "high")
            .unwrap();
        let seat = begun.run.session.instance_id.clone();
        chats.watch(&chat, begun);
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Which way?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        let job = chats
            .store
            .lock()
            .unwrap()
            .job_report(&seat, &ask)
            .unwrap()
            .remove(0);
        let first = job.question.unwrap();
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the first question to wait", || {
            chats
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "waiting")
        });
        chats
            .answer_job(&chat, &job.id, json!({"question_id":first.id, "option":0}))
            .unwrap();
        eventually("the first answer to finish", || {
            chats
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "finished")
        });
        let first_id = format!("answer-{}", first.id);
        let first_payload: String = chats
            .store
            .lock()
            .unwrap()
            .conn
            .query_row(
                "SELECT text FROM job_outbox WHERE request_id = ?1",
                [&first_id],
                |r| r.get(0),
            )
            .unwrap();

        std::fs::remove_file(root.join("release-held-model")).unwrap();
        let (_, begun) = coding
            .send("repeat-answer", "HOLD_ME", "ask again")
            .unwrap();
        chats.watch(&chat, begun);
        let second_job = chats
            .store
            .lock()
            .unwrap()
            .job_report(&seat, &ask)
            .unwrap()
            .remove(0);
        let second = second_job.question.unwrap();
        assert_ne!(first.id, second.id);
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the second question to wait", || {
            chats
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == second_job.id && j.state == "waiting")
        });
        let second_id = format!("answer-{}", second.id);
        {
            let store = chats.store.lock().unwrap();
            assert!(store
                .answer_question(&second_job.id, &second.id, "A", now_ms())
                .unwrap());
            let second_payload = store.pending_delivery(&second_id).unwrap().unwrap().text;
            assert_ne!(second_payload, first_payload);
            assert_eq!(
                second_payload.split_once("\n\n").unwrap().1,
                first_payload.split_once("\n\n").unwrap().1
            );
        }
        drop(chats);
        let recovered = open();
        recovered.follow_jobs().unwrap();
        eventually("the second answer to be delivered", || {
            recovered
                .store
                .lock()
                .unwrap()
                .delivery_was_sent(&second_id)
                .unwrap()
        });
        eventually("the recovered answer to finish", || {
            recovered
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == second_job.id && j.state == "finished")
        });
        let history = coding.read("repeat-answer", None).unwrap()["history"].to_string();
        assert_eq!(history.matches("Answer: A").count(), 2, "{history}");
        assert_eq!(
            history
                .matches(&format!("Question reference: {first_id}"))
                .count(),
            1,
            "{history}"
        );
        assert_eq!(
            history
                .matches(&format!("Question reference: {second_id}"))
                .count(),
            1,
            "{history}"
        );
    }

    #[test]
    fn owner_stop_does_not_resend_a_queued_steer() {
        let Some(root) =
            isolated("chats::answer::tests::owner_stop_does_not_resend_a_queued_steer")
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
        let (_, begun) = coding
            .start("me/proj", "stop-steer", "HOLD_ME", "gpt-6.1-sol", "high")
            .unwrap();
        let run = begun.run.clone();
        chats.watch(&chat, begun);
        let job = chats.jobs(&chat).unwrap().remove(0);
        {
            let store = chats.store.lock().unwrap();
            store
                .queue_message(
                    "message-stop",
                    &chat,
                    &job.id,
                    "FOLLOW_UP should never run",
                    now_ms(),
                )
                .unwrap();
            store.steer_intent("message-stop", &run.run_id).unwrap();
            store
                .delivery_sent("message-stop", Some(&job.id), now_ms())
                .unwrap();
        }
        chats.stop_job(&chat, &job.id).unwrap();
        eventually("the job to stop", || {
            chats.jobs(&chat).unwrap()[0].state == "stopped"
        });
        let rows = chats
            .store
            .lock()
            .unwrap()
            .steered_in(&chat, &run.run_id)
            .unwrap();
        assert!(rows.is_empty());
        let history = coding.read("stop-steer", None).unwrap()["history"].to_string();
        assert!(!history.contains("FOLLOW_UP should never run"));
    }

    #[test]
    fn steers_not_read_by_the_ending_turn_are_sent_once_in_same_job() {
        let Some(root) = isolated(
            "chats::answer::tests::steers_not_read_by_the_ending_turn_are_sent_once_in_same_job",
        ) else {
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
        let (_, begun) = coding
            .start("me/proj", "lost-steer", "HOLD_ME", "gpt-6.1-sol", "high")
            .unwrap();
        let run = begun.run.clone();
        chats.watch(&chat, begun);
        let job = chats.jobs(&chat).unwrap().remove(0);
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Pick one?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        let q = chats
            .store
            .lock()
            .unwrap()
            .job_report(&run.session.instance_id, &ask)
            .unwrap()[0]
            .question
            .clone()
            .unwrap();
        {
            let store = chats.store.lock().unwrap();
            assert!(store
                .answer_question(&job.id, &q.id, "B", now_ms())
                .unwrap());
            let answer = format!("answer-{}", q.id);
            store.steer_intent(&answer, &run.run_id).unwrap();
            store
                .delivery_sent(&answer, Some(&job.id), now_ms())
                .unwrap();
            store
                .queue_message(
                    "message-test",
                    &chat,
                    &job.id,
                    "FOLLOW_UP never read",
                    now_ms(),
                )
                .unwrap();
            store.steer_intent("message-test", &run.run_id).unwrap();
            store
                .delivery_sent("message-test", Some(&job.id), now_ms())
                .unwrap();
            // This simulates a steer admitted by the session but rejected at its
            // completion gate: it never made either input part of its history.
        }
        std::fs::write(root.join("release-held-model"), "go").unwrap();
        eventually("both missing steers to be heard", || {
            coding.read("lost-steer", None).ok().is_some_and(|v| {
                let s = v["history"].to_string();
                s.contains("Answer: B") && s.contains("FOLLOW_UP never read")
            })
        });
        eventually("the recovered job to finish", || {
            chats
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "finished")
        });
        let history = coding.read("lost-steer", None).unwrap()["history"].to_string();
        assert_eq!(history.matches("Answer: B").count(), 1, "{history}");
        assert_eq!(
            history.matches("FOLLOW_UP never read").count(),
            1,
            "{history}"
        );
        assert_eq!(chats.jobs(&chat).unwrap().len(), 1);
    }

    #[test]
    fn steering_once_and_same_job_after_end() {
        let Some(root) = isolated("chats::answer::tests::steering_once_and_same_job_after_end")
        else {
            return;
        };
        let coding = coding(&root);
        let open = || {
            Chats::with_coding(
                Store::open(&root.join("covalent.db")).unwrap(),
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
                },
                coding.clone(),
            )
        };
        let chats = open();
        let chat = chats.create(None, None).unwrap().id;
        let (_, begun) = coding
            .start("me/proj", "steer-test", "HOLD_ME", "gpt-6.1-sol", "high")
            .unwrap();
        let seat = begun.run.session.instance_id.clone();
        chats.watch(&chat, begun);
        let job = chats.jobs(&chat).unwrap().remove(0);
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Which?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        chats.store.lock().unwrap().job_report(&seat, &ask).unwrap();
        let body = json!({"request_id":"first", "text":"FOLLOW_UP and be careful"});
        let heard = chats.message_job(&chat, &job.id, body.clone()).unwrap();
        assert_eq!(heard.id, job.id);
        assert_eq!(heard.question.unwrap().state, "open");
        assert_eq!(
            chats.message_job(&chat, &job.id, body.clone()).unwrap().id,
            job.id
        );
        assert_eq!(
            chats
                .message_job(
                    &chat,
                    &job.id,
                    json!({"request_id":"first", "text":"Different"})
                )
                .unwrap_err()
                .status,
            409
        );
        std::fs::write(root.join("release-held-model"), "go").unwrap();
        eventually("steering to finish", || {
            chats.jobs(&chat).unwrap()[0].state == "waiting"
        });
        let history = coding.read("steer-test", None).unwrap()["history"].to_string();
        assert_eq!(
            history.matches("FOLLOW_UP and be careful").count(),
            1,
            "{history}"
        );
        let rows = chats.store.lock().unwrap().history(&job.id).unwrap();
        assert_eq!(rows.iter().filter(|row| row.kind == "message").count(), 1);
        drop(chats);
        let chats = open();
        chats.follow_jobs().unwrap();
        assert_eq!(chats.message_job(&chat, &job.id, body).unwrap().id, job.id);
        // Stop the waiting job; steering the ended card goes on with it.
        chats.stop_job(&chat, &job.id).unwrap();
        chats
            .store
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE jobs SET seat = 'missing-seat' WHERE id = ?1",
                [&job.id],
            )
            .unwrap();
        let retry = json!({"request_id":"second", "text":"Do another thing"});
        assert_eq!(
            chats
                .message_job(&chat, &job.id, retry.clone())
                .unwrap_err()
                .status,
            503
        );
        assert!(chats
            .store
            .lock()
            .unwrap()
            .message_request("message-second")
            .unwrap()
            .is_none());
        chats
            .store
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE jobs SET seat = ?2 WHERE id = ?1",
                rusqlite::params![job.id, seat],
            )
            .unwrap();
        let next = chats
            .message_job(
                &chat,
                &job.id,
                json!({"request_id":"second", "text":"Do another thing"}),
            )
            .unwrap();
        assert_eq!(next.id, job.id);
        assert_eq!(next.step.as_deref(), Some("Do another thing"));
        assert_eq!(next.session_id, job.session_id);
        assert_eq!(
            chats
                .message_job(
                    &chat,
                    &job.id,
                    json!({"request_id":"second", "text":"Do another thing"})
                )
                .unwrap()
                .id,
            next.id
        );
        assert_eq!(
            chats.message_job(&chat, &next.id, retry).unwrap().id,
            job.id
        );
        let rows = chats.store.lock().unwrap().history(&next.id).unwrap();
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == "message" && row.text == "Do another thing")
                .count(),
            1
        );
    }

    #[test]
    fn concurrent_answers_and_pending_delivery_survive_restart() {
        let Some(root) = isolated(
            "chats::answer::tests::concurrent_answers_and_pending_delivery_survive_restart",
        ) else {
            return;
        };
        let coding = coding(&root);
        let open = || {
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
            Chats::with_coding(
                Store::open(&root.join("covalent.db")).unwrap(),
                launch,
                coding.clone(),
            )
        };
        let chats = open();
        let chat = chats.create(None, None).unwrap().id;
        let (_, begun) = coding
            .start("me/proj", "answer-test", "HOLD_ME", "gpt-6.1-sol", "high")
            .unwrap();
        let seat = begun.run.session.instance_id.clone();
        chats.watch(&chat, begun);
        let ask = crate::jobs::report(
            "job_ask",
            &json!({"question":"Which way?", "options":[{"label":"A"},{"label":"B"}]}),
        )
        .unwrap();
        let job = chats
            .store
            .lock()
            .unwrap()
            .job_report(&seat, &ask)
            .unwrap()
            .remove(0);
        let q = job.question.unwrap();
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the question to wait", || {
            chats.jobs(&chat).unwrap()[0].state == "waiting"
        });
        for body in [
            json!({"question_id":q.id,"option":-1}),
            json!({"question_id":q.id,"text":"   "}),
            json!({"question_id":q.id,"option":3}),
            json!({"question_id":q.id,"option":0,"text":"A"}),
            json!({"question_id":q.id}),
        ] {
            assert_eq!(
                chats.answer_job(&chat, &job.id, body).unwrap_err().status,
                400
            );
        }
        chats
            .store
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE jobs SET seat = 'missing-seat' WHERE id = ?1",
                [&job.id],
            )
            .unwrap();
        let failure = chats
            .answer_job(&chat, &job.id, json!({"question_id":q.id,"option":0}))
            .unwrap_err();
        assert_eq!(
            (failure.status, failure.code.as_str()),
            (503, "unreachable")
        );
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
            .pending_deliveries()
            .unwrap()
            .is_empty());
        chats
            .store
            .lock()
            .unwrap()
            .conn
            .execute(
                "UPDATE jobs SET seat = ?2 WHERE id = ?1",
                rusqlite::params![job.id, seat],
            )
            .unwrap();
        drop(chats);
        let again = open();
        again.follow_jobs().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (chats, chat, id, q, barrier) = (
                    again.clone(),
                    chat.clone(),
                    job.id.clone(),
                    q.id.clone(),
                    barrier.clone(),
                );
                std::thread::spawn(move || {
                    barrier.wait();
                    chats
                        .answer_job(&chat, &id, json!({"question_id":q,"option":0}))
                        .map(|_| 200)
                        .unwrap_or_else(|e| e.status)
                })
            })
            .collect();
        let statuses: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            statuses.iter().filter(|&&s| s == 200).count(),
            1,
            "{statuses:?}"
        );
        assert_eq!(
            statuses.iter().filter(|&&s| s == 409).count(),
            7,
            "{statuses:?}"
        );
        eventually("the answer's turn to finish", || {
            again.jobs(&chat).unwrap()[0].state == "finished"
        });
        let history = coding.read("answer-test", None).unwrap()["history"].to_string();
        assert_eq!(history.matches("Answer: A").count(), 1, "{history}");

        std::fs::remove_file(root.join("release-held-model")).unwrap();
        let (_, begun) = coding
            .send("answer-test", "HOLD_ME", "another question")
            .unwrap();
        again.watch(&chat, begun);
        let job = again
            .store
            .lock()
            .unwrap()
            .job_report(&seat, &ask)
            .unwrap()
            .remove(0);
        let q = job.question.unwrap();
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the second question to wait", || {
            again
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "waiting")
        });
        assert!(again
            .store
            .lock()
            .unwrap()
            .answer_question(&job.id, &q.id, "B", now_ms())
            .unwrap());
        drop(again);
        let recovered = open();
        recovered.follow_jobs().unwrap();
        eventually("the pending answer to be delivered", || {
            recovered
                .store
                .lock()
                .unwrap()
                .pending_deliveries()
                .unwrap()
                .is_empty()
        });
        eventually("the recovered turn to finish", || {
            recovered
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "finished")
        });
        let history = coding.read("answer-test", None).unwrap()["history"].to_string();
        assert_eq!(history.matches("Answer: B").count(), 1, "{history}");

        // Simulate the process dying after send_once but before marking its row sent.
        std::fs::remove_file(root.join("release-held-model")).unwrap();
        let (_, begun) = coding
            .send("answer-test", "HOLD_ME", "third question")
            .unwrap();
        recovered.watch(&chat, begun);
        let job = recovered
            .store
            .lock()
            .unwrap()
            .job_report(&seat, &ask)
            .unwrap()
            .remove(0);
        let q = job.question.unwrap();
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the third question to wait", || {
            recovered
                .jobs(&chat)
                .unwrap()
                .iter()
                .any(|j| j.id == job.id && j.state == "waiting")
        });
        let id = format!("answer-{}", q.id);
        let row = {
            let store = recovered.store.lock().unwrap();
            assert!(store
                .answer_question(&job.id, &q.id, "My own choice", now_ms())
                .unwrap());
            store.pending_delivery(&id).unwrap().unwrap()
        };
        coding
            .reactor()
            .unwrap()
            .send_once(&seat, &id, &row.wire_text(), Some(NOTE))
            .unwrap();
        eventually("the admitted answer to be saved", || {
            coding
                .read("answer-test", None)
                .ok()
                .is_some_and(|v| v["history"].to_string().contains("Answer: My own choice"))
        });
        drop(recovered);
        let after_crash = open();
        after_crash.follow_jobs().unwrap();
        eventually("the admitted row to be marked sent", || {
            after_crash
                .store
                .lock()
                .unwrap()
                .pending_deliveries()
                .unwrap()
                .is_empty()
        });
        let history = coding.read("answer-test", None).unwrap()["history"].to_string();
        assert_eq!(
            history.matches("Answer: My own choice").count(),
            1,
            "{history}"
        );
    }
}
