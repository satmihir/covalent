use super::steer_review::{heard, Heard};
use super::*;
use reagent::session_api::{EntryView, SessionRef};

fn entry(index: u64, content: Value) -> EntryView {
    serde_json::from_value(json!({
        "index":index,
        "observed":{"revision":0,"event_cursor":{"session":{"session_id":"s","instance_id":"seat"},"sequence":0},"observed_at_ms":0},
        "run":null,"step":null,"original_bytes":1,"content":content
    })).unwrap()
}
fn bytes(text: &str, omitted: u64) -> Value {
    json!({"bytes":text.as_bytes(),"original_bytes":text.len() as u64 + omitted,"omitted_bytes":omitted})
}
fn user(index: u64, text: &str, omitted: u64, attribution: Value) -> EntryView {
    entry(
        index,
        json!({"kind":"user", "text":bytes(text, omitted), "source":bytes("",0),
        "plan":bytes("",0), "workspace":null, "roster":null, "attribution":attribution}),
    )
}

#[test]
fn steer_absence_requires_an_intact_turn() {
    let run = RunRef {
        session: SessionRef {
            session_id: "s".into(),
            instance_id: "seat".into(),
        },
        run_id: "r".into(),
    };
    let start = user(
        0,
        "original",
        0,
        json!({"request_id":"start","target":run,"kind":"message"}),
    );
    let message = user(1, "marker", 0, Value::Null);
    assert_eq!(heard(&[start.clone()], &run, "marker"), Heard::No);
    assert_eq!(
        heard(&[start.clone(), message.clone()], &run, "marker"),
        Heard::Yes
    );
    assert_eq!(heard(&[message], &run, "marker"), Heard::Unknown);
    assert_eq!(
        heard(
            &[start.clone(), user(1, "different", 8, Value::Null)],
            &run,
            "marker"
        ),
        Heard::Unknown
    );
    let summary = entry(1, json!({"kind":"summary", "text":bytes("compressed",0)}));
    assert_eq!(heard(&[start, summary], &run, "marker"), Heard::Unknown);
}

#[test]
fn long_delivery_markers_survive_truncated_history_without_confusing_legacy_entries() {
    let run = RunRef {
        session: SessionRef {
            session_id: "s".into(),
            instance_id: "seat".into(),
        },
        run_id: "r".into(),
    };
    let start = user(
        0,
        "start",
        0,
        json!({"request_id":"start","target":run,"kind":"message"}),
    );
    for marker in [
        "[Question reference: answer-123]\n\n",
        "[Message reference: 123]\n\n",
    ] {
        let wire = format!("{marker}{}", "x".repeat(200_000));
        let clipped = user(1, &wire[..4096], (wire.len() - 4096) as u64, Value::Null);
        assert_eq!(heard(&[start.clone(), clipped], &run, &wire), Heard::Yes);
        let other = user(1, &"x".repeat(4096), 200_000, Value::Null);
        assert_eq!(heard(&[start.clone(), other], &run, &wire), Heard::No);
        let partial = user(1, "[Message", 100, Value::Null);
        assert_eq!(
            heard(&[start.clone(), partial], &run, &wire),
            Heard::Unknown
        );
    }
    let legacy = format!("{}\n\n[Question reference: answer-old]", "x".repeat(5000));
    assert_eq!(
        heard(
            &[start, user(1, &legacy[..4096], 1000, Value::Null)],
            &run,
            &legacy
        ),
        Heard::Unknown
    );
}
