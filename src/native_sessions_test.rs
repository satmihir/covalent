use super::*;
use crate::store::Store;
use reagent::session_api::HostToolCall;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use tempfile::TempDir;

const FAKE: &str = r#"#!/bin/sh
set -eu
case "$*" in
  '--help') printf 'Usage: claude [options] [prompt]\n  --bg  Background\n  --name <name>  Name\n  --model <model>  Model\n  --effort <level>  Effort\n  --settings <json>  Settings\n  --resume [value]  Resume\n  --fork-session  Copy\n  --no-session-persistence  Unsaved\n';;
  'agents --help') printf 'Usage: claude agents [options]\n  --json  JSON\n  --all  All\n';;
  'stop --help') printf 'Usage: claude stop [options] <id>\n';;
  'auth status --help') printf 'Usage: claude auth status [options]\n  --json  JSON\n';;
  'auth status'|'auth status --json')
    if [ -f "$HOME/delay-auth" ]; then
      echo waiting > "$HOME/auth-waiting"
      for i in $(seq 1 100); do
        if [ -f "$HOME/auth-go" ]; then break; fi
        sleep .02
      done
    fi
    cat "$HOME/auth";;
  'agents --json --all')
    if [ ! -f "$HOME/entry" ]; then printf '[]'; exit 0; fi
    IFS= read -r label < "$HOME/entry"
    cwd=$(cat "$HOME/cwd")
    id=$(cat "$HOME/id")
    status=$(cat "$HOME/state")
    if [ -f "$HOME/pause-second-observation" ]; then
      if [ -f "$HOME/first-stop-observation" ]; then
        echo waiting > "$HOME/stop-observation-waiting"
        for i in $(seq 1 200); do
          if [ -f "$HOME/stop-observation-go" ]; then break; fi
          sleep .02
        done
      else echo seen > "$HOME/first-stop-observation"; fi
    fi
    if [ -f "$HOME/replace-on-second-observation" ]; then
      if [ -f "$HOME/first-observation" ]; then id=feedface
      else echo seen > "$HOME/first-observation"; fi
    fi
    uuid=
    if [ -f "$HOME/uuid" ]; then uuid=$(printf '"sessionId":"%s",' "$(cat "$HOME/uuid")"); fi
    if [ "$status" = stopped ]; then
      printf '[{%s"id":"%s","name":"%s","cwd":"%s","kind":"background"}]' "$uuid" "$id" "$label" "$cwd"
    else
      printf '[{%s"id":"%s","name":"%s","cwd":"%s","kind":"background","status":"%s","pid":25' "$uuid" "$id" "$label" "$cwd" "$status"
      cat "$HOME/extra"
      printf ']'
    fi;;
  --bg*)
    printf '%s\n' launch >> "$HOME/calls"
    if [ ! -f "$HOME/trusted" ]; then printf 'Workspace not trusted. Run `claude` in %s once and accept the trust prompt, then retry.\n' "$PWD" >&2; exit 1; fi
    printf '%s\000' "$@" > "$HOME/launch-argv"
    printf '%s\n' "$3" > "$HOME/label"
    printf '%s' "${11}" > "$HOME/prompt"
    pwd -P > "$HOME/cwd"
    printf 'busy' > "$HOME/state"
    if [ -f "$HOME/timeout" ]; then exec sleep 60; fi
    cp "$HOME/label" "$HOME/entry";;
  --resume*)
    echo resume >> "$HOME/calls"
    printf '%s\n' "$5" > "$HOME/message"
    printf 'busy' > "$HOME/state"
    printf 'backgrounded · %s\n' "$(cat "$HOME/id")";;
  -p*)
    echo ask >> "$HOME/calls"
    printf '{"is_error":false,"result":"It is running the tests."}';;
  'stop deadbeef')
    echo stop >> "$HOME/calls"
    if [ -f "$HOME/pause-dispatched-stop" ]; then
      for i in $(seq 1 200); do
        if [ -f "$HOME/dispatched-stop-go" ]; then break; fi
        sleep .02
      done
    fi
    if [ -f "$HOME/stop-error" ]; then exit 1; fi
    if [ -f "$HOME/stop-no-effect" ]; then exit 0; fi
    printf 'stopped' > "$HOME/state";;
  *) exit 22;;
