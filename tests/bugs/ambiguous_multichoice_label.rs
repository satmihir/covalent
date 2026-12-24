use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn ambiguous_multi_choice_label_is_not_recorded_as_other_options() {
    let fallback = "Which drinks?\n\nFirst, Drinks: 1. Tea (tea); 2. Coffee (coffee); 3. Tea, coffee (combo). Select any; separate spoken choices with commas, or say none.\nYou can answer naturally, or give answers in this field order: Drinks. All fields are required.";
    let app = Covalent::start(vec![
        Reply::call(
            "show_widget",
            json!({"spoken":"Which drinks?", "components":[{
                "type":"multi_choice", "id":"drinks", "label":"Drinks", "options":[
                    {"value":"tea", "label":"Tea"}, {"value":"coffee", "label":"Coffee"},
                    {"value":"combo", "label":"Tea, coffee"}
                ]
            }]}),
        ),
        Reply::text(fallback),
        Reply::text("Noted."),
    ]);
    let chat = app.chat();
    let body = app.say(&chat, "Ask which drinks.");
    let widget = &body["messages"][1]["widget"];
    let id = widget["id"].as_str().expect("question is displayed");
    assert_eq!(widget["state"], "pending");
    // This text can mean either the third label or the first two labels.
    // It must not silently become a durable selection of the first two.
    let path = format!("/api/chats/{chat}/messages");
    let (status, response) = app.api(
        "POST",
        &path,
        json!({"request_id":"ambiguous", "text":"Tea, coffee", "confirmation_id":id}),
    );
    assert_eq!(status, 400, "ambiguous answer must not bind: {response}");
    let (_, body) = app.api("GET", &format!("/api/chats/{chat}"), json!(null));
    assert_eq!(body["messages"][1]["widget"]["state"], "pending");
}
