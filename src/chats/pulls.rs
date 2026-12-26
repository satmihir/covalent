//! Following jobs' pull requests on GitHub, so that a card shows them as they are now.
use super::*;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(5);

impl Chats {
    /// Follow_pulls reads the pull requests of open jobs again and again, on its own thread.
    pub(super) fn follow_pulls(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        std::thread::spawn(move || {
            let mut read: HashMap<String, Instant> = HashMap::new();
            loop {
                std::thread::sleep(TICK);
                let Some(chats) = me.upgrade() else { return };
                let followed = chats.store.lock().unwrap().followed_pulls(now_ms());
                let followed = followed.unwrap_or_else(|error| {
                    eprintln!("covalent: follow pull requests: {error}");
                    Vec::new()
                });
                read.retain(|id, _| followed.iter().any(|job| &job.id == id));
                for job in followed {
                    let every = Duration::from_millis(job.every_ms as u64);
                    if read.get(&job.id).is_some_and(|at| at.elapsed() < every) {
                        continue;
                    }
                    read.insert(job.id.clone(), Instant::now());
                    // A session at work may have moved to another branch and pull request.
                    let branch = job
                        .working
                        .then(|| chats.coding.pull_request(&job.session_id))
                        .flatten();
                    let known = job.url.as_deref();
                    if let Some(pull) = branch {
                        chats.show_pull(&job.id, &pull, None);
                    } else if let Some(pull) = known.and_then(crate::repos::pull_request_at) {
                        chats.show_pull(&job.id, &pull, known);
                    }
                }
            }
        });
    }

    pub(super) fn show_pull(&self, id: &str, pull: &Value, asked: Option<&str>) {
        let job = self
            .store
            .lock()
            .unwrap()
            .set_job_pull(id, pull, asked, now_ms());
        self.show_jobs(job.map(Vec::from_iter));
    }

    /// Merge_job merges an ended job's pull request, as its Merge button asks. `head` is the
    /// commit the button was shown for; GitHub is asked again, as that may be out of date.
    pub fn merge_job(&self, chat_id: &str, id: &str, head: &str) -> Result<Job, Failure> {
        let missing = || Failure::new(404, "not_found", "That job could not be found.");
        let refused = |message: String| Failure::new(409, "not_merged", message);
        let job = self.store.lock().unwrap().job(id)?;
        let job = job
            .filter(|job| job.chat_id == chat_id)
            .ok_or_else(missing)?;
        if matches!(job.state.as_str(), "working" | "waiting") {
            return Err(refused(
                "This job is still going. Wait for it or stop it first.".into(),
            ));
        }
        let url = job.pull.as_ref().and_then(|pull| pull["url"].as_str());
        let url = url.ok_or_else(|| refused("This job has no pull request.".into()))?;
        let unread = || {
            Failure::new(
                503,
                "unreachable",
                "GitHub could not be reached. Please try again.",
            )
        };
        let pull = crate::repos::pull_request_at(url).ok_or_else(unread)?;
        self.show_pull(id, &pull, Some(url));
        if pull["state"] != "MERGED" {
            if let Some(why) = not_mergeable(&pull, head) {
                return Err(refused(why.into()));
            }
            if let Err(error) = crate::repos::merge_pull_request(url, head) {
                eprintln!("covalent: merge {url}: {error}");
                return Err(refused(format!("GitHub did not merge it: {error}")));
            }
            if let Some(pull) = crate::repos::pull_request_at(url) {
                self.show_pull(id, &pull, Some(url));
            }
        }
        self.store.lock().unwrap().job(id)?.ok_or_else(missing)
    }

    /// Dismiss_job puts an ended job's card away, as its Dismiss button asks.
    pub fn dismiss_job(&self, chat_id: &str, id: &str) -> Result<Job, Failure> {
        let store = self.store.lock().unwrap();
        let missing = || Failure::new(404, "not_found", "That job could not be found.");
        store
            .job(id)?
            .filter(|job| job.chat_id == chat_id)
            .ok_or_else(missing)?;
        let job = store.dismiss_job(id, now_ms())?.ok_or_else(missing)?;
        if job.closed_at_ms.is_none() {
            return Err(Failure::new(
                409,
                "still_working",
                "This job is still going. Stop it first.",
            ));
        }
        self.show_jobs(Ok(vec![job.clone()]));
        Ok(job)
    }
}

/// Not_mergeable says why a pull request is not merged at a click, if it is not.
fn not_mergeable(pull: &Value, head: &str) -> Option<&'static str> {
    if pull["head"].as_str() != Some(head) {
        return Some("The pull request has new commits. Look at it again before merging.");
    }
    (pull["status"] != "ready").then_some("The pull request is not ready to merge any more.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_looked_at_is_merged_and_only_when_ready() {
        let pull = |status: &str| json!({"head": "abc", "status": status});
        assert_eq!(not_mergeable(&pull("ready"), "abc"), None);
        assert!(not_mergeable(&pull("ready"), "abd")
            .unwrap()
            .contains("new commits"));
        assert!(not_mergeable(&json!({"status": "ready"}), "").is_some());
        for status in ["running", "failing", "conflicts", "review", "open"] {
            assert!(not_mergeable(&pull(status), "abc").is_some(), "{status}");
        }
    }
}