esac
"#;

const GOOD_AUTH: &str = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max","email":"private@example.invalid"}"#;

pub(crate) struct Fixture {
    _root: TempDir,
    pub(crate) data: PathBuf,
    home: PathBuf,
    cli: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let cli = root.path().join("claude");
        let data = root.path().join("data");
        let source = root.path().join("source");
        let clone = repos::clone_path(&data, "me", "repo");
        for dir in [&home, &source, clone.parent().unwrap()] {
            fs::create_dir_all(dir).unwrap();
        }
        git(&source, &["init", "--initial-branch=main"]);
        git(
            &source,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "test",
            ],
        );
        git(
            root.path(),
            &["clone", source.to_str().unwrap(), clone.to_str().unwrap()],
        );
        Store::open(&data.join("covalent.db")).unwrap();
        fs::write(&cli, FAKE).unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let this = Self {
            _root: root,
            data,
            home,
            cli,
        };
        this.write("auth", GOOD_AUTH);
        this.write("id", "deadbeef");
        this.write("extra", "}");
        this
    }

    pub(crate) fn write(&self, name: &str, data: &str) {
        fs::write(self.home.join(name), data).unwrap();
    }
    pub(crate) fn native(&self) -> Native {
        Native {
            data: self.data.clone(),
            cli: Ok(Cli::for_test(
                self.cli.clone(),
                self.home.clone(),
                Duration::from_secs(1),
            )),
            poll: Duration::from_millis(20),
        }
    }
    pub(crate) fn row(&self, native: &Native) -> NativeSession {
        native.find("ship-it").unwrap().pop().unwrap()
    }
    pub(crate) fn start(&self, native: &Native) -> Result<Value, String> {
        self.start_with(native, "Original task", &AtomicBool::new(false))
    }
    fn start_with(
        &self,
        native: &Native,
        task: &str,
        cancelled: &AtomicBool,
    ) -> Result<Value, String> {
        native
            .start("me/repo", "ship-it", task, "opus", "high", cancelled)
            .map(|(started, _)| started)
    }
    /// Record adds lines to the transcript Claude Code would keep for the session.
    fn record(&self, uuid: &str, lines: &[&str]) {
        use std::io::Write;
        let project = self.home.join(".claude/projects/-a-worktree");
        fs::create_dir_all(&project).unwrap();
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(project.join(format!("{uuid}.jsonl")))
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }
    pub(crate) fn calls(&self) -> String {
        fs::read_to_string(self.home.join("calls")).unwrap_or_default()
    }
    fn worktree(&self) -> PathBuf {
        repos::worktree_path(&self.data, "me", "repo", "ship-it")
    }
}

#[test]
fn session_start_forwards_exact_claude_5_6_launch_arguments() {
    let task = "Fix login.\nDo not open a pull request.";
    let prompt = format!("{task}\n\n{NOTE}");
    for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            let f = Fixture::new();
            f.write("trusted", "");
            let n = f.native();
            let coding = crate::coding::Coding::with_native_fixture(f.data.clone(), n.clone());
            let (started, _) = crate::tools::answer(
                &coding,
                &HostToolCall {
                    name: "session_start".into(),
                    arguments: json!({
                        "repo": "me/repo", "name": "ship-it", "task": task,
                        "backend": "claude-code", "model": model, "effort": effort,
                    }),
                    cancelled: Default::default(),
                },
            );
            assert!(started.ok, "{model}/{effort}: {}", started.message);
            assert_eq!(f.calls(), "launch\n", "{model}/{effort}");
            let session = f.row(&n);
            let argv = fs::read_to_string(f.home.join("launch-argv")).unwrap();
            let args: Vec<_> = argv.strip_suffix('\0').unwrap().split('\0').collect();
            assert_eq!(
                args,
                [
                    "--bg",
                    "--name",
                    &session.label,
                    "--model",
                    model,
                    "--effort",
                    effort,
                    "--settings",
                    r#"{"env":{"PATH":"/usr/bin:/bin:/usr/sbin:/sbin"}}"#,
                    "--",
                    &prompt,
                ],
                "{model}/{effort}"
            );
        }
    }
}

