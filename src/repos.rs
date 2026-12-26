use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// FIND_LIMIT bounds the repos one search names, so the answer can be read aloud.
const FIND_LIMIT: usize = 20;

/// Run runs a program with an argument list and a time limit, and returns its trimmed output.
/// A failure says what ran and the last lines it wrote to stderr.
pub fn run(program: &str, args: &[&str], cwd: &Path, limit: Duration) -> Result<String, String> {
    run_inner(program, args, cwd, limit, false)
}

/// The legacy Claude session discovery command must not inherit provider secrets either.
pub(crate) fn run_claude(
    program: &str,
    args: &[&str],
    cwd: &Path,
    limit: Duration,
) -> Result<String, String> {
    run_inner(program, args, cwd, limit, true)
}

fn run_inner(
    program: &str,
    args: &[&str],
    cwd: &Path,
    limit: Duration,
    claude: bool,
) -> Result<String, String> {
    let shown = format!("{program} {}", args.first().unwrap_or(&""));
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if claude {
        crate::sanitize_claude_environment(&mut command);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("{shown} could not start: {e}"))?;
    // The pipes are drained while it runs, so a chatty command cannot fill one and stall.
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("{shown}: {e}"))? {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{shown} took longer than {}s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    if !status.success() {
        let tail: Vec<&str> = err.trim().lines().rev().take(3).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        return Err(format!("{shown} failed: {}", tail.join(" ")));
    }
    Ok(out.trim().to_owned())
}

fn git(dir: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
    run("git", args, dir, limit)
}

/// Repo checks an `owner/name` and returns its two parts.
pub fn repo(text: &str) -> Result<(&str, &str), String> {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    match text.trim().split_once('/') {
        Some((owner, name)) if part(owner) && part(name) => Ok((owner, name)),
        _ => Err(format!("{text:?} is not a GitHub repository as owner/name")),
    }
}

/// Clone_path is where Covalent keeps its clone of a repo: `repos/<owner>/<name>`.
pub fn clone_path(data: &Path, owner: &str, name: &str) -> PathBuf {
    data.join("repos").join(owner).join(name)
}

/// Worktree_path is where a coding Session works: `worktrees/<owner>/<repo>/<session>`.
pub fn worktree_path(data: &Path, owner: &str, name: &str, session: &str) -> PathBuf {
    data.join("worktrees").join(owner).join(name).join(session)
}

