use crate::common::{Covalent, Reply};
use serde_json::json;

#[test]
fn chat_titles_preserve_meaningful_punctuation() {
    let app = Covalent::start(vec![]);
    // Title responses are independent of chat replies. Every chat is observed through the API,
    // which supplies the title shown in the sidebar; no particular model wording is assumed.
    for (prompt, title_from_model, expected) in [
        (
            "Explain async in C#.",
            "Understanding Async in C#",
            "Understanding Async in C#",
        ),
        ("Explain async in F#.", "Async in F#", "Async in F#"),
        (
            "Compare the plays.",
            "\"Hamlet\" and \"Macbeth\"",
            "\"Hamlet\" and \"Macbeth\"",
        ),
        (
            "Explain this command.",
            "Understanding `ls -la *`",
            "Understanding `ls -la *`",
        ),
        ("Compare commands.", "`ls` and `pwd`", "`ls` and `pwd`"),
        (
            "Compare emphasis.",
            "**one** and **two**",
            "**one** and **two**",
        ),
        ("Explain tags.", "#hashtag", "#hashtag"),
        (
            "Explain the language.",
            "### **Title: Learning C#**",
            "Learning C#",
        ),
        (
            "Explain Rust.",
            "\"Rust Lifetimes Explained.\"",
            "Rust Lifetimes Explained",
        ),
    ] {
        app.model.push_title(title_from_model);
        app.model.push(Reply::text("Here is the explanation."));
        let chat = app.chat();
        app.send(&chat, prompt);
        let body = app.until(&chat, |body| body["chat"]["title"].is_string());
        assert_eq!(
            body["chat"]["title"],
            json!(expected),
            "model title: {title_from_model}"
        );
    }
}
