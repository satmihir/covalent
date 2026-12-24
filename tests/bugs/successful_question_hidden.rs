use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn successful_question_survives_noncanonical_closing_words() {
    let form = json!({"spoken":"Choose a color.","components":[{"type":"single_choice","id":"color","label":"Color","options":[{"value":"red","label":"Red"},{"value":"blue","label":"Blue"}]}]});
    let mut app = Covalent::start(vec![
        Reply::call("show_widget", form.clone()),
        Reply::text("The estimate is $42. Please choose above."),
        Reply::text("Your answer was received."),
        Reply::call("show_confirmation", json!({"prompt":"First question?"})),
        Reply::call("show_confirmation", json!({"prompt":"Last question?"})),
        Reply::text("Please answer the final question."),
        Reply::call("show_confirmation", json!({"prompt":"Should I proceed?"})),
        Reply::call("write_file", json!({"path":"later.txt","content":"done"})),
        Reply::text("I already wrote the file."),
        Reply::call("show_confirmation", json!({"prompt":"Search now?"})),
        Reply::Events(vec![json!({"type":"response.completed", "response":{
            "id":"search-result", "status":"completed", "model":"gpt-6-luna",
            "output":[{"type":"web_search_call","id":"search","status":"completed","action":{"type":"search","query":"weather"}},
                {"type":"message","role":"assistant","content":[{"type":"output_text","text":"Search completed.","annotations":[]}]}],
            "usage":{"input_tokens":5,"output_tokens":2}
        }})]),
    ]);
    let chat = app.chat();
    let thread = app.say(&chat, "Ask me to choose a color.");
    let reply = &thread["messages"][1];
    assert_eq!(reply["status"], "complete", "{reply}");
    assert_eq!(
        reply["widget"]["state"], "pending",
        "successful form was not shown: {reply}"
    );
    assert_eq!(reply["widget"]["spec"], form);
    assert!(
        reply["text"]
            .as_str()
            .unwrap()
            .contains("The estimate is $42."),
        "the model's other information must remain visible: {reply}"
    );
    let widget = reply["widget"]["id"].as_str().unwrap();
    let (status, result) = app.api(
        "POST",
        &format!("/api/chats/{chat}/widgets/{widget}/responses"),
        json!({"request_id":"answer-form","value":{"color":"blue"}}),
    );
    assert_eq!(status, 200, "{result}");
    let answered = app.settled(&chat);
    assert_eq!(
        answered["messages"][1]["widget"]["state"], "resolved",
        "{answered}"
    );
    assert!(app
        .model
        .requests()
        .last()
        .unwrap()
        .to_string()
        .contains("The estimate is $42."));
    app.restart();
    let (_, reopened) = app.api("GET", &format!("/api/chats/{chat}"), json!(null));
    assert_eq!(reopened["messages"][1]["widget"]["state"], "resolved");
    assert!(reopened["messages"][1]["text"]
        .as_str()
        .unwrap()
        .contains("The estimate is $42."));

    // When the model asks twice, the last complete question is the one to answer.
    let second = app.chat();
    let thread = app.say(&second, "Ask a question.");
    assert_eq!(
        thread["messages"][1]["widget"]["prompt"], "Last question?",
        "{thread}"
    );
    // An action after the question means it was not the final tool invocation.
    let third = app.chat();
    let thread = app.say(&third, "Ask and then write a file.");
    assert!(thread["messages"][1].get("widget").is_none(), "{thread}");
    // Provider-hosted search after a question is also a subsequent tool action.
    let fourth = app.chat();
    let thread = app.say(&fourth, "Ask and then search.");
    assert_eq!(thread["messages"][1]["status"], "complete", "{thread}");
    assert!(thread["messages"][1].get("widget").is_none(), "{thread}");
}
