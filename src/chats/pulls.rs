//! Following jobs' pull requests on GitHub, so that a card shows them as they are now.
use super::*;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(2);
/// EVERY is how often a pull request is read, so that a card and a notification follow within a
/// minute of what happened on GitHub.
const EVERY: Duration = Duration::from_secs(25);
/// SOON is how often one is read that has something due: its first checks, or GitHub's word on
/// whether it can be merged.
const SOON: Duration = Duration::from_secs(8);
/// READERS bounds how many are read at the same time.
const READERS: usize = 6;
/// MERGE_WAIT is how long Merge waits for GitHub to work out whether it can merge.
const MERGE_WAIT: Duration = Duration::from_secs(15);

/// Reading says when a followed job's pull request is to be read next, None while it is read.
type Reading = Arc<Mutex<HashMap<String, Option<Instant>>>>;

impl Chats {
    /// Follow_pulls reads the pull requests of open jobs again and again, on its own threads.
    pub(super) fn follow_pulls(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        std::thread::spawn(move || {
            let reading: Reading = Default::default();
            loop {
                std::thread::sleep(TICK);
                let Some(chats) = me.upgrade() else { return };
                let followed = chats.store.lock().unwrap().followed_pulls(now_ms());
                let followed = followed.unwrap_or_else(|error| {
                    eprintln!("covalent: follow pull requests: {error}");
                    Vec::new()
                });
                let mut next = reading.lock().unwrap_or_else(PoisonError::into_inner);
                next.retain(|id, at| at.is_none() || followed.iter().any(|job| &job.id == id));
                let mut busy = next.values().filter(|at| at.is_none()).count();
                for job in followed {
                    let later = |at: &Option<Instant>| at.is_none_or(|at| at > Instant::now());
                    if busy >= READERS || next.get(&job.id).is_some_and(later) {
                        continue;
                    }
                    next.insert(job.id.clone(), None);
                    busy += 1;
                    let (chats, reading) = (chats.clone(), reading.clone());
                    std::thread::spawn(move || {
                        let again = Instant::now() + chats.read_pull(&job);
                        let mut next = reading.lock().unwrap_or_else(PoisonError::into_inner);
                        next.insert(job.id, Some(again));
                    });
                }
            }
        });
    }

