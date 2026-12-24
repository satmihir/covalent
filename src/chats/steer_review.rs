//! A steer receipt is only admission, not proof the run read it.
use super::*;
use crate::jobs::outbox::Delivery;
use reagent::session_api::{ContentBytes, EntryContent, EntryView, UserInputKind};

#[derive(Debug, PartialEq)]
pub(super) enum Heard {
    Yes,
    No,
    Unknown,
}

/// Read a stable retained history twice: a changed or compacted prefix cannot prove
/// absence. Saved entries retain user attribution even though EntryView.run is absent.
fn is_anchor(entry: &EntryView, run: &RunRef) -> bool {
    matches!(&entry.content, EntryContent::User { attribution: Some(a), .. }
        if a.target.run_id == run.run_id && a.target.session.session_id == run.session.session_id && a.kind == UserInputKind::Message)
}

fn history(reactor: &reactor::Reactor, seat: &str, run: &RunRef) -> Result<Vec<EntryView>, String> {
    let mut before = None;
    let mut total = None;
    let mut pages = Vec::new();
    loop {
        let page = reactor.read(seat, before).map_err(|e| e.message)?;
        if total.is_some_and(|t| t != page.total) || page.entries.is_empty() && page.start != 0 {
            return Err("The session history changed while it was read.".into());
        }
        let end = before.unwrap_or(page.total);
        if page.session_id != run.session.session_id
            || page.start.checked_add(page.entries.len() as u64) != Some(end)
            || page
                .entries
                .iter()
                .enumerate()
                .any(|(i, e)| e.index != page.start + i as u64)
        {
            return Err("The session history is incomplete.".into());
        }
        total = Some(page.total);
        let start = page.start;
        let found = page.entries.iter().any(|e| is_anchor(e, run));
        pages.push(page.entries);
        if start == 0 || found {
            break;
        }
        if pages.len() >= 1000 {
            return Err("The session history is too long to verify.".into());
        }
        before = Some(start);
    }
    pages.reverse();
    Ok(pages.into_iter().flatten().collect())
}

/// New deliveries put their unique reference first, where reactor's bounded
/// history projection keeps it. Legacy rows use an exact full-text match and
/// cannot prove absence if the entry was truncated.
pub(super) fn wire_seen(body: &ContentBytes, wire: &str) -> Heard {
    let reference =
        if wire.starts_with("[Message reference: ") || wire.starts_with("[Question reference: ") {
            wire.find("]\n\n").map(|end| &wire.as_bytes()[..end + 3])
        } else {
            None
        };
    if let Some(reference) = reference {
        if body.bytes.starts_with(reference) {
            Heard::Yes
        } else if body.bytes.len() >= reference.len() || body.omitted_bytes == 0 {
            Heard::No
        } else {
            Heard::Unknown
        }
    } else if !wire.is_empty()
        && body
            .bytes
            .windows(wire.len())
            .any(|part| part == wire.as_bytes())
    {
        Heard::Yes
    } else if body.omitted_bytes != 0 {
        Heard::Unknown
    } else {
        Heard::No
    }
}

pub(super) fn heard(entries: &[EntryView], run: &RunRef, text: &str) -> Heard {
    let anchor = entries.iter().position(|entry| is_anchor(entry, run));
    let Some(anchor) = anchor else {
        return Heard::Unknown;
    };
    let mut unknown = false;
    for entry in &entries[anchor + 1..] {
        match &entry.content {
            EntryContent::User { text: body, .. } => match wire_seen(body, text) {
                Heard::Yes => return Heard::Yes,
                Heard::Unknown => unknown = true,
                Heard::No => {}
            },
            EntryContent::Summary { .. } | EntryContent::Omitted { .. } => unknown = true,
            _ => {}
        }
    }
    if unknown {
        Heard::Unknown
    } else {
        Heard::No
    }
}

impl Chats {
    /// Called under the delivery lock after wait and before marking the old run
    /// ended. This lets a necessary new turn attach to the same still-working job.
    pub(super) fn review_steers(self: &Arc<Self>, chat: &str, run: &RunRef) {
        let rows = match self.store.lock().unwrap().steered_in(chat, &run.run_id) {
            Ok(rows) if !rows.is_empty() => rows,
            Ok(_) => return,
            Err(error) => {
                eprintln!("covalent: find steered messages: {error}");
                return;
            }
        };
        let reactor = match self.coding.reactor() {
            Ok(r) => r,
            Err(_) => {
                for row in &rows {
                    let _ = self.release_uncertain(&row.request_id);
                }
                return;
            }
        };
        let entries = match (
            history(&reactor, &run.session.instance_id, run),
            history(&reactor, &run.session.instance_id, run),
        ) {
            (Ok(a), Ok(b)) if a == b => a,
            _ => {
                for row in &rows {
                    let _ = self.release_uncertain(&row.request_id);
                }
                return;
            }
        };
        for row in rows {
            match heard(&entries, run, &row.wire_text()) {
                Heard::Unknown => {
                    let _ = self.release_uncertain(&row.request_id);
                }
                Heard::Yes => {
                    let target = self
                        .store
                        .lock()
                        .unwrap()
                        .job_for_run(chat, &run.run_id)
                        .ok()
                        .flatten();
                    if self
                        .delivery_marked(&row.request_id, target.as_ref().map(|j| j.id.as_str()))
                        .is_ok()
                    {
                        let _ = self.store.lock().unwrap().clear_steer(&row.request_id);
                    }
                }
                Heard::No if row.retry_key.is_some() => {
                    let _ = self.release_uncertain(&row.request_id);
                }
                Heard::No => self.redeliver_steer(&reactor, run, &row),
            }
        }
    }

    fn redeliver_steer(self: &Arc<Self>, reactor: &reactor::Reactor, run: &RunRef, row: &Delivery) {
        let key = format!("redelivery-{}", reagent::types::new_id());
        let claimed = self
            .store
            .lock()
            .unwrap()
            .claim_redelivery(&row.request_id, &run.run_id, &key)
            .unwrap_or(false);
        if !claimed {
            return;
        }
        // Once reserved, an interrupted send is deliberately not repeated: transport
        // admission can be ambiguous and a duplicate would be worse than uncertainty.
        let Ok(new_run) =
            reactor.send_once(&row.seat, &key, &row.wire_text(), Some(crate::coding::NOTE))
        else {
            return;
        };
        let job = match self.store.lock().unwrap().job(&row.job_id) {
            Ok(Some(job)) => job,
            _ => return,
        };
        let begun = crate::coding::Begun {
            name: job.name,
            backend: if job.backend == crate::coding::CLAUDE_CODE {
                crate::coding::CLAUDE_CODE
            } else {
                crate::coding::BACKEND
            },
            repo: job.repo,
            title: job.title,
            run: RunRef {
                session: run.session.clone(),
                run_id: new_run,
            },
        };
        self.watch(&row.chat_id, begun.clone());
        let target = self
            .store
            .lock()
            .unwrap()
            .job_for_run(&row.chat_id, &begun.run.run_id)
            .ok()
            .flatten();
        if self
            .delivery_marked(&row.request_id, target.as_ref().map(|j| j.id.as_str()))
            .is_ok()
        {
            let _ = self.store.lock().unwrap().clear_steer(&row.request_id);
        }
    }
}
