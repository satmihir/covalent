//! Evidence is gathered for facts the user gives away in passing. For now nothing is pinned by
//! it: `covalent candidates` prints what each scorer makes of it, to compare with the chats.

use crate::chats::Launch;
use crate::memory::Memory;
use distill::{Candidates, Repetition, Scorer, Turn, Weighted, OBSERVE, PIN};
use reagent::session_api::{open_session, PlanMode, SessionApi, SessionOptions};
use std::path::Path;

/// LONGEST bounds in characters how much of a message is read: a longer one is mostly pasted.
const LONGEST: usize = 4000;

/// Gather has a small model read what the user said for evidence. It fails quietly, as a
/// message that was not read only counts for nothing.
pub fn gather(launch: &Launch, memory: &Memory, turn: &Turn) {
    // "Yes" and "go on" say nothing, and a scripted model has nothing to say of the rest.
    let text = turn.text();
    if text.split_whitespace().count() < 3 || launch.scripted.is_some() {
        return;
    }
    let message: String = text.chars().take(LONGEST).collect();
    let gathered = memory.gather(turn, &message, |question| {
        let options = SessionOptions {
            instructions: Some(OBSERVE.into()),
            ..launch.title_options()
        };
        ask(options, question)
    });
    if let Err(error) = gathered {
        eprintln!("covalent: read a message for evidence: {error}");
    }
}

/// Ask has a model without tools answer one question, and leaves no trace of it.
pub fn ask(options: SessionOptions, question: &str) -> Result<String, String> {
    let api = open_session(options).map_err(|e| e.message)?;
    let answer = request(&api, question);
    let _ = api.close();
    answer
}

fn request(api: &SessionApi, question: &str) -> Result<String, String> {
    let run = api
        .send_message("memory", question.as_bytes(), PlanMode::Keep)
        .map_err(|e| e.message)?
        .run
        .ok_or("the request was admitted without a Run")?;
    let result = api.wait_run(&run).map_err(|e| e.message);
    // The trace quotes facts from other chats, which deleting those would not find here.
    crate::erase::trace(&run.run_id)?;
    let result = result?.result.ok_or("the Run ended without a result")?;
    if result.status != "completed" {
        return Err(format!("{}: {}", result.status, result.reason));
    }
    Ok(String::from_utf8_lossy(&result.reply).into_owned())
}

/// Print lists the candidates in a data folder with both scorers' probabilities, the likeliest
/// first. A star marks what a scorer would pin.
pub fn print(data: &Path, now_ms: i64) -> Result<(), String> {
    let candidates = Candidates::new(data.join("memory"));
    let mut rows: Vec<_> = candidates
        .list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|candidate| {
            let weighted = Weighted.score(&candidate, now_ms);
            let repetition = Repetition.score(&candidate, now_ms);
            (weighted, repetition, candidate)
        })
        .collect();
    rows.sort_by(|a, b| b.0.probability.total_cmp(&a.0.probability));
    let mark = |p: f64| format!("{p:.2}{}", if p >= PIN { "*" } else { " " });
    println!("weighted  repetition  fact");
    for (weighted, repetition, candidate) in rows {
        println!(
            "{:8}  {:10}  {} ({:?}; {})",
            mark(weighted.probability),
            mark(repetition.probability),
            candidate.text,
            candidate.kind,
            weighted.reasons.join("; ")
        );
    }
    Ok(())
}
