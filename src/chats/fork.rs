//! A fork owns a new Session and message IDs, but never owns a private copy of the files.
use super::*;
use session_api::{SessionLifecycle, UserInputKind};

impl Chats {
    pub fn fork(&self, chat_id: &str, message_id: &str) -> Result<Chat, Failure> {
        self.fork_with(chat_id, message_id, open_fork)
    }

    fn fork_with(
        &self,
        chat_id: &str,
        message_id: &str,
        open: impl FnOnce(&SessionApi, EntryCursor, SessionOptions) -> Result<SessionApi, Failure>,
    ) -> Result<Chat, Failure> {
        // The source row pins the workspace until the new owner is committed. Hold the
        // same admission gate as send, model/permission changes, archive and delete.
        let gate = self.chat_gate(chat_id);
        let _admission = gate.lock().unwrap_or_else(PoisonError::into_inner);
        let (chat, messages) = self.get(chat_id)?;
        if chat.archived_at_ms.is_some() {
            return Err(archived());
        }
        if messages.iter().any(|m| m.status == "pending") {
            return Err(busy());
        }
        let message = messages
            .iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| Failure::new(404, "not_found", "No such message in this chat."))?;
        if message.status != "complete" || !matches!(message.role.as_str(), "user" | "assistant") {
            return Err(Failure::new(
                409,
                "invalid_boundary",
                "Choose a completed message or reply.",
            ));
        }
        let folder = self.launch.workspace(&chat).ok_or_else(no_workspace)?;
        if !folder.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(no_workspace());
        }
        let source = self.session(chat_id)?;
        let snapshot = source.get_snapshot()?;
        if snapshot.lifecycle == SessionLifecycle::Blocked || snapshot.persistence_error.is_some() {
            return Err(Failure::new(
                409,
                "blocked",
                "This conversation needs recovery before it can be forked.",
            ));
        }
        if snapshot.lifecycle != SessionLifecycle::Idle
            || snapshot.mcp_consent_pending
            || snapshot.pending_workspace_approval.is_some()
        {
            return Err(busy());
        }
        if snapshot.tool_free
            || folder.canonicalize().map_err(|_| no_workspace())? != snapshot.workspace
        {
            return Err(no_workspace());
        }
        let origin = self
            .store
            .lock()
            .unwrap()
            .fork_origin_id(chat_id, message_id)?;
        let through = boundary(&source, &snapshot, &origin, message.role == "user")?;
        let chosen = Some((
            snapshot.model.as_str(),
            (!snapshot.reasoning_effort.is_empty()).then_some(snapshot.reasoning_effort.as_str()),
        ));
        let (mut options, servers) = self.new_chat_options(chosen, folder, &chat.mcp_disabled);
        options.read_only = snapshot.read_only;
        options.plan = snapshot.plan;
        let schema = chat_tool_schema(&options.host_tools);
        let job_answer = has_job_answer(&options.host_tools);
        let api = open(&source, through, options)?;
        let fresh = api.get_snapshot()?;
        let id = fresh.session.session_id;
        if id == chat_id {
            return Err(Failure::new(
                500,
                "fork_failed",
                "Expected an independent session.",
            ));
        }
        let gate = self.chat_gate(&id);
        let _new_admission = gate.lock().unwrap_or_else(PoisonError::into_inner);
        let result = (|| {
            if fresh.workspace != snapshot.workspace
                || !fresh.approved_workspaces.is_empty()
                || fresh.exec
                || (snapshot.read_only && !fresh.read_only)
                || (snapshot.plan && !fresh.plan)
            {
                return Err(Failure::new(
                    409,
                    "fork_permissions",
                    "The fork did not preserve this chat's file access restrictions.",
                ));
            }
            let opening = LiveChat::new(api.clone(), servers, job_answer)?;
            self.attach(&id, &api, schema);
            let fork = self.store.lock().unwrap().fork_chat(
                chat_id,
                message_id,
                &id,
                &fresh.model,
                &fresh.reasoning_effort,
                now_ms(),
            )?;
            self.live.lock().unwrap().insert(id.clone(), opening);
            Ok(fork)
        })();
        let fork = result.inspect_err(|_| {
            // Only the new Session is disposable. Never run chat deletion or trace
            // matching against the inherited words or shared folder on rollback.
            if api.close().is_ok() {
                if let Ok(dir) = reagent::checkpoint::directory(&id) {
                    let _ = crate::erase::remove(&dir);
                }
            }
        })?;
        if let Some(title) = &fork.title {
            let _ = self.events.send(Event::Title {
                chat_id: id,
                title: title.clone(),
            });
        }
        Ok(fork)
    }
}