#[test]
fn trust_requires_exact_path_and_same_reservation_then_status_read_and_stop() {
    let f = Fixture::new();
    let n = f.native();
    let error = f.start(&n).unwrap_err();
    let reservation = f.row(&n);
    assert_eq!(reservation.phase, Phase::Trust, "{error}");
    assert!(error.contains(f.worktree().to_str().unwrap()));
    // Even after interactive trust, a retry cannot launch from a changed branch.
    f.write("trusted", "");
    let path = f.worktree();
    git(&path, &["switch", "--detach"]);
    assert!(f.start(&n).unwrap_err().contains("Cannot verify"));
    assert_eq!(f.calls(), "launch\n");
    git(&path, &["switch", "ship-it"]);
    let started = f.start(&n).unwrap();
    assert_eq!(started["session_id"], reservation.id);
    assert_eq!(f.row(&n).label, reservation.label);
    assert_eq!(started["state"], "working");
    f.write("state", "idle");
    let status = n.status(&f.row(&n)).unwrap();
    assert_eq!(status["state"], "waiting");
    assert_eq!(status["git"]["branch"], "ship-it");
    assert!(status["observed_at_ms"].is_number());
    assert!(status["note"]
        .as_str()
        .unwrap()
        .contains("not that the task is done"));
    assert!(n.read(&f.row(&n), None).unwrap_err().contains("nothing"));
    assert_eq!(f.calls(), "launch\nlaunch\n");
    let stopped = n.stop(&f.row(&n), &AtomicBool::new(false)).unwrap();
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(n.status(&f.row(&n)).unwrap()["state"], "stopped");
    assert!(n.stop(&f.row(&n), &AtomicBool::new(false)).is_err());
    assert_eq!(f.calls(), "launch\nlaunch\nstop\n");
}

#[test]
fn timeout_and_concurrent_start_do_not_duplicate_and_restart_reconciles() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.write("timeout", "");
    let b = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let start = || {
            b.wait();
            f.start(&n).unwrap_err()
        };
        let a = s.spawn(start);
        let c = s.spawn(start);
        let results = [a.join().unwrap(), c.join().unwrap()];
        assert!(
            results.iter().any(|e| e.contains("timed out")),
            "{results:?}"
        );
    });
    assert_eq!(f.calls(), "launch\n");
    let n = f.native();
    let launch = f.row(&n);
    assert_eq!(launch.phase, Phase::Launching);
    assert_eq!(n.status(&launch).unwrap()["state"], "launch_unresolved");
    assert!(f.start(&n).unwrap_err().contains("will not be relaunched"));
    // The supervisor may show up later, including after a Covalent restart.
    fs::copy(f.home.join("label"), f.home.join("entry")).unwrap();
    assert_eq!(n.status(&launch).unwrap()["phase"], "bound");
    assert_eq!(f.row(&n).cli_id.as_deref(), Some("deadbeef"));
    assert_eq!(f.calls(), "launch\n");
}

#[test]
fn never_stop_a_replacement_or_ambiguous_selector() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.start(&n).unwrap();
    f.write("id", "feedface");
    assert!(n.stop(&f.row(&n), &AtomicBool::new(false)).is_err());
    f.write("id", "deadbeef");
    f.write(
        "extra",
        r#"},{"id":"deadbeef00","cwd":"/other","kind":"interactive","name":"lookalike"}"#,
    );
    assert!(n.stop(&f.row(&n), &AtomicBool::new(false)).is_err());
    f.write("extra", "}");
    f.write("cwd", "/elsewhere");
    assert!(n.stop(&f.row(&n), &AtomicBool::new(false)).is_err());
    assert_eq!(f.calls(), "launch\n");
    fs::remove_file(f.home.join("entry")).unwrap();
    assert_eq!(n.status(&f.row(&n)).unwrap()["state"], "absent");
}

