use crate::common::{Covalent, Reply};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn claude_sessions_do_not_inherit_covalents_provider_credentials_or_proxies() {
    let fixture = tempfile::tempdir().unwrap();
    let bin = fixture.path().join("bin");
    let captures = fixture.path().join("captures");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&captures).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, r##"#!/bin/sh
case "$1" in agents) env -0 > "$TEST_CAPTURE/agents.env"; echo '[]'; exit 0;; esac
env -0 > "$TEST_CAPTURE/$$.env"
git --version > "$TEST_CAPTURE/git-ok"
gh --version > "$TEST_CAPTURE/gh-ok"
case "$*" in *--no-session-persistence*) echo '{"is_error":false,"result":"Still fine.","modelUsage":{}}'; exit 0;; esac
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*)
    echo '{"type":"system","subtype":"init","model":"claude-test"}'
    echo '{"type":"result","subtype":"success","is_error":false,"result":"Done.","modelUsage":{}}';;
  esac
done
"##).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let gh = bin.join("gh");
    std::fs::write(&gh, "#!/bin/sh\necho gh-fixture\n").unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut app = Covalent::with_env(
        vec![],
        &[
            ("PATH", &path),
            ("COVALENT_CLAUDE_CODE", claude.to_str().unwrap()),
            ("TEST_CAPTURE", captures.to_str().unwrap()),
            ("OPENAI_API_KEY", "test-openai-secret-123"),
            ("GEMINI_API_KEY", "test-gemini-secret-456"),
            ("ANTHROPIC_API_KEY", "test-anthropic-secret-789"),
            ("OTHER_ALIAS", "prefix-test-openai-secret-123-suffix"),
            ("HTTP_PROXY", "http://proxy.example:80"),
            ("https_proxy", "http://proxy.example:80"),
            ("ALL_PROXY", "socks5://proxy.example:1080"),
            ("API_PROXY_URL", "http://provider-proxy.example"),
            ("API_PROXY_PROVIDER", "anthropic"),
            ("REAGENT_GEMINI_API_KEY_COMMAND", "do-not-run"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "separate-claude-plan-token"),
            ("COVALENT_GOOGLE_CLIENT_ID", "test-google-client"),
            ("COVALENT_GOOGLE_CLIENT_SECRET", "test-google-secret-321"),
            ("GOOGLE_ALIAS", "test-google-secret-321"),
            ("STRIPE_API_KEY", "test-project-key"),
            ("GOPROXY", "https://go.example"),
        ],
    );
    // A pre-reactor Claude session causes Covalent to invoke `claude agents` at restart.
    // Its discovery process must receive the same protection as turn and ask processes.
    let store = rusqlite::Connection::open(app.data().join("covalent.db")).unwrap();
    store.execute_batch("CREATE TABLE native_sessions (id TEXT, cli_id TEXT, worktree TEXT, model TEXT, effort TEXT); INSERT INTO native_sessions VALUES ('old', '00000000-0000-0000-0000-000000000000', '/missing', NULL, NULL);").unwrap();
    drop(store);
    app.restart();
    // Discovery runs beside the server, which can answer first.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !captures.join("agents.env").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "legacy session discovery did not run"
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let repo = app.data().join("repos/me/proj");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Tester"]);
    git(&["config", "user.email", "tester@example.com"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-m", "initial"]);
    git(&["remote", "add", "origin", repo.to_str().unwrap()]);
    git(&["fetch", "origin"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);

    let chat = app.chat();
    app.model.push(Reply::call("session_start", json!({"repo":"me/proj", "name":"claude-work", "task":"Read README", "backend":"claude-code"})));
    let started = app.say(&chat, "Start the approved Claude Code session.");
    assert!(
        started["messages"].to_string().contains("session_start"),
        "{started}"
    );
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });
    // session_ask starts another Claude subprocess, which must have the same boundary.
    app.model.push(Reply::call(
        "session_ask",
        json!({"session":"claude-work", "question":"What remains?"}),
    ));
    let asked = app.say(&chat, "Ask the agent what remains.");
    let action = asked["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["activity"].as_array().into_iter().flatten())
        .find(|a| a["tool"] == "session_ask")
        .unwrap();
    assert_eq!(action["state"], "done", "{asked}");
    let envs: Vec<_> = std::fs::read_dir(&captures)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|s| s == "env"))
        .collect();
    assert!(
        envs.len() >= 3,
        "discovery, the coding turn and question should launch Claude: {envs:?}"
    );
    for file in envs {
        let bytes = std::fs::read(file).unwrap();
        let entries: Vec<_> = bytes
            .split(|b| *b == 0)
            .filter_map(|v| std::str::from_utf8(v).ok())
            .collect();
        for secret in [
            "test-openai-secret-123",
            "test-gemini-secret-456",
            "test-anthropic-secret-789",
            "test-google-secret-321",
        ] {
            assert!(
                !entries.iter().any(|entry| entry
                    .split_once('=')
                    .is_some_and(|(_, v)| v.contains(secret))),
                "a Covalent API key leaked to Claude"
            );
        }
        for name in [
            "OPENAI_API_KEY=",
            "GEMINI_API_KEY=",
            "ANTHROPIC_API_KEY=",
            "OTHER_ALIAS=",
            "HTTP_PROXY=",
            "https_proxy=",
            "ALL_PROXY=",
            "API_PROXY_URL=",
            "API_PROXY_PROVIDER=",
            "REAGENT_OPENAI_BASE_URL=",
            "REAGENT_GEMINI_API_KEY_COMMAND=",
            "COVALENT_GOOGLE_CLIENT_ID=",
            "COVALENT_GOOGLE_CLIENT_SECRET=",
        ] {
            assert!(
                !entries.iter().any(|entry| entry.starts_with(name)),
                "{name} must be absent"
            );
        }
        assert!(entries.iter().any(|entry| entry.starts_with("HOME=")));
        for kept in [
            "STRIPE_API_KEY=test-project-key",
            "GOPROXY=https://go.example",
        ] {
            assert!(entries.contains(&kept), "the project's {kept} must stay");
        }
        assert!(entries
            .iter()
            .any(|entry| entry == &"CLAUDE_CODE_OAUTH_TOKEN=separate-claude-plan-token"));
    }
    assert!(std::fs::read_to_string(captures.join("git-ok"))
        .unwrap()
        .starts_with("git version"));
    assert!(std::fs::read_to_string(captures.join("gh-ok"))
        .unwrap()
        .contains("gh-fixture"));

    // A re:agent coding seat still needs the provider credentials and endpoint.
    app.model.push(Reply::call("session_start", json!({"repo":"me/proj", "name":"reagent-work", "task":"Read README", "model":"gpt-6-luna", "effort":"medium"})));
    app.say(&chat, "Start the approved re:agent session.");
    app.until(&chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "notice")
            .count()
            >= 2
    });

    // Short placeholder keys can occur inside normal paths; they must not strip
    // the process environment Claude and its git/gh commands need.
    let short_captures = fixture.path().join("short-captures");
    std::fs::create_dir_all(&short_captures).unwrap();
    let short = Covalent::with_env(
        vec![],
        &[
            ("PATH", &path),
            ("COVALENT_CLAUDE_CODE", claude.to_str().unwrap()),
            ("TEST_CAPTURE", short_captures.to_str().unwrap()),
            ("OPENAI_API_KEY", "bin"),
            ("USER", "bin"),
            ("SHELL", "/bin/sh"),
            ("EXACT_ALIAS", "bin"),
            ("UNRELATED_PATH", "/usr/bin"),
        ],
    );
    let parent = short.data().join("repos/me");
    std::fs::create_dir_all(&parent).unwrap();
    let clone = Command::new("git")
        .args([
            "clone",
            repo.to_str().unwrap(),
            parent.join("proj").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        clone.status.success(),
        "{}",
        String::from_utf8_lossy(&clone.stderr)
    );
    let short_chat = short.chat();
    short.model.push(Reply::call("session_start", json!({"repo":"me/proj", "name":"short-key", "task":"Read README", "backend":"claude-code"})));
    short.say(&short_chat, "Start the approved Claude Code session.");
    short.until(&short_chat, |body| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "notice")
    });
    let env_file = std::fs::read_dir(&short_captures)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "env"))
        .expect("Claude captured its environment");
    let bytes = std::fs::read(env_file).unwrap();
    let entries: Vec<_> = bytes
        .split(|b| *b == 0)
        .filter_map(|v| std::str::from_utf8(v).ok())
        .collect();
    assert!(
        entries.iter().any(|entry| *entry == format!("PATH={path}")),
        "PATH must survive a short key contained in it"
    );
    assert!(entries.iter().any(|entry| entry
        .strip_prefix("HOME=")
        .is_some_and(|home| std::path::Path::new(home) == short.home())));
    assert!(entries.contains(&"USER=bin"));
    assert!(entries.contains(&"SHELL=/bin/sh"));
    assert!(entries.contains(&"UNRELATED_PATH=/usr/bin"));
    assert!(!entries
        .iter()
        .any(|entry| entry.starts_with("EXACT_ALIAS=") || entry.starts_with("OPENAI_API_KEY=")));
    assert!(std::fs::read_to_string(short_captures.join("git-ok"))
        .unwrap()
        .starts_with("git version"));
    assert!(std::fs::read_to_string(short_captures.join("gh-ok"))
        .unwrap()
        .contains("gh-fixture"));
}
