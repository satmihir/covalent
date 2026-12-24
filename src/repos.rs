use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

/// Clone makes Covalent's clone of a repo if there is none, and returns its default branch.
pub fn clone(data: &Path, text: &str) -> Result<Value, String> {
    let (owner, name) = repo(text)?;
    let path = clone_path(data, owner, name);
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