/// Find lists clones in the area and GitHub repos that match `query`: the user's own first,
/// private ones included, then public ones. GitHub is asked through `gh`.
pub fn find(data: &Path, query: &str) -> Value {
    let query = query.trim().to_lowercase();
    let matches = |repo: &str| query.is_empty() || repo.to_lowercase().contains(&query);
    let mut rows: Vec<Value> = Vec::new();
    let mut add = |full: String, private: Option<bool>, description: &str| {
        if rows.len() < FIND_LIMIT && !rows.iter().any(|r| r["repo"] == full.as_str()) {
            let cloned = repo(&full)
                .map(|(owner, name)| clone_path(data, owner, name).join(".git").exists())
                .unwrap_or(false);
            rows.push(json!({"repo": full, "private": private, "cloned": cloned, "description": description}));
        }
    };
    for owner in entries(&data.join("repos")) {
        for name in entries(&data.join("repos").join(&owner)) {
            let full = format!("{owner}/{name}");
            if matches(&full) {
                add(full, None, "");
            }
        }
    }
    let mut problems = Vec::new();
    let home = data.to_path_buf();
    let fields = ["--json", "nameWithOwner,isPrivate,description"];
    match run(
        "gh",
        &[&["repo", "list", "--limit", "1000"][..], &fields].concat(),
        &home,
        Duration::from_secs(30),
    ) {
        Ok(text) => {
            for row in serde_json::from_str::<Vec<Value>>(&text).unwrap_or_default() {
                let full = row["nameWithOwner"].as_str().unwrap_or("");
                if matches(full) {
                    add(
                        full.into(),
                        row["isPrivate"].as_bool(),
                        row["description"].as_str().unwrap_or(""),
                    );
                }
            }
        }
        Err(e) => problems.push(e),
    }
    if !query.is_empty() {
        let search = [
            "search",
            "repos",
            &query,
            "--limit",
            "10",
            "--json",
            "fullName,isPrivate,description",
        ];
        match run("gh", &search, &home, Duration::from_secs(30)) {
            Ok(text) => {
                for row in serde_json::from_str::<Vec<Value>>(&text).unwrap_or_default() {
                    let full = row["fullName"].as_str().unwrap_or("");
                    add(
                        full.into(),
                        row["isPrivate"].as_bool(),
                        row["description"].as_str().unwrap_or(""),
                    );
                }
            }
            Err(e) => problems.push(e),
        }
    }
    json!({"repos": rows, "problems": problems})
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// Cloning is held while the clone at `path` is made, so that it is made once. Clones of other
/// repos do not wait for it.
fn cloning(path: &Path) -> Arc<Mutex<()>> {
    static CLONING: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
        LazyLock::new(Mutex::default);
    let mut all = CLONING.lock().unwrap_or_else(PoisonError::into_inner);
    all.entry(path.to_owned()).or_default().clone()
}

/// Clone makes Covalent's clone of a repo if there is none, and returns its default branch.
pub fn clone(data: &Path, text: &str) -> Result<Value, String> {
    let (owner, name) = repo(text)?;
    let path = clone_path(data, owner, name);
    // Several sessions can be the first in a repo. The others wait for its clone and use it.
    let cloning = cloning(&path);
    let _cloning = cloning.lock().unwrap_or_else(PoisonError::into_inner);
    let existed = path.join(".git").exists();
    if !existed {
        let parent = path.parent().unwrap();
        std::fs::create_dir_all(parent).map_err(|e| format!("make {}: {e}", parent.display()))?;
        let full = format!("{owner}/{name}");
        run(
            "gh",
            &["repo", "clone", &full, path.to_str().unwrap()],
            parent,
            Duration::from_secs(600),
        )?;
    }
    // An empty repository clones successfully without an origin/HEAD. Once its first
    // commit is pushed, fetch and discover that HEAD instead of leaving the clone stuck.
    let branch = match default_branch(&path) {
        Ok(branch) => branch,
        Err(_) => {
            git(
                &path,
                &["fetch", "--quiet", "origin"],
                Duration::from_secs(300),
            )?;
            git(&path, &["remote", "set-head", "origin", "--auto"], Duration::from_secs(30))
                .map_err(|e| format!("cannot determine the default branch of {owner}/{name}; check that the remote has a commit and a default branch: {e}"))?;
            default_branch(&path)?
        }
    };
    Ok(
        json!({"repo": format!("{owner}/{name}"), "default_branch": branch, "already_cloned": existed}),
    )
}

/// Default_branch names the branch the clone's origin points HEAD at.
pub fn default_branch(clone: &Path) -> Result<String, String> {
    let head = git(
        clone,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        Duration::from_secs(10),
    )?;
    Ok(head.strip_prefix("origin/").unwrap_or(&head).to_owned())
}

/// Add_worktree fetches the repo, cloning it first if needed, and makes a worktree on a new
/// branch `session` from the default branch. It returns the worktree's path.
pub fn add_worktree(data: &Path, text: &str, session: &str) -> Result<PathBuf, String> {
    let (owner, name) = repo(text)?;
    clone(data, text)?;
    let clone = clone_path(data, owner, name);
    let path = worktree_path(data, owner, name, session);
    if path.exists() {
        return Err(format!(
            "{owner}/{name} already has a session named {session}"
        ));
    }
    git(
        &clone,
        &["fetch", "--quiet", "origin"],
        Duration::from_secs(300),
    )?;
    // Ask the remote about this one name instead of pruning: other sessions' worktrees share
    // this clone, and `facts` needs their remote branches after a merge deletes them on GitHub.
    let heads = git(
        &clone,
        &[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/{session}"),
        ],
        Duration::from_secs(60),
    )?;
    if !heads.trim().is_empty() {
        return Err(format!(
            "{owner}/{name} already has a remote branch named {session}; choose another session name"
        ));
    }
    // An earlier branch of this name is gone from the remote; it must not make the new one look pushed.
    let _ = git(
        &clone,
        &[
            "update-ref",
            "-d",
            &format!("refs/remotes/origin/{session}"),
        ],
        Duration::from_secs(10),
    );
    // Fetch updates remote branches but does not refresh origin/HEAD when the
    // repository changes its default branch. Keep the previous value if the
    // remote cannot advertise a HEAD (for example, an offline local mirror).
    let _ = git(
        &clone,
        &["remote", "set-head", "origin", "--auto"],
        Duration::from_secs(30),
    );
    let base = format!("origin/{}", default_branch(&clone)?);
    std::fs::create_dir_all(path.parent().unwrap())
        .map_err(|e| format!("make the worktree's folder: {e}"))?;
    // No tracking: the branch's upstream is set when it is first pushed, not to the base.
    git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "--no-track",
            "-b",
            session,
            path.to_str().unwrap(),
            &base,
        ],
        Duration::from_secs(120),
    )?;
    Ok(path)
}