#[test]
fn disabled_auth_and_capability_fail_closed() {
    let f = Fixture::new();
    let mut n = f.native();
    n.cli = Err("disabled".into());
    assert_eq!(f.start(&n).unwrap_err(), "disabled");
    assert!(!f.worktree().exists());
    let n = f.native();
    f.write("auth", r#"{"loggedIn":true,"authMethod":"console","apiProvider":"firstParty","email":"private@example.invalid"}"#);
    let auth = f.start(&n).unwrap_err();
    assert!(
        auth.contains("subscription") && !auth.contains("private@example.invalid"),
        "{auth}"
    );
    assert_eq!(f.row(&n).phase, Phase::Ready);
    let mut conflicting: Value = serde_json::from_str(GOOD_AUTH).unwrap();
    conflicting["apiKeySource"] = json!("apiKeyHelper");
    f.write("auth", &conflicting.to_string());
    let auth = f.start(&n).unwrap_err();
    assert!(auth.contains("subscription") && !auth.contains("private@example.invalid"));
    fs::write(
        &f.cli,
        FAKE.replace("  --bg  Background", "  --other  Something else"),
    )
    .unwrap();
    let n = f.native();
    assert!(f.start(&n).unwrap_err().contains("background launch"));
    assert!(f.calls().is_empty());
}

#[test]
fn stale_trust_attempt_cannot_claim_a_new_revision() {
    let f = Fixture::new();
    let n = f.native();
    f.start(&n).unwrap_err();
    let first = f.row(&n);
    assert_eq!(first.phase, Phase::Trust);
    f.start(&n).unwrap_err();
    let second = f.row(&n);
    assert_eq!(second.phase, Phase::Trust);
    assert!(second.revision > first.revision);
    assert!(!n
        .db()
        .unwrap()
        .claim_launch(&first, first.launch_digest.as_deref().unwrap())
        .unwrap());
    assert_eq!(f.calls(), "launch\nlaunch\n");
}

#[test]
fn failed_explicit_stop_stays_unresolved_after_restart() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.start(&n).unwrap();
    f.write("stop-error", "");
    assert!(n
        .stop(&f.row(&n), &AtomicBool::new(false))
        .unwrap_err()
        .contains("stop is unresolved"));
    let n = f.native();
    let status = n.status(&f.row(&n)).unwrap();
    assert_eq!(status["state"], "stop_unresolved");
    assert!(n.stop(&f.row(&n), &AtomicBool::new(false)).is_err());
    assert_eq!(f.calls(), "launch\nstop\n");
}

#[test]
fn retry_after_restart_cannot_change_the_brief_or_pr_intent() {
    let f = Fixture::new();
    let n = f.native();
    let task = "Original task. Do not open a PR.";
    let start = |n: &Native, brief| f.start_with(n, brief, &AtomicBool::new(false));
    start(&n, task).unwrap_err();
    let reserved = f.row(&n);
    assert_eq!(reserved.phase, Phase::Trust);
    let n = f.native();
    f.write("trusted", "");
    for changed in [
        "Different task. Do not open a PR.",
        "Original task. Open a PR.",
    ] {
        assert!(start(&n, changed)
            .unwrap_err()
            .contains("different launch brief"));
    }
    assert_eq!(f.calls(), "launch\n");
    assert_eq!(start(&n, task).unwrap()["session_id"], reserved.id);
}