fn busy() -> Failure {
    Failure::new(
        409,
        "busy",
        "Wait for this chat to finish before forking it.",
    )
}

fn no_workspace() -> Failure {
    Failure::new(
        409,
        "workspace",
        "This chat has no available folder to share.",
    )
}

// Display rows are not Session entries: one reply can include several tool rounds.
// The user's durable attribution identifies both halves even after reopening, when
// EntryView.run is absent. Never guess from matching text or a display row number.
fn boundary(
    api: &SessionApi,
    snapshot: &SessionSnapshot,
    origin: &str,
    user: bool,
) -> Result<EntryCursor, Failure> {
    let unavailable = || {
        Failure::new(409, "history_unavailable", "That message is no longer identifiable in the model's retained history. Choose a more recent message.")
    };
    let mut cursor = start(snapshot).0;
    cursor.position = 0;
    let mut found = false;
    let mut end = None;
    loop {
        let page = api.read_entries(Some(cursor), 100)?;
        cursor = page.next_cursor;
        for entry in page.entries {
            match entry.content {
                EntryContent::User { attribution, .. } => {
                    if found {
                        return end.ok_or_else(unavailable);
                    }
                    found = attribution.is_some_and(|a| {
                        a.kind == UserInputKind::Message
                            && if user {
                                a.request_id == origin
                            } else {
                                a.target.run_id == origin
                            }
                    });
                    if found && user {
                        cursor.position = entry.index + 1;
                        return Ok(cursor);
                    }
                }
                EntryContent::Assistant { .. } if found => {
                    end = Some(EntryCursor {
                        position: entry.index + 1,
                        ..cursor.clone()
                    });
                }
                EntryContent::Tool { .. } if found => end = None,
                _ if found => return Err(unavailable()),
                _ => (),
            }
        }
        if !page.has_more {
            return end.ok_or_else(unavailable);
        }
    }
}

#[cfg(reagent_fork)]
fn open_fork(
    source: &SessionApi,
    through: EntryCursor,
    options: SessionOptions,
) -> Result<SessionApi, Failure> {
    source
        .fork(Some(through), options)
        .map_err(|error| match error.code {
            "unsafe_context" | "cursor_expired" => Failure::new(
                409,
                "history_unavailable",
                "The model history cannot be forked at that message. Choose another message.",
            ),
            _ => error.into(),
        })
}