    /// Read_pull shows what GitHub says of a job's pull request, and tells when to ask again.
    fn read_pull(&self, job: &crate::jobs::Followed) -> Duration {
        // A session at work may have moved to another branch and pull request.
        let branch = job
            .working
            .then(|| self.coding.known_workspace(&job.seat))
            .flatten()
            .and_then(|folder| crate::repos::pull_request_of(&folder));
        let asked = job.url.as_deref().filter(|_| branch.is_none());
        let Some(pull) = branch.or_else(|| crate::repos::pull_request_at(asked?)) else {
            return EVERY;
        };
        self.show_pull(&job.id, &pull, asked);
        let new = pull["state"] == "OPEN" && job.url.as_deref() != pull["url"].as_str();
        let due = job.due_ms.is_some_and(|at| at + 60_000 > now_ms());
        if new || due || pull["unsure"] == true {
            SOON
        } else {
            EVERY
        }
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
        let end = Instant::now() + MERGE_WAIT;
        let pull = loop {
            let said = crate::repos::pull_request_at(url).ok_or_else(unread)?;
            self.show_pull(id, &said, Some(url));
            let job = self.store.lock().unwrap().job(id)?.ok_or_else(missing)?;
            let pull = job.pull.filter(|pull| pull["url"] == url);
            let pull =
                pull.ok_or_else(|| refused("This job has another pull request now.".into()))?;
            if pull["state"] == "MERGED" {
                break pull;
            }
            // While GitHub works out whether it can be merged, the rest of what it says counts.
            let unsure =
                said["unsure"] == true && matches!(pull["status"].as_str(), Some("ready" | "open"));
            match not_mergeable(&pull, head) {
                Some(why) if !unsure || pull["head"] != head => return Err(refused(why.into())),
                None if !unsure => break pull,
                _ if Instant::now() < end => std::thread::sleep(Duration::from_secs(1)),
                _ => {
                    let why = "GitHub is still working out whether it can be merged. Please try again in a moment.";
                    return Err(refused(why.into()));
                }
            }
        };
        if pull["state"] != "MERGED" {
            if let Err(error) = crate::repos::merge_pull_request(url, head) {
                eprintln!("covalent: merge {url}: {error}");
                return Err(refused(format!("GitHub did not merge it: {error}")));
            }
            // GitHub took it, though it can go on calling it open for a while.
            let mut pull = pull;
            pull["state"] = "MERGED".into();
            pull["status"] = "merged".into();
            self.show_pull(id, &pull, Some(url));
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
    let checks = |key: &str| pull[key].as_i64().unwrap_or(0) > 0;
    match pull["status"].as_str() {
        Some("ready") => None,
        Some("open") if !checks("passed") && !checks("running") => {
            Some("The pull request is not ready to merge yet. Its checks may not have started.")
        }
        _ => Some("The pull request is not ready to merge any more."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake_gh stands in for `gh`. It says what `view` holds, first what `first` holds if there
    /// is one, refuses a merge with the words in `refuse`, and keeps the merges asked for.
    const FAKE_GH: &str = r#"#!/bin/sh
cd "$(dirname "$0")"
case "$1 $2" in
  "repo view") echo '{"viewerDefaultMergeMethod":"MERGE","mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":true}';;
  "pr view") if [ -f first ]; then cat first; rm first; else cat view; fi;;
  "pr merge") echo "$*" >> merges; if [ -f refuse ]; then cat refuse >&2; exit 1; fi;;
esac
"#;

    #[test]
    fn a_merge_is_done_or_refused_in_githubs_words() {
        use std::os::unix::fs::PermissionsExt;
        let name = "chats::pulls::tests::a_merge_is_done_or_refused_in_githubs_words";
        let Some(root) = crate::coding::tests::isolated(name) else {
            return;
        };
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("gh"), FAKE_GH).unwrap();
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // This process is the test's own.
        let path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{path}", bin.display()));
        let url = "https://github.com/me/proj/pull/7";
        let view = |mergeable: &str| {
            json!({"url": url, "number": 7, "title": "t", "state": "OPEN", "isDraft": false,
                "headRefOid": "abc", "baseRefName": "main", "reviewDecision": "",
                "mergeable": mergeable, "mergeStateStatus": "CLEAN",
                "statusCheckRollup": [{"context": "ci", "state": "SUCCESS"}]})
            .to_string()
        };
        std::fs::write(bin.join("view"), view("MERGEABLE")).unwrap();

        let coding = crate::coding::tests::coding(&root);
        let mut store = Store::open(&root.join("covalent.db")).unwrap();
        store.create_chat("a", "m", "low", None, 1).unwrap();
        let begun: Begun = Begun {
            name: "fix-it".into(),
            backend: "re:agent",
            repo: "me/proj".into(),
            title: "Fix it".into(),
            run: RunRef {
                session: reagent::session_api::SessionRef {
                    session_id: "s".into(),
                    instance_id: "seat".into(),
                },
                run_id: "1".into(),
            },
        };
        let id = store.begin_job("a", &begun, 1).unwrap().id;
        store.end_job_run("a", &begun.run, None, 2).unwrap();
        let said = crate::repos::pull_request_at(url).unwrap();
        store.set_job_pull(&id, &said, None, 3).unwrap();
        let launch = Launch {
            model: None,
            effort: None,
            title_model: None,
            title_effort: None,
            scripted: None,
            data: coding.data.clone(),
            images: false,
            mcp_servers: vec![],
            google: None,
        };
        let chats = Chats::with_coding(store, launch, coding);
        let job = || chats.jobs("a").unwrap().remove(0);
        let merges = || std::fs::read_to_string(bin.join("merges")).unwrap_or_default();

        // While GitHub does not know, it is asked again.
        std::fs::write(bin.join("first"), view("UNKNOWN")).unwrap();
        std::fs::write(bin.join("refuse"), "Base branch was modified.").unwrap();
        let refused = chats.merge_job("a", &id, "abc").unwrap_err();
        assert!(
            refused.message.contains("Base branch was modified."),
            "{}",
            refused.message
        );
        assert!(!refused.message.contains("gh pr"), "{}", refused.message);
        assert_eq!(job().closed_at_ms, None);
        assert!(chats.merge_job("a", &id, "old").is_err());
        assert_eq!(merges().lines().count(), 1);

        std::fs::remove_file(bin.join("refuse")).unwrap();
        let merged = chats.merge_job("a", &id, "abc").unwrap();
        assert!(merged.closed_at_ms.is_some());
        assert_eq!(merged.pull.unwrap()["state"], "MERGED");
        let expected = format!("pr merge {url} --squash --match-head-commit abc");
        assert_eq!(merges().lines().last(), Some(expected.as_str()));
        // GitHub still calls it open for a while.
        chats.show_pull(&id, &crate::repos::pull_request_at(url).unwrap(), Some(url));
        assert_eq!(job().pull.unwrap()["state"], "MERGED");
        assert!(job().closed_at_ms.is_some());
    }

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