#[test]
fn concurrent_distinct_briefs_admit_one_dispatch_and_cannot_overwrite_its_binding() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    let barrier = std::sync::Barrier::new(2);
    let briefs = ["A. No PR.", "B. Open a PR."];
    let results = std::thread::scope(|s| {
        let run = |brief| {
            barrier.wait();
            f.start_with(&n, brief, &AtomicBool::new(false))
        };
        let a = s.spawn(move || run(briefs[0]));
        let b = s.spawn(move || run(briefs[1]));
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_ne!(results[0].is_ok(), results[1].is_ok(), "{results:?}");
    let winner = if results[0].is_ok() {
        briefs[0]
    } else {
        briefs[1]
    };
    let prompt = format!("{winner}\n\n{}", crate::coding::NOTE);
    assert_eq!(
        f.row(&n).launch_digest.unwrap(),
        launch_digest(&["me/repo", "ship-it", "opus", "high", &prompt])
    );
    assert_eq!(f.calls(), "launch\n");
}

#[test]
fn trust_retry_preserves_the_exact_note_from_an_older_reservation() {
    let f = Fixture::new();
    let n = f.native();
    f.start(&n).unwrap_err();
    let previous = format!("Original task\n\n{PREVIOUS_NOTE}");
    let digest = launch_digest(&["me/repo", "ship-it", "opus", "high", &previous]);
    rusqlite::Connection::open(f.data.join("covalent.db"))
        .unwrap()
        .execute(
            "UPDATE native_sessions SET launch_digest = ?1",
            [digest.as_slice()],
        )
        .unwrap();
    f.write("trusted", "");
    assert!(f
        .start_with(&n, "Different task", &AtomicBool::new(false))
        .unwrap_err()
        .contains("different launch brief"));
    f.start(&n).unwrap();
    assert_eq!(fs::read_to_string(f.home.join("prompt")).unwrap(), previous);
    assert_eq!(f.calls(), "launch\nlaunch\n");
}

#[test]
fn unbound_legacy_reservation_is_observable_but_not_retryable() {
    let f = Fixture::new();
    let n = f.native();
    f.start(&n).unwrap_err();
    let path = f.data.join("covalent.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("ALTER TABLE native_sessions DROP COLUMN launch_digest", [])
        .unwrap();
    Store::open(&path).unwrap();
    let n = f.native();
    assert!(f.row(&n).launch_digest.is_none());
    assert_eq!(n.status(&f.row(&n)).unwrap()["state"], "trust_required");
    f.write("trusted", "");
    assert!(f.start(&n).unwrap_err().contains("predates launch binding"));
    assert_eq!(f.calls(), "launch\n");
}

#[test]
fn cancelled_auth_preflight_never_launches_background_process() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.write("delay-auth", "");
    let flag = AtomicBool::new(false);
    std::thread::scope(|s| {
        let launch = s.spawn(|| f.start_with(&n, "Original task", &flag));
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while !f.home.join("auth-waiting").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(f.home.join("auth-waiting").exists());
        flag.store(true, Ordering::Release);
        f.write("auth-go", "");
        assert!(launch.join().unwrap().unwrap_err().contains("cancelled"));
    });
    assert!(f.calls().is_empty());
    assert_eq!(f.row(&n).phase, Phase::Ready);
    assert!(f.start(&n).is_ok());
}

#[test]
fn worktree_collision_releases_only_the_reservation() {
    let f = Fixture::new();
    let n = f.native();
    let existing = repos::add_worktree(&f.data, "me/repo", "ship-it").unwrap();
    fs::write(existing.join("keep-me"), "untouched").unwrap();
    let err = f.start(&n).unwrap_err();
    assert!(err.contains("released"), "{err}");
    assert!(n.find("ship-it").unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(existing.join("keep-me")).unwrap(),
        "untouched"
    );
    assert!(f.calls().is_empty());
}

#[test]
fn failed_fetch_does_not_strand_an_unused_session_name() {
    let f = Fixture::new();
    let n = f.native();
    let source = f._root.path().join("source");
    let moved = f._root.path().join("unavailable-source");
    fs::rename(&source, &moved).unwrap();
    let err = f.start(&n).unwrap_err();
    assert!(err.contains("fetch") && err.contains("released"), "{err}");
    assert!(n.find("ship-it").unwrap().is_empty());
    assert!(!f.worktree().exists());
    assert!(f.calls().is_empty());
    fs::rename(&moved, &source).unwrap();
    f.write("trusted", "");
    assert!(f.start(&n).is_ok());
}

#[test]
fn replacement_between_stop_observations_restores_bound_without_dispatch() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.start(&n).unwrap();
    f.write("replace-on-second-observation", "");
    assert!(n
        .stop(&f.row(&n), &AtomicBool::new(false))
        .unwrap_err()
        .contains("No Claude Code stop was dispatched"));
    assert_eq!(f.calls(), "launch\n");
    assert_eq!(f.row(&n).phase, Phase::Bound);
    fs::remove_file(f.home.join("replace-on-second-observation")).unwrap();
    assert_eq!(
        n.stop(&f.row(&n), &AtomicBool::new(false)).unwrap()["phase"],
        "stopped"
    );
}

