use serde_json::Value;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// HEAD is how much of a trace is read to tell whose it is. The first event starts with its
/// Session's ID, and those of the small requests about one message fit whole.
const HEAD: u64 = 64 * 1024;

/// Session removes what re:agent saved of a chat: its Session, and the trace of every Run. The
/// requests that title a chat or read a spoken answer have Sessions of their own, known by one
/// of `instructions` and the user's words in them.
pub fn session(
    chat_id: &str,
    created_at_ms: i64,
    said: &[String],
    instructions: &[&str],
) -> Result<(), String> {
    // Traces from before the chat are other work's, and there can be many.
    let created = UNIX_EPOCH + Duration::from_millis(created_at_ms.max(0) as u64);
    let since = created - Duration::from_secs(60);
    let entries = match std::fs::read_dir(runs(chat_id)?) {
        Ok(entries) => entries.collect::<Result<Vec<_>, _>>(),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(vec![]),
        Err(error) => Err(error),
    };
    for entry in entries.map_err(|e| format!("list run traces: {e}"))? {
        let modified = entry.metadata().and_then(|m| m.modified());
        if modified.is_ok_and(|modified| modified < since) {
            continue;
        }
        // The first event names the Session and has the request.
        let Some(first) = first_line(&entry.path().join("events.jsonl")) else {
            continue;
        };
        if is_about(&first, chat_id, said, instructions) {
            remove(&entry.path())?;
        }
    }
    remove(&reagent::checkpoint::directory(chat_id)?)
}

/// Trace removes the trace of one Run.
pub fn trace(run_id: &str) -> Result<(), String> {
    remove(&runs(run_id)?.join(run_id))
}

/// Runs is the folder of all traces, found from where re:agent would keep a Session.
fn runs(id: &str) -> Result<PathBuf, String> {
    let session = reagent::checkpoint::directory(id)?;
    let cache = session.ancestors().nth(2);
    Ok(cache.ok_or("re:agent has no cache folder")?.join("runs"))
}

/// Remove deletes a folder and all in it, and is content if there is none.
pub fn remove(folder: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(format!("delete {}: {error}", folder.display()))
        }
        _ => Ok(()),
    }
}

fn is_about(first: &str, chat_id: &str, said: &[String], instructions: &[&str]) -> bool {
    if first.contains(&format!("\"session_id\":\"{chat_id}\"")) {
        return true;
    }
    // Most traces are of other work, and long: look before parsing.
    let opening = |text: &str| text.chars().take(40).collect::<String>();
    if !instructions
        .iter()
        .any(|text| first.contains(&opening(text)))
    {
        return false;
    }
    let event: Value = serde_json::from_str(first).unwrap_or_default();
    let prompt = event["data"]["prompt"].as_str().unwrap_or("");
    // A request can have words around the user's, or only the start of them.
    said.iter().any(|text| {
        let start: String = text.chars().take(200).collect();
        // A spoken answer is sent inside JSON.
        let quoted = Value::from(start.as_str()).to_string();
        prompt.contains(&start) || prompt.contains(quoted.trim_matches('"'))
    })
}

fn first_line(trace: &Path) -> Option<String> {
    let mut line = Vec::new();
    BufReader::new(std::fs::File::open(trace).ok()?.take(HEAD))
        .read_until(b'\n', &mut line)
        .ok()?;
    Some(String::from_utf8_lossy(&line).into_owned())
}
