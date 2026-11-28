use crate::coding::{Begun, Coding};
use reagent::session_api::{HostTool, HostToolCall, HostToolOutcome};
use serde_json::{json, Value};

/// CODING is added to a chat's instructions when it has the coding tools.
pub const CODING: &str = "\n\nYou can start and control coding work on the user's computer. \
    The work is done by re:agent sessions: separate coding agents, each in its own git worktree \
    on its own branch, which keep going after your reply. Call them \"re:agent sessions\" or \
    \"sessions\". Use repo_find to find a repository and see whether it is cloned, \
    session_list and session_status to say what sessions are doing, session_read to look \
    further back in one, session_ask to ask one a question about its work, session_send to \
    give one more instructions, and session_stop to stop one. To change what a working \
    session is doing, stop it and then send it the new instructions. Before session_start, \
    repeat back the repository, the session's name, the model and effort, and the task, and \
    wait for the user to agree: a spoken request may have been heard wrongly. Never choose a \
    model or effort yourself; if the user did not say, ask. Write the task as a complete brief \
    for an engineer who has not heard this conversation, and say in it whether to open a pull \
    request when done. Report what a session did from session_status, which reads git, rather \
    than from what you expect.";

fn tool(
    name: &str,
    read_only: bool,
    description: &str,
    properties: Value,
    required: &[&str],
) -> HostTool {
    HostTool {
        name: name.into(),
        description: description.into(),
        input_schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
        read_only,
    }
}

/// Declarations are the coding tools a chat's model is offered. `models` describes the models
/// a session can be started on, as the chat should name them.
pub fn declarations(models: &str) -> Vec<HostTool> {
    let session = json!({"type":"string","description":"The session's name, as session_list gives it, or repo/name when two repositories have one of that name."});
    vec![
        tool("repo_find", true, "Find GitHub repositories by part of their name: Covalent's clones first, then the user's own repositories (private ones too), then public ones. Says which are cloned.",
            json!({"query":{"type":"string","description":"Part of the repository's name, or owner/name."}}), &["query"]),
        tool("repo_clone", false, "Clone a GitHub repository into Covalent's area, if it is not there already. session_start clones by itself, so this is only for cloning ahead.",
            json!({"repo":{"type":"string","description":"The repository as owner/name."}}), &["repo"]),
        tool("session_start", false, &format!("Start a re:agent session: make a worktree of the repository on a new branch named after the session, start a coding agent there with this model and effort, and give it the task. Returns once the agent has started; the work goes on after your reply. Only after the user has agreed to your read-back. Models: {models}"),
            json!({
                "repo":{"type":"string","description":"The repository as owner/name."},
                "name":{"type":"string","description":"The session's name, also its branch: up to 40 lowercase letters, digits and hyphens, short enough to say."},
                "task":{"type":"string","description":"The complete brief, including whether to open a pull request when done."},
                "model":{"type":"string","description":"The model's exact ID, as listed in this tool's description."},
                "effort":{"type":"string","description":"One of the model's reasoning efforts, or empty for a model that takes none."},
            }), &["repo", "name", "task", "model", "effort"]),
        tool("session_list", true, "List the newest re:agent sessions on this computer, working ones first, including ones started in a terminal. Each has a state: working, waiting (its last task ended; read its reply), stopped, failed, or interrupted (its process died mid-task).",
            json!({}), &[]),
        tool("session_status", true, "Say how one re:agent session is doing: its state, its latest reply, its recent tool calls, and what git says about its branch: uncommitted files, commits, whether it is pushed, and its pull request.",
            json!({"session": session}), &["session"]),
        tool("session_read", true, "Read a re:agent session's history, newest last. To go further back, call again with before set to the value the last call returned.",
            json!({"session": session, "before":{"type":"integer","description":"Where the previous page began."}}), &["session"]),
        tool("session_send", false, "Give a re:agent session a new message: an answer to its question or more instructions. If it is working, the message waits until its current task ends.",
            json!({"session": session, "message":{"type":"string","description":"What to tell it, as a complete instruction."}}), &["session", "message"]),
        tool("session_ask", false, "Ask a re:agent session's model a question about its work, from what it has seen so far, without tools and without interrupting it. Returns its answer.",
            json!({"session": session, "question":{"type":"string"}}), &["session", "question"]),
        tool("session_stop", false, "Stop what a re:agent session is working on. It keeps its history and can be sent a new message.",
            json!({"session": session}), &["session"]),
    ]
}

/// Answer runs one coding tool call, and returns the Run it started in a coding Session, if
/// it started one.
pub fn answer(coding: &Coding, call: &HostToolCall) -> (HostToolOutcome, Option<Begun>) {
    let args = &call.arguments;
    let text = |key: &str| args[key].as_str().unwrap_or("");
    let plain = |result: Result<Value, String>| result.map(|data| (data, None));
    let begun = |result: Result<(Value, Begun), String>| result.map(|(data, b)| (data, Some(b)));
    let result = match call.name.as_str() {
        "repo_find" => plain(Ok(crate::repos::find(&coding.data, text("query")))),
        "repo_clone" => plain(crate::repos::clone(&coding.data, text("repo"))),
        "session_start" => begun(coding.start(
            text("repo"),
            text("name"),
            text("task"),
            text("model"),
            text("effort"),
        )),
        "session_list" => plain(coding.list()),
        "session_status" => plain(coding.status(text("session"))),
        "session_read" => plain(coding.read(text("session"), args["before"].as_u64())),
        "session_send" => begun(coding.send(text("session"), text("message"))),
        "session_ask" => plain(coding.ask(text("session"), text("question"))),
        "session_stop" => plain(coding.stop(text("session"))),
        name => Err(format!("Covalent has no tool named {name}")),
    };
    match result {
        Ok((data, begun)) => (
            HostToolOutcome {
                ok: true,
                message: String::new(),
                data,
            },
            begun,
        ),
        Err(message) => (
            HostToolOutcome {
                ok: false,
                message,
                data: Value::Null,
            },
            None,
        ),
    }
}

/// Models describes the catalog models with credentials here, for session_start's description.
pub fn models() -> String {
    reagent::catalog::models()
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            crate::coding::offered(
                m["id"].as_str().unwrap_or(""),
                m["effort"].as_str().unwrap_or(""),
            )
            .is_ok()
        })
        .map(|m| {
            let efforts: Vec<&str> = m["efforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            format!(
                "{} ({} {}; efforts {}, default {})",
                m["id"].as_str().unwrap_or(""),
                m["family"].as_str().unwrap_or(""),
                m["version"].as_str().unwrap_or(""),
                if efforts.is_empty() {
                    "none".into()
                } else {
                    efforts.join(", ")
                },
                m["effort"].as_str().unwrap_or("none"),
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}