/// Remove_worktree takes back a worktree and its branch that no Session ever used.
pub fn remove_worktree(data: &Path, text: &str, session: &str) {
    let Ok((owner, name)) = repo(text) else {
        return;
    };
    let clone = clone_path(data, owner, name);
    let path = worktree_path(data, owner, name, session);
    let limit = Duration::from_secs(60);
    let _ = git(
        &clone,
        &["worktree", "remove", "--force", path.to_str().unwrap()],
        limit,
    );
    let _ = git(&clone, &["branch", "-D", session], limit);
}

/// Facts reads what git knows about a coding Session's worktree: its branch, uncommitted
/// files, commits beyond the default branch, whether it is pushed, and its pull request.
pub fn facts(worktree: &Path) -> Value {
    let limit = Duration::from_secs(10);
    let Ok(branch) = git(worktree, &["rev-parse", "--abbrev-ref", "HEAD"], limit) else {
        return Value::Null;
    };
    // Detached HEAD is not a branch; origin/HEAD names the remote default,
    // not a pushed branch named HEAD.
    let branch = (branch != "HEAD").then_some(branch);
    let changed = git(worktree, &["status", "--porcelain"], limit)
        .map(|s| s.lines().count())
        .unwrap_or(0);
    let ahead = default_branch(worktree)
        .and_then(|base| {
            git(
                worktree,
                &["rev-list", "--count", &format!("origin/{base}..HEAD")],
                limit,
            )
        })
        .ok()
        .and_then(|n| n.parse::<u64>().ok());
    let remote = branch.as_ref().map(|b| format!("refs/remotes/origin/{b}"));
    let pushed = remote.as_ref().map(|remote| {
        git(
            worktree,
            &["rev-parse", "--verify", "--quiet", remote],
            limit,
        )
        .is_ok()
    });
    let unpushed = (pushed == Some(true))
        .then(|| {
            let remote = remote.as_ref()?;
            git(
                worktree,
                &["rev-list", "--count", &format!("{remote}..HEAD")],
                limit,
            )
            .ok()
        })
        .flatten()
        .and_then(|n| n.parse::<u64>().ok());
    // Only a pushed branch can have a pull request, so an unpushed one never asks GitHub.
    let pull_request = (pushed == Some(true))
        .then(|| {
            let text = run(
                "gh",
                &[
                    "pr",
                    "view",
                    branch.as_deref()?,
                    "--json",
                    "url,state,number,title",
                ],
                worktree,
                Duration::from_secs(20),
            )
            .ok()?;
            serde_json::from_str::<Value>(&text).ok()
        })
        .flatten();
    json!({
        "branch": branch,
        "uncommitted_files": changed,
        "commits_ahead_of_default_branch": ahead,
        "pushed": pushed,
        "commits_not_pushed": unpushed,
        "pull_request": pull_request,
    })
}