#[test]
fn stop_exit_zero_without_inventory_confirmation_is_unresolved() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.start(&n).unwrap();
    f.write("stop-no-effect", "");
    let err = n.stop(&f.row(&n), &AtomicBool::new(false)).unwrap_err();
    assert!(err.contains("inventory did not confirm"), "{err}");
    assert_eq!(f.row(&n).phase, Phase::Stopping);
    assert_eq!(f.calls(), "launch\nstop\n");
}

#[test]
fn cancellation_during_second_stop_observation_restores_bound_without_dispatch() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.start(&n).unwrap();
    f.write("pause-second-observation", "");
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = scope.spawn(|| n.stop(&f.row(&n), &cancelled));
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while !f.home.join("stop-observation-waiting").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "second inventory check did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(f.row(&n).phase, Phase::Stopping);
        cancelled.store(true, Ordering::SeqCst);
        f.write("stop-observation-go", "");
        let err = stop.join().unwrap().unwrap_err();
        assert!(err.contains(STOP_CANCELLED), "{err}");
    });
    assert_eq!(f.calls(), "launch\n");
    assert_eq!(f.row(&n).phase, Phase::Bound);
    fs::remove_file(f.home.join("pause-second-observation")).unwrap();
    assert_eq!(
        n.stop(&f.row(&n), &AtomicBool::new(false)).unwrap()["phase"],
        "stopped"
    );
    assert_eq!(f.calls(), "launch\nstop\n");
}

#[test]
fn cancellation_after_stop_dispatch_does_not_restore_bound_on_uncertain_result() {
    let f = Fixture::new();
    let n = f.native();
    f.write("trusted", "");
    f.start(&n).unwrap();
    f.write("pause-dispatched-stop", "");
    f.write("stop-error", "");
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = scope.spawn(|| n.stop(&f.row(&n), &cancelled));
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while f.calls() != "launch\nstop\n" {
            assert!(
                std::time::Instant::now() < deadline,
                "stop command did not start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        cancelled.store(true, Ordering::SeqCst);
        f.write("dispatched-stop-go", "");
        assert!(stop
            .join()
            .unwrap()
            .unwrap_err()
            .contains("stop is unresolved"));
    });
    assert_eq!(f.row(&n).phase, Phase::Stopping);
    assert!(n.stop(&f.row(&n), &AtomicBool::new(false)).is_err());
    assert_eq!(f.calls(), "launch\nstop\n");
}

const UUID: &str = "deadbeef-0000-4000-8000-000000000001";
const FIRST_TURN: [&str; 5] = [
    r#"{"type":"user","message":{"content":"Original task"}}"#,
    r#"{"type":"assistant","effort":"high","message":{"id":"m1","model":"claude-opus-5-5","content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}],"usage":{"input_tokens":90,"output_tokens":10}}}"#,
    r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"Fixed the bug.\nOpened a pull request."}],"usage":{"input_tokens":10,"output_tokens":5}}}"#,
    r#"{"type":"pr-link","prUrl":"https://example.invalid/pull/7"}"#,
    r#"{"type":"system","subtype":"turn_duration"}"#,
];

fn started(f: &Fixture, n: &Native) -> (NativeSession, Begun) {
    f.write("trusted", "");
    f.write("uuid", UUID);
    let (_, begun) = n
        .start(
            "me/repo",
            "ship-it",
            "Original task",
            "opus",
            "high",
            &AtomicBool::new(false),
        )
        .unwrap();
    (f.row(n), begun)
}

fn ended(n: &Native, begun: &Begun) -> Option<Ended> {
    n.ended(
        &begun.run.session.session_id,
        begun.run.run_id.parse().unwrap(),
    )
}

