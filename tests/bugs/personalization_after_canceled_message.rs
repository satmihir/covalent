use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[test]
fn personalization_on_a_queued_canceled_or_interrupted_message_reaches_the_next_turn() {
    // A held first reply keeps the second turn queued without relying on timing.
    for crash in [false, true] {
        for clearing in [false, true] {
            let mut app = Covalent::start(vec![Reply::Hold("working".into())]);
            let chat = app.chat();
            if clearing {
                assert_eq!(
                    app.api("PUT", "/api/personalization", json!({"nickname":"River"}))
                        .0,
                    200
                );
            }
            app.send(&chat, "Begin the first response.");
            let deadline = Instant::now() + Duration::from_secs(10);
            while app.model.requests().is_empty() {
                assert!(Instant::now() < deadline, "first response did not start");
                std::thread::sleep(Duration::from_millis(10));
            }
            let fields = if clearing {
                json!({})
            } else {
                json!({"nickname":"River"})
            };
            assert_eq!(app.api("PUT", "/api/personalization", fields).0, 200);
            app.send(&chat, "This message is queued.");
            // A later queued turn depends on the first one's offer, but is also canceled
            // or interrupted; neither is evidence that the setting reached the model.
            app.send(&chat, "This is queued behind it.");
            if crash {
                app.restart();
            } else {
                assert_eq!(
                    app.api("POST", &format!("/api/chats/{chat}/cancel"), Value::Null)
                        .0,
                    200
                );
                app.settled(&chat);
            }
            app.say(&chat, "What are my current settings?");
            let requests = app.model.requests();
            let input = requests.last().unwrap()["input"].to_string();
            let marker = if clearing {
                "cleared their personalization"
            } else {
                "Call them: River"
            };
            assert_eq!(
                input.matches(marker).count(),
                1,
                "crash={crash} clearing={clearing}: {input}"
            );
            // The unchanged setting remains in history and is not added a second time.
            app.say(&chat, "And now?");
            let input = app.model.requests().last().unwrap()["input"].to_string();
            assert_eq!(
                input.matches(marker).count(),
                1,
                "crash={crash} clearing={clearing}: {input}"
            );
        }
    }
}