/// Pull_request_of is the pull request of the branch a worktree is on. It takes no locks, as a
/// session may be using git there. Only a pushed branch can have one.
pub(crate) fn pull_request_of(worktree: &Path) -> Option<Value> {
    let limit = Duration::from_secs(10);
    let branch = git(worktree, &["rev-parse", "--abbrev-ref", "HEAD"], limit).ok()?;
    let remote = format!("refs/remotes/origin/{branch}");
    if branch == "HEAD"
        || git(
            worktree,
            &["rev-parse", "--verify", "--quiet", &remote],
            limit,
        )
        .is_err()
    {
        return None;
    }
    read_pull_request(&branch, worktree)
}

/// Pull_request_at reads a pull request by its address, whether or not its worktree still exists.
pub(crate) fn pull_request_at(url: &str) -> Option<Value> {
    read_pull_request(url, &std::env::temp_dir())
}

/// Merge_pull_request merges a pull request the way its repository does by default, if its
/// branch still ends at `head`, the commit that was looked at.
pub(crate) fn merge_pull_request(url: &str, head: &str) -> Result<(), String> {
    let repository = url.split("/pull/").next().unwrap_or(url);
    let dir = std::env::temp_dir();
    let fields =
        "viewerDefaultMergeMethod,mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed";
    let ways = ["repo", "view", repository, "--json", fields];
    let ways = run("gh", &ways, &dir, Duration::from_secs(20)).map_err(gh_words)?;
    let how = merge_way(&serde_json::from_str(&ways).unwrap_or_default());
    let args = ["pr", "merge", url, how, "--match-head-commit", head];
    run("gh", &args, &dir, Duration::from_secs(60))
        .map(|_| ())
        .map_err(gh_words)
}

/// Merge_way is how `gh` is told to merge in a repository: its default way, or another if it
/// does not allow that one.
fn merge_way(repository: &Value) -> &'static str {
    let ways = [
        ("SQUASH", "squashMergeAllowed", "--squash"),
        ("MERGE", "mergeCommitAllowed", "--merge"),
        ("REBASE", "rebaseMergeAllowed", "--rebase"),
    ];
    let default = repository["viewerDefaultMergeMethod"]
        .as_str()
        .unwrap_or("MERGE");
    let allowed = |way: &&(&str, &str, &str)| repository[way.1] != false;
    let chosen = ways.iter().filter(allowed).find(|way| way.0 == default);
    let chosen = chosen.or_else(|| ways.iter().find(|way| repository[way.1] == true));
    chosen.map_or("--merge", |way| way.2)
}

/// Gh_words leaves what GitHub said of an error of `run`, without the command that ran.
fn gh_words(error: String) -> String {
    let said = error.split_once(" failed: ").map(|(_, said)| said.trim());
    said.filter(|said| !said.is_empty())
        .map_or(error.clone(), str::to_owned)
}

fn read_pull_request(which: &str, dir: &Path) -> Option<Value> {
    let fields = "url,state,number,title,headRefOid,baseRefName,isDraft,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup,createdAt,updatedAt";
    let args = ["pr", "view", which, "--json", fields];
    let text = run("gh", &args, dir, Duration::from_secs(20)).ok()?;
    Some(describe_pull_request(&serde_json::from_str(&text).ok()?))
}