#[test]
fn a_finished_turn_is_reported_from_the_transcript_and_a_follow_up_continues_the_session() {
    let f = Fixture::new();
    let n = f.native();
    let (session, begun) = started(&f, &n);
    assert_eq!(session.cli_id.as_deref(), Some(UUID));
    assert_eq!(
        (session.model.as_deref(), session.effort.as_deref()),
        (Some("opus"), Some("high"))
    );
    assert_eq!(n.list(5).unwrap().0[0]["state"], "working");
    assert!(n
        .send(&session, "More", &AtomicBool::new(false))
        .unwrap_err()
        .contains("still working"));

    f.record(UUID, &FIRST_TURN);
    f.write("state", "idle");
    let coding = crate::coding::Coding::with_native_fixture(f.data.clone(), n.clone());
    assert_eq!(
        coding.ended(&begun),
        Some(Ended {
            outcome: Outcome::Completed,
            text: "Claude Code session ship-it reports: Fixed the bug.".into(),
            reply: Some("Fixed the bug.\nOpened a pull request.".into()),
        })
    );
    let status = n.status(&session).unwrap();
    assert_eq!(status["state"], "waiting");
    assert_eq!(
        status["last_reply"],
        "Fixed the bug.\nOpened a pull request."
    );
    assert_eq!(
        status["recent_tool_calls"],
        json!([r#"Bash({"command":"cargo test"})"#])
    );
    assert_eq!(status["tokens"], json!({"input": 100, "output": 15}));
    assert_eq!(
        status["pull_requests"],
        json!(["https://example.invalid/pull/7"])
    );
    assert_eq!(status["model"], "claude-opus-5-5");
    assert_eq!(status["open_in_terminal"], "claude attach deadbeef");
    let read = n.read(&session, None).unwrap();
    assert_eq!(read["history"][0], "user: Original task");
    assert_eq!(read["history"].as_array().unwrap().len(), 3);
    assert!(read["before"].is_null());
    assert_eq!(
        n.read(&session, Some(1)).unwrap()["history"],
        json!(["user: Original task"])
    );
    assert_eq!(
        n.ask(&session, "What is it doing?").unwrap()["answer"],
        "It is running the tests."
    );

    // Claude Code continues a session in place only once its idle process has stopped.
    let (sent, follow_up) = n
        .send(&session, "Now add a test", &AtomicBool::new(false))
        .unwrap();
    assert_eq!(sent["state"], "working");
    assert_eq!(f.calls(), "launch\nask\nstop\nresume\n");
    assert!(fs::read_to_string(f.home.join("message"))
        .unwrap()
        .starts_with("Now add a test\n"));
    assert_eq!(f.row(&n).phase, Phase::Bound);
    assert_ne!(follow_up.run, begun.run);
    f.record(
        UUID,
        &[
            r#"{"type":"user","message":{"content":"Now add a test"}}"#,
            r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"text","text":"Added a test.\nNext: Review the PR."}]}}"#,
            r#"{"type":"system","subtype":"turn_duration"}"#,
        ],
    );
    f.write("state", "idle");
    let second = ended(&n, &follow_up).unwrap();
    assert_eq!(
        second.reply.as_deref(),
        Some("Added a test.\nNext: Review the PR.")
    );
    assert_eq!(
        second.text,
        "Claude Code session ship-it reports: Added a test. Next: Review the PR."
    );
}

#[test]
fn a_stopped_turn_needs_no_notice_and_can_be_sent_a_new_message() {
    let f = Fixture::new();
    let n = f.native();
    let (session, begun) = started(&f, &n);
    f.record(UUID, &FIRST_TURN[..2]);
    n.stop(&session, &AtomicBool::new(false)).unwrap();
    assert_eq!(ended(&n, &begun), None);
    let (_, redirected) = n
        .send(&f.row(&n), "Do this instead", &AtomicBool::new(false))
        .unwrap();
    assert_eq!(f.calls(), "launch\nstop\nresume\n");
    assert_eq!(f.row(&n).phase, Phase::Bound);

    // A session that asks something only the user can answer says so, once.
    f.write(
        "extra",
        r#","state":"blocked","waitingFor":"input needed"}"#,
    );
    f.write("state", "waiting");
    assert_eq!(
        ended(&n, &redirected),
        Some(Ended {
            outcome: Outcome::NeedsInput,
            text: "Claude Code session ship-it is waiting for you: input needed".into(),
            reply: None,
        })
    );
    let status = n.status(&f.row(&n)).unwrap();
    assert_eq!(
        (&status["state"], &status["waiting_for"]),
        (&json!("needs_input"), &json!("input needed"))
    );
}