#[cfg(not(reagent_fork))]
fn open_fork(
    _source: &SessionApi,
    _through: EntryCursor,
    _options: SessionOptions,
) -> Result<SessionApi, Failure> {
    // The pinned re:agent has no history-preserving fork operation. Never substitute
    // open_session with an empty history or replay prior messages as fresh requests.
    Err(Failure::new(
        503,
        "fork_unavailable",
        "This server needs a version of re:agent with session forking support.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coding::tests::{eventually, isolated};
    use std::path::Path;

    fn open(root: &Path) -> Arc<Chats> {
        let launch = Launch {
            model: Some("gpt-6.1-sol".into()),
            effort: Some("low".into()),
            title_model: None,
            title_effort: None,
            scripted: None,
            data: root.into(),
            images: false,
            mcp_servers: vec![],
            google: None,
        };
        Chats::new(Store::open(&root.join("chats.db")).unwrap(), launch)
    }

    fn send(chats: &Arc<Chats>, id: &str, request: &str, files: &[String]) -> Vec<Message> {
        chats.send(id, request, request, false, files).unwrap();
        eventually("the reply to settle", || {
            chats
                .get(id)
                .unwrap()
                .1
                .last()
                .is_some_and(|m| m.role == "assistant" && m.status == "complete")
        });
        chats.get(id).unwrap().1
    }

    #[test]
    fn boundaries_and_failed_forks_do_not_change_the_source() {
        let Some(root) =
            isolated("chats::fork::tests::boundaries_and_failed_forks_do_not_change_the_source")
        else {
            return;
        };
        let chats = open(&root);
        let chat = chats.create(None, None).unwrap();
        let id = &chat.id;
        let first = send(&chats, id, "first", &[]);
        let all = send(&chats, id, "second", &[]);
        assert_eq!(all.len(), 4);
        // Opening-local Run attribution is lost on resume. The retained IDs still
        // distinguish a user boundary from the end of its complete assistant turn.
        chats
            .live
            .lock()
            .unwrap()
            .remove(id)
            .unwrap()
            .close()
            .unwrap();
        for (i, message) in all.iter().enumerate() {
            let error = chats
                .fork_with(id, &message.id, |source, cursor, options| {
                    assert_eq!(cursor.position, i as u64 + 1);
                    assert_eq!(source.get_snapshot().unwrap().workspace, options.workspace);
                    assert!(
                        !options.exec && !options.agents && options.allow_workspaces.is_empty()
                    );
                    assert!(options.instructions.unwrap().contains("read_pdf"));
                    assert!(options
                        .host_tools
                        .iter()
                        .any(|t| t.name == "render_pdf_page"));
                    Err(Failure::new(503, "test", "simulated fork failure"))
                })
                .unwrap_err();
            assert_eq!(error.code, "test");
        }
        // A failure after the new Session exists rolls back only the new owner.
        chats.store.lock().unwrap().conn.execute_batch(
            "CREATE TEMP TRIGGER reject_copy BEFORE INSERT ON messages WHEN NEW.fork_origin_id IS NOT NULL
             BEGIN SELECT raise(ABORT, 'copy failed'); END;"
        ).unwrap();
        let mut unpublished = String::new();
        let error = chats
            .fork_with(id, &first[0].id, |_, _, options| {
                let api = session_api::open_session(options)?;
                unpublished = api.get_snapshot()?.session.session_id;
                Ok(api)
            })
            .unwrap_err();
        assert_eq!(error.code, "store");
        assert!(!reagent::checkpoint::directory(&unpublished)
            .unwrap()
            .exists());
        assert!(chats.launch.workspace(&chat).unwrap().is_dir());
        assert_eq!(chats.list().unwrap().len(), 1);
        assert_eq!(json!(chats.get(id).unwrap().1), json!(all));
        let other = chats.create(None, None).unwrap();
        assert_eq!(chats.fork(&other.id, &first[0].id).unwrap_err().status, 404);
        chats.send(id, "busy", "HOLD_ME", false, &[]).unwrap();
        assert_eq!(chats.fork(id, &first[0].id).unwrap_err().code, "busy");
        std::fs::write(root.join("release-held-model"), "").unwrap();
        eventually("the pending reply", || {
            !chats
                .get(id)
                .unwrap()
                .1
                .iter()
                .any(|m| m.status == "pending")
        });
        chats.archive(id).unwrap();
        assert_eq!(chats.fork(id, &first[0].id).unwrap_err().code, "archived");
    }

    #[test]
    fn workspace_lasts_until_the_final_owner_even_after_restart() {
        let Some(root) = isolated(
            "chats::fork::tests::workspace_lasts_until_the_final_owner_even_after_restart",
        ) else {
            return;
        };
        for delete_original in [true, false] {
            let chats = open(&root);
            let chat = chats.create(None, None).unwrap();
            let id = &chat.id;
            chats.store.lock().unwrap().set_title(id, "Source").unwrap();
            let file = chats.upload(id, "shared.pdf", b"before").unwrap();
            let entries = send(&chats, id, "original", &[file.path]);
            let folder = chats.launch.workspace(&chat).unwrap();
            // Exercise publication and deletion independently of upstream history copying.
            let fork = chats
                .fork_with(id, &entries[0].id, |_, _, options| {
                    Ok(session_api::open_session(options)?)
                })
                .unwrap();
            assert!(fork.workspace_shared);
            assert_eq!(fork.workspace, chat.workspace);
            let copied = chats.get(&fork.id).unwrap().1;
            assert_eq!(copied.len(), 1);
            assert_eq!(copied[0].attachments, entries[0].attachments);
            assert_eq!(chats.file(&fork.id, "shared.pdf").unwrap(), b"before");
            let file = chats.upload(&fork.id, "shared.pdf", b"after").unwrap();
            assert_eq!(file.path, "shared-2.pdf");
            assert_eq!(chats.file(id, &file.path).unwrap(), b"after");
            let (remove, keep) = if delete_original {
                (id, &fork.id)
            } else {
                (&fork.id, id)
            };
            chats.archive(keep).unwrap();
            chats
                .live
                .lock()
                .unwrap()
                .remove(remove)
                .unwrap()
                .close()
                .unwrap();
            drop(chats);
            let chats = open(&root);
            chats.delete(remove).unwrap();
            assert_eq!(chats.file(keep, "shared.pdf").unwrap(), b"before");
            assert_eq!(chats.file(keep, &file.path).unwrap(), b"after");
            assert!(!chats.get(keep).unwrap().0.workspace_shared);
            chats.delete(keep).unwrap();
            assert!(!folder.exists());
        }
    }

    #[cfg(reagent_fork)]
    #[test]
    fn real_forks_retain_only_the_prefix_and_can_continue_after_resume() {
        let Some(root) = isolated(
            "chats::fork::tests::real_forks_retain_only_the_prefix_and_can_continue_after_resume",
        ) else {
            return;
        };
        let chats = open(&root);
        let chat = chats.create(None, None).unwrap();
        let id = &chat.id;
        chats.store.lock().unwrap().set_title(id, "Source").unwrap();
        send(&chats, id, "before", &[]);
        let all = send(&chats, id, "later", &[]);
        let source = chats.test_session(id);
        let original = source.get_snapshot().unwrap();
        for (i, message) in all.iter().enumerate() {
            let fork = chats.fork(id, &message.id).unwrap();
            assert_ne!(fork.id, chat.id);
            assert_eq!(fork.workspace, chat.workspace);
            let inherited = chats.get(&fork.id).unwrap().1;
            assert_eq!(inherited.len(), i + 1);
            chats
                .live
                .lock()
                .unwrap()
                .remove(&fork.id)
                .unwrap()
                .close()
                .unwrap();
            let resumed = chats.test_session(&fork.id);
            assert_eq!(
                resumed.get_snapshot().unwrap().context.entry_count,
                i as u64 + 1
            );
            let entries = resumed.read_entries(None, 100).unwrap().entries;
            // Provider-native fields intentionally do not survive a fork.
            for (entry, expected) in entries.iter().zip(&all) {
                let text = match &entry.content {
                    EntryContent::User { text, .. } => text,
                    EntryContent::Assistant { blocks, .. } => match &blocks[0] {
                        session_api::BlockView::Text { text } => text,
                        _ => panic!("missing text block"),
                    },
                    _ => panic!("unexpected entry"),
                };
                assert_eq!(text.bytes, expected.text.as_bytes());
            }
            let next = send(&chats, &fork.id, &format!("fork-{i}"), &[]);
            assert_eq!(next.len(), i + 3);
            let nested = chats.fork(&fork.id, &inherited[0].id).unwrap();
            assert_eq!(chats.get(&nested.id).unwrap().1.len(), 1);
        }
        assert_eq!(json!(chats.get(id).unwrap().1), json!(all));
        assert_eq!(
            source.get_snapshot().unwrap().context.entry_count,
            original.context.entry_count
        );
    }
}