/// Describe_pull_request says in one word how a pull request stands, and counts its checks. Two
/// things are for Covalent only: when GitHub last saw a change to it, and whether GitHub is still
/// working out if it can be merged.
fn describe_pull_request(pr: &Value) -> Value {
    // GitHub lists every run of a check; only the latest of each counts.
    let mut checks: std::collections::BTreeMap<(&str, &str), &Value> = Default::default();
    for check in pr["statusCheckRollup"].as_array().into_iter().flatten() {
        let text = |key: &str| check[key].as_str().unwrap_or("");
        let name = if text("name").is_empty() {
            text("context")
        } else {
            text("name")
        };
        let latest = checks.entry((text("workflowName"), name)).or_insert(check);
        if text("startedAt") >= latest["startedAt"].as_str().unwrap_or("") {
            *latest = check;
        }
    }
    let (mut passed, mut running, mut failing) = (0, 0, Vec::new());
    for ((_, name), check) in checks {
        let text = |key: &str| check[key].as_str().unwrap_or("");
        let outcome = match (text("state"), text("status")) {
            ("", "COMPLETED") => text("conclusion"),
            ("", _) => "PENDING",
            (state, _) => state,
        };
        match outcome {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => passed += 1,
            "PENDING" | "EXPECTED" => running += 1,
            _ => failing.push(name),
        }
    }
    let text = |key: &str| pr[key].as_str().unwrap_or("");
    let status = match text("state") {
        "MERGED" => "merged",
        "CLOSED" => "closed",
        _ if text("mergeable") == "CONFLICTING" => "conflicts",
        _ if !failing.is_empty() => "failing",
        _ if running > 0 => "running",
        _ if pr["isDraft"] == true => "draft",
        _ if text("reviewDecision") == "CHANGES_REQUESTED" => "changes",
        _ if text("reviewDecision") == "REVIEW_REQUIRED" => "review",
        _ if matches!(text("mergeStateStatus"), "CLEAN" | "HAS_HOOKS") => "ready",
        _ if text("mergeStateStatus") == "BEHIND" => "behind",
        _ => "open",
    };
    json!({
        "url": pr["url"], "number": pr["number"], "title": pr["title"], "state": pr["state"],
        "head": pr["headRefOid"], "base": pr["baseRefName"],
        "status": status, "passed": passed, "running": running, "failing": failing,
        "changed_at": text("updatedAt").max(text("createdAt")),
        "unsure": text("state") == "OPEN"
            && (text("mergeable") == "UNKNOWN" || text("mergeStateStatus") == "UNKNOWN"),
    })
}

/// A file changed in a job's worktree.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct FileChange {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    pub patch: Option<String>,
}

// Drain output without accumulating an unbounded diff. Git is also time limited: worktrees
// and their contents are controlled by the session, not by the server.
fn changes_git(
    dir: &Path,
    args: &[&str],
    cap: usize,
    diff_exit: bool,
) -> Result<(Vec<u8>, bool), String> {
    let mut child = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_PAGER", "cat")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start git: {e}"))?;
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut result = Vec::new();
        let mut buf = [0; 8192];
        let mut cut = false;
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 {
                break;
            }
            let keep = n.min(cap.saturating_sub(result.len()));
            result.extend_from_slice(&buf[..keep]);
            cut |= keep != n;
        }
        (result, cut)
    });
    let end = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(format!("Could not read worktree changes: {result:?}"));
            }
        }
    };
    let output = reader
        .join()
        .map_err(|_| "Could not read git output".to_string())?;
    if !status.success() && !(diff_exit && status.code() == Some(1)) {
        return Err("Git could not read worktree changes".into());
    }
    Ok(output)
}

