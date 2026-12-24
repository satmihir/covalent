//! Identify a pending delivery without mistaking an old compaction for a new one.
use super::steer_review::{wire_seen, Heard};
use crate::jobs::outbox::Delivery;
use reagent::session_api::{EntryContent, EntryView, UserInputKind};

fn older_run(entry: &EntryView, row: &Delivery, session_id: &str) -> bool {
    matches!(&entry.content, EntryContent::User { attribution: Some(a), .. }
        if a.kind == UserInputKind::Message && a.target.session.session_id == session_id
        && row.prior_runs.iter().any(|id| id == &a.target.run_id))
}

/// An attributed run message observed before the first send is a safe boundary,
/// even for a run which was merely queued when the outbox row was created.
pub(super) fn visible_run(
    reactor: &reactor::Reactor,
    row: &Delivery,
    session_id: &str,
) -> Option<String> {
    let page = reactor.read(&row.seat, None).ok()?;
    if page.session_id != session_id {
        return None;
    }
    page.entries
        .iter()
        .rev()
        .find_map(|entry| match &entry.content {
            EntryContent::User {
                attribution: Some(a),
                ..
            } if a.kind == UserInputKind::Message && a.target.session.session_id == session_id => {
                Some(a.target.run_id.clone())
            }
            _ => None,
        })
}

/// Finished run IDs are captured when the row is queued, and visible run IDs
/// immediately before its first send. Their messages predate any delivery.
/// Only compaction or omissions newer than such a message can hide it.
fn page_history(
    reactor: &reactor::Reactor,
    row: &Delivery,
    session_id: &str,
) -> Result<Vec<EntryView>, String> {
    let mut before = None;
    let mut total = None;
    let mut pages = Vec::new();
    loop {
        let page = reactor.read(&row.seat, before).map_err(|e| e.message)?;
        let end = before.unwrap_or(page.total);
        if page.session_id != session_id
            || total.is_some_and(|n| n != page.total)
            || page.start.checked_add(page.entries.len() as u64) != Some(end)
            || page
                .entries
                .iter()
                .enumerate()
                .any(|(i, e)| e.index != page.start + i as u64)
            || page.entries.is_empty() && page.start != 0
        {
            return Err("The coding session's history changed or is incomplete.".into());
        }
        total = Some(page.total);
        let start = page.start;
        let wire = row.wire_text();
        let reached = page.entries.iter().any(|e| older_run(e, row, session_id) || matches!(&e.content, EntryContent::User { text, .. } if wire_seen(text, &wire) == Heard::Yes));
        pages.push(page.entries);
        if reached || start == 0 {
            break;
        }
        if pages.len() >= 1000 {
            return Err("The coding session's history is too long to verify.".into());
        }
        before = Some(start);
    }
    pages.reverse();
    Ok(pages.into_iter().flatten().collect())
}

pub(super) enum Search {
    Found(EntryView),
    Absent,
    Uncertain,
}

fn classify(entries: &[EntryView], row: &Delivery, session_id: &str) -> Search {
    let wire = row.wire_text();
    let mut uncertain = false;
    for entry in entries.iter().rev() {
        if older_run(entry, row, session_id) {
            break;
        }
        match &entry.content {
            EntryContent::User { text, .. } => match wire_seen(text, &wire) {
                Heard::Yes => return Search::Found(entry.clone()),
                Heard::Unknown => uncertain = true,
                Heard::No => {}
            },
            EntryContent::Summary { .. } | EntryContent::Omitted { .. } => uncertain = true,
            _ => {}
        }
    }
    if uncertain {
        Search::Uncertain
    } else {
        Search::Absent
    }
}

pub(super) fn search(reactor: &reactor::Reactor, row: &Delivery, session_id: &str) -> Search {
    let first = page_history(reactor, row, session_id);
    if let Ok(entries) = &first {
        if let Search::Found(entry) = classify(entries, row, session_id) {
            return Search::Found(entry);
        }
    }
    let second = page_history(reactor, row, session_id);
    if let Ok(entries) = &second {
        if let Search::Found(entry) = classify(entries, row, session_id) {
            return Search::Found(entry);
        }
    }
    match (first, second) {
        (Ok(a), Ok(b)) if a == b => classify(&a, row, session_id),
        _ => Search::Uncertain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reagent::session_api::{RunRef, SessionRef};
    use serde_json::{json, Value};

    fn entry(index: u64, content: Value) -> EntryView {
        serde_json::from_value(json!({"index": index, "observed":{"revision":0,"event_cursor":{"session":{"session_id":"s","instance_id":"seat"},"sequence":0},"observed_at_ms":999999},"run":null,"step":null,"original_bytes":1,"content":content})).unwrap()
    }
    fn bytes(text: &str) -> Value {
        json!({"bytes":text.as_bytes(),"original_bytes":text.len(),"omitted_bytes":0})
    }
    fn user(index: u64, text: &str, run: &str) -> EntryView {
        let target = RunRef {
            session: SessionRef {
                session_id: "s".into(),
                instance_id: "seat".into(),
            },
            run_id: run.into(),
        };
        entry(
            index,
            json!({"kind":"user", "text":bytes(text), "source":bytes(""), "plan":bytes(""), "workspace":null, "roster":null,
            "attribution":{"request_id":format!("start-{run}"),"target":target,"kind":"message"}}),
        )
    }
    fn row() -> Delivery {
        Delivery {
            request_id: "answer-q".into(),
            chat_id: "c".into(),
            job_id: "j".into(),
            text: "[Question reference: answer-q]\n\nAnswer: A".into(),
            seat: "seat".into(),
            message: false,
            steer_run: None,
            prior_runs: vec!["old-run".into()],
            retry_key: None,
        }
    }
    fn summary(index: u64) -> EntryView {
        entry(index, json!({"kind":"summary", "text":bytes("summary")}))
    }

    #[test]
    fn compaction_only_matters_when_it_can_hide_the_pending_delivery() {
        let row = row();
        let anchor = user(1, "earlier run", "old-run");
        assert!(matches!(
            classify(&[summary(0), anchor.clone()], &row, "s"),
            Search::Absent
        ));
        assert!(matches!(
            classify(&[anchor.clone(), summary(2)], &row, "s"),
            Search::Uncertain
        ));
        assert!(matches!(
            classify(&[summary(0), user(1, "later run", "new-run")], &row, "s"),
            Search::Uncertain
        ));
        let omitted = entry(2, json!({"kind":"omitted", "reason":"unknown_kind"}));
        assert!(matches!(
            classify(&[anchor.clone(), omitted.clone()], &row, "s"),
            Search::Uncertain
        ));
        assert!(matches!(
            classify(&[omitted, anchor.clone()], &row, "s"),
            Search::Absent
        ));
        let mut legacy = self::row();
        legacy.prior_runs.clear();
        assert!(matches!(
            classify(&[summary(0), anchor.clone()], &legacy, "s"),
            Search::Uncertain
        ));
        let found = user(3, &row.wire_text(), "new-run");
        assert!(matches!(
            classify(&[anchor, summary(2), found], &row, "s"),
            Search::Found(_)
        ));
        assert!(matches!(
            classify(
                &[summary(0), user(1, "earlier run", "old-run")],
                &row,
                "other-session"
            ),
            Search::Uncertain
        ));
    }
}