/// What the worktree has beyond the default branch, committed or not, new files included,
/// and whether files were left out.
#[allow(dead_code)]
pub fn changes(worktree: &Path) -> Result<(Vec<FileChange>, bool), String> {
    let branch = default_branch(worktree)?;
    let (base, cut) = changes_git(
        worktree,
        &[
            "merge-base",
            "HEAD",
            &format!("refs/remotes/origin/{branch}"),
        ],
        1024,
        false,
    )?;
    if cut {
        return Err("Invalid merge base".into());
    }
    let base = std::str::from_utf8(&base)
        .map_err(|_| "Invalid merge base")?
        .trim();
    let (stats, cut) = changes_git(
        worktree,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--numstat",
            "-z",
            base,
            "--",
        ],
        16 * 1024 * 1024,
        false,
    )?;
    if cut {
        return Err("Too many worktree changes to inspect".into());
    }
    let mut files = Vec::new();
    for entry in stats.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let mut parts = entry.splitn(3, |b| *b == b'\t');
        let added = parts.next().ok_or("Invalid git statistics")?;
        let removed = parts.next().ok_or("Invalid git statistics")?;
        let path = parts.next().ok_or("Invalid git statistics")?;
        let path = std::str::from_utf8(path)
            .map_err(|_| "A changed path is not UTF-8")?
            .to_owned();
        let binary = added == b"-" || removed == b"-";
        let parse = |b: &[u8]| -> Result<u64, String> {
            std::str::from_utf8(b)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| "Invalid git statistics".into())
        };
        files.push(FileChange {
            path,
            added: if binary { 0 } else { parse(added)? },
            removed: if binary { 0 } else { parse(removed)? },
            patch: None,
        });
    }
    let (untracked, cut) = changes_git(
        worktree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        16 * 1024 * 1024,
        false,
    )?;
    if cut {
        return Err("Too many untracked files to inspect".into());
    }
    let mut new_paths = Vec::new();
    for path in untracked.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let path = std::str::from_utf8(path)
            .map_err(|_| "An untracked path is not UTF-8")?
            .to_owned();
        new_paths.push(path.clone());
        files.push(FileChange {
            path,
            added: 0,
            removed: 0,
            patch: None,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let more = files.len() > 100;
    files.truncate(100);
    for file in &mut files {
        if new_paths.contains(&file.path) {
            untracked_change(worktree, file)?;
            continue;
        }
        // A binary numstat has no patch. Git's output is bounded even for large diffs.
        let (bytes, cut) = changes_git(
            worktree,
            &[
                "--literal-pathspecs",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--no-color",
                base,
                "--",
                &file.path,
            ],
            65_536 + 16_384,
            false,
        )?;
        if let Some(start) = bytes.windows(4).position(|w| w == b"\n@@ ") {
            let patch = &bytes[start + 1..];
            if !cut && patch.len() <= 65_536 {
                file.patch = String::from_utf8(patch.to_vec()).ok();
            }
        }
    }
    Ok((files, more))
}

fn untracked_change(worktree: &Path, change: &mut FileChange) -> Result<(), String> {
    let path = worktree.join(&change.path);
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|e| format!("Could not inspect {}: {e}", change.path))?;
    let mut bytes = Vec::new();
    if metadata.file_type().is_symlink() {
        let target =
            std::fs::read_link(&path).map_err(|e| format!("Could not read symlink: {e}"))?;
        bytes.extend_from_slice(target.to_string_lossy().as_bytes());
    } else if metadata.is_file() {
        use std::io::BufReader;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        // O_NOFOLLOW prevents a replacement symlink from exposing its target.
        #[cfg(target_os = "linux")]
        options.custom_flags(0x20000);
        #[cfg(target_os = "macos")]
        options.custom_flags(0x100);
        let file = options
            .open(&path)
            .map_err(|e| format!("Could not read {}: {e}", change.path))?;
        let mut reader = BufReader::new(file);
        let end = Instant::now() + Duration::from_secs(5);
        let mut buf = [0; 8192];
        let mut lines = 0u64;
        let mut total = 0u64;
        let mut last = 0;
        let mut binary = false;
        loop {
            if Instant::now() >= end {
                return Err("Reading an untracked file took too long".into());
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Could not read {}: {e}", change.path))?;
            if n == 0 {
                break;
            }
            if total < 8000 && buf[..n.min(8000 - total as usize)].contains(&0) {
                binary = true;
            }
            lines += buf[..n].iter().filter(|&&b| b == b'\n').count() as u64;
            total += n as u64;
            last = buf[n - 1];
            if bytes.len() <= 65_536 {
                let keep = n.min(65_537 - bytes.len());
                bytes.extend_from_slice(&buf[..keep]);
            }
        }
        if binary {
            return Ok(());
        }
        change.added = lines + u64::from(total > 0 && last != b'\n');
        if total > 65_536 {
            return Ok(());
        }
    } else {
        return Ok(());
    }
    if metadata.file_type().is_symlink() {
        change.added = u64::from(!bytes.is_empty());
    }
    if bytes.is_empty() {
        return Ok(());
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(());
    };
    let mut patch = format!("@@ -0,0 +1,{} @@\n", change.added);
    for line in text.split_inclusive('\n') {
        patch.push('+');
        patch.push_str(line);
        if !line.ends_with('\n') {
            patch.push_str("\n\\ No newline at end of file\n");
        }
        if patch.len() > 65_536 {
            return Ok(());
        }
    }
    change.patch = Some(patch);
    Ok(())
}

#[cfg(test)]
mod changes_tests {
    use super::*;

    #[test]
    fn a_pull_request_is_described_by_what_holds_it_up() {
        let check = |name: &str, conclusion: &str, at: &str| {
            json!({"name": name, "workflowName": "CI", "startedAt": at, "conclusion": conclusion,
                "status": if conclusion.is_empty() { "IN_PROGRESS" } else { "COMPLETED" }})
        };
        let pr = |merge: &str, checks: Value| {
            json!({"url": "u", "number": 7, "title": "t", "state": "OPEN", "isDraft": false,
                "mergeable": "MERGEABLE", "mergeStateStatus": merge, "reviewDecision": "", "statusCheckRollup": checks})
        };
        let old = check("macOS", "FAILURE", "2026-01-01T00:00:00Z");
        let again = check("macOS", "", "2026-01-01T01:00:00Z");
        let linux = check("Linux", "SUCCESS", "2026-01-01T00:00:00Z");
        let bench = json!({"context": "bench", "state": "SUCCESS"});
        let said = describe_pull_request(&pr("BLOCKED", json!([again, old, linux, bench])));
        assert_eq!(
            (&said["status"], &said["passed"], &said["running"]),
            (&json!("running"), &json!(2), &json!(1))
        );
        let said = describe_pull_request(&pr("BLOCKED", json!([old, linux])));
        assert_eq!(
            (&said["status"], &said["failing"]),
            (&json!("failing"), &json!(["macOS"]))
        );
        assert_eq!(
            describe_pull_request(&pr("CLEAN", json!([linux])))["status"],
            "ready"
        );
        let mut merged = pr("UNKNOWN", json!([]));
        merged["state"] = json!("MERGED");
        assert_eq!(describe_pull_request(&merged)["status"], "merged");
    }

    #[test]
    fn sessions_that_are_first_in_a_repo_at_once_share_one_clone() {
        use std::os::unix::fs::PermissionsExt;
        let name =
            "repos::changes_tests::sessions_that_are_first_in_a_repo_at_once_share_one_clone";
        let Some(root) = crate::coding::tests::isolated(name) else {
            return;
        };
        let (seed, bin) = (root.join("seed"), root.join("bin"));
        fs::create_dir_all(&seed).unwrap();
        fs::create_dir_all(&bin).unwrap();
        git_at(&seed, &["init", "-q", "-b", "main"]);
        git_at(&seed, &["commit", "-q", "--allow-empty", "-m", "first"]);
        // Like the real one, it refuses a folder that has something in it, and takes a while.
        let gh = format!(
            "#!/bin/sh\n[ ! -e \"$4\" ] || {{ echo \"destination path already exists\" >&2; exit 1; }}\n\
             mkdir \"$4\"; echo once >> '{}'; sleep 0.3; exec git clone -q '{}' \"$4\"\n",
            root.join("clones").display(),
            seed.display()
        );
        fs::write(bin.join("gh"), gh).unwrap();
        fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
        // This process is the test's own.
        let path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{path}", bin.display()));

        let data = root.join("fresh");
        let made: Vec<_> = std::thread::scope(|scope| {
            let all: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| clone(&data, "me/new")))
                .collect();
            all.into_iter().map(|one| one.join().unwrap()).collect()
        });
        for one in &made {
            assert_eq!(one.as_ref().unwrap()["default_branch"], "main");
        }
        let first = |one: &&Result<Value, String>| one.as_ref().unwrap()["already_cloned"] == false;
        assert_eq!(made.iter().filter(first).count(), 1);
        assert_eq!(fs::read_to_string(root.join("clones")).unwrap(), "once\n");
    }

    #[test]
    fn a_pull_request_is_merged_in_a_way_its_repository_allows() {
        let repository = |default: &str, merge: bool, squash: bool, rebase: bool| {
            json!({"viewerDefaultMergeMethod": default, "mergeCommitAllowed": merge,
                "squashMergeAllowed": squash, "rebaseMergeAllowed": rebase})
        };
        assert_eq!(
            merge_way(&repository("SQUASH", true, true, true)),
            "--squash"
        );
        assert_eq!(
            merge_way(&repository("REBASE", true, true, true)),
            "--rebase"
        );
        assert_eq!(
            merge_way(&repository("MERGE", false, true, true)),
            "--squash"
        );
        assert_eq!(
            merge_way(&repository("SQUASH", false, false, true)),
            "--rebase"
        );
        assert_eq!(merge_way(&json!({})), "--merge");
        assert_eq!(
            gh_words("gh pr failed: Pull request is not mergeable".into()),
            "Pull request is not mergeable"
        );
        assert_eq!(gh_words("gh took too long".into()), "gh took too long");
    }

    #[test]
    fn github_not_knowing_yet_whether_it_can_merge_is_told_apart() {
        let pr = |mergeable: &str, state: &str| {
            describe_pull_request(&json!({"url": "u", "number": 7, "state": state,
                "mergeable": mergeable, "mergeStateStatus": "CLEAN", "statusCheckRollup": [],
                "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-02T00:00:00Z"}))
        };
        assert_eq!(pr("UNKNOWN", "OPEN")["unsure"], true);
        assert_eq!(pr("MERGEABLE", "OPEN")["unsure"], false);
        assert_eq!(pr("UNKNOWN", "MERGED")["unsure"], false);
        assert_eq!(
            pr("MERGEABLE", "OPEN")["changed_at"],
            "2026-01-02T00:00:00Z"
        );
    }

    use std::fs;

    fn git_at(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn changes_cover_worktree_and_merge_base_without_touching_index() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        git_at(dir, &["init", "-b", "main"]);
        git_at(dir, &["config", "user.email", "test@example.com"]);
        git_at(dir, &["config", "user.name", "Test"]);
        fs::write(dir.join("base"), "before\n").unwrap();
        git_at(dir, &["add", "."]);
        git_at(dir, &["commit", "-m", "base"]);
        git_at(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_at(
            dir,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git_at(dir, &["checkout", "-b", "job"]);
        fs::write(dir.join("committed"), "committed\n").unwrap();
        git_at(dir, &["add", "."]);
        git_at(dir, &["commit", "-m", "job"]);
        git_at(dir, &["checkout", "main"]);
        fs::write(dir.join("upstream"), "upstream\n").unwrap();
        git_at(dir, &["add", "."]);
        git_at(dir, &["commit", "-m", "upstream"]);
        git_at(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git_at(dir, &["checkout", "job"]);
        fs::write(dir.join("base"), "after\n").unwrap();
        git_at(dir, &["add", "base"]);
        fs::write(dir.join("base"), "after\nmore\n").unwrap();
        fs::write(dir.join("a space é"), "new\nline\n").unwrap();
        fs::write(dir.join("binary"), b"\0binary").unwrap();
        fs::write(dir.join("large"), "line\n".repeat(20_000)).unwrap();
        fs::write(dir.join(".gitignore"), "ignored\n").unwrap();
        fs::write(dir.join("ignored"), "ignored").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", dir.join("link")).unwrap();
        let index = fs::read(dir.join(".git/index")).unwrap();
        let (files, more) = changes(dir).unwrap();
        assert!(!more);
        assert_eq!(index, fs::read(dir.join(".git/index")).unwrap());
        let get = |name: &str| files.iter().find(|f| f.path == name).unwrap();
        assert_eq!((get("base").added, get("base").removed), (2, 1));
        assert!(get("base").patch.as_ref().unwrap().starts_with("@@"));
        assert_eq!(get("committed").added, 1);
        assert_eq!(get("a space é").added, 2);
        assert!(get("a space é").patch.as_ref().unwrap().contains("+line"));
        assert_eq!(get("binary").added, 0);
        assert!(get("binary").patch.is_none());
        assert_eq!(get("large").added, 20_000);
        assert!(get("large").patch.is_none());
        assert!(!files
            .iter()
            .any(|f| f.path == "upstream" || f.path == "ignored"));
        #[cfg(unix)]
        assert!(!get("link").patch.as_ref().unwrap().contains("root:"));
        for i in 0..105 {
            fs::write(dir.join(format!("extra{i:03}")), "x\n").unwrap();
        }
        let (files, more) = changes(dir).unwrap();
        assert!(more);
        assert_eq!(files.len(), 100);
    }
}
