//! Narrow process and parsing boundary for the opt-in, subscription-only Claude Code backend.

use serde::Deserialize;
use serde_json::Value;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::{
    fs::{MetadataExt, PermissionsExt},
    net::UnixStream,
    process::CommandExt,
};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TRUSTED_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
const LOCALE: &str = "en_US.UTF-8";
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
const CONTROL_BYTES: usize = 128 * 1024;
const INVENTORY_BYTES: usize = 1024 * 1024;
const SETTINGS_BYTES: usize = 256 * 1024;
const MAX_PROMPT_BYTES: usize = 32 * 1024;
const PUBLIC_LOG_BYTES: usize = 12_000;

#[cfg(target_os = "macos")]
const MANAGED_DIR: &str = "/Library/Application Support/ClaudeCode";
#[cfg(not(target_os = "macos"))]
const MANAGED_DIR: &str = "/etc/claude-code";

/// `executable` must be the administrator-selected official native executable. This adapter
/// validates its path and interface, not its publisher. Never pass a path supplied by a chat.
#[derive(Clone, Debug)]
pub struct Cli {
    executable: PathBuf,
    executable_identity: Option<ExecutableIdentity>,
    home: PathBuf,
    managed_dir: PathBuf,
    capabilities: Arc<Mutex<bool>>,
    launch_timeout: Duration,
}

/// A failed dispatch isn't necessarily a dispatch that didn't happen. Reconcile inventory
/// before cleaning up an uncertain launch; never retry it automatically.
#[derive(Debug)]
pub enum LaunchError {
    Trust,
    BeforeSpawn(String),
    Uncertain(String),
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trust => f.write_str("Claude Code refused the exact launch directory; approve trust there in the official CLI before retrying"),
            Self::BeforeSpawn(message) | Self::Uncertain(message) => f.write_str(message),
        }
    }
}

/// A validated selector cannot be fabricated from a chat-supplied string.
pub struct Selector<'a>(&'a str);

pub struct Excerpt {
    pub text: String,
    pub truncated: bool,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InventoryRow {
    pub cwd: PathBuf,
    pub kind: String,
    #[serde(default, deserialize_with = "nullable_id")]
    pub id: String,
    pub session_id: Option<String>,
    pub name: Option<String>,
    pub state: Option<String>,
    pub status: Option<String>,
    pub pid: Option<u32>,
}

/// Keeps every inventory row, including interactive, unfamiliar, and stopped rows. Do not
/// filter before checking whether a CLI selector can also match another session.
pub struct Inventory {
    rows: Vec<InventoryRow>,
}

fn nullable_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

impl InventoryRow {
    /// Prefer the full session UUID, falling back to the reported ID. Persist this value only
    /// for a row returned by `Inventory::managed`, which validates the selected identity.
    pub fn identity(&self) -> &str {
        self.session_id
            .as_deref()
            .filter(|id| is_uuid(id))
            .unwrap_or(&self.id)
    }

    fn reports_identity(&self, id: &str) -> bool {
        // Even if another row would use a different identity, it cannot claim this one
        // in either field. Include non-background rows and compare UUID hex case-insensitively.
        self.id.eq_ignore_ascii_case(id)
            || self
                .session_id
                .as_deref()
                .is_some_and(|other| other.eq_ignore_ascii_case(id))
    }

    pub fn is_running(&self) -> bool {
        self.pid.is_some_and(|pid| pid > 0)
            && matches!(self.status.as_deref(), Some("busy" | "waiting" | "idle"))
            && !matches!(self.state.as_deref(), Some("failed" | "stopped"))
    }

    pub fn state(&self) -> &'static str {
        match (
            self.state.as_deref(),
            self.status.as_deref(),
            self.is_running(),
        ) {
            (Some("stopped"), _, _) => "stopped",
            (Some("failed"), _, _) => "failed",
            (_, Some("busy"), true) => "working",
            (_, Some("idle"), true) => "idle",
            (_, Some("waiting"), true) => "waiting",
            (Some("blocked"), _, _) => "blocked",
            _ => "unknown",
        }
    }
}

impl Inventory {
    pub fn conflicts(&self, label: &str, cwd: &Path) -> bool {
        self.rows.iter().any(|row| {
            row.name.as_deref() == Some(label)
                || row.cwd == cwd
                || row.cwd.canonicalize().ok().as_deref() == Some(cwd)
        })
    }

    pub fn managed(
        &self,
        label: &str,
        cwd: &Path,
        bound_id: Option<&str>,
    ) -> Result<Option<&InventoryRow>, String> {
        let refuse = || {
            "Claude Code inventory does not uniquely verify ownership; no session was selected"
                .to_string()
        };
        if bound_id.is_some_and(|id| !is_uuid(id) && !safe_short_id(id)) {
            return Err(refuse());
        }
        let mut related = self.rows.iter().filter(|row| {
            row.name.as_deref() == Some(label)
                || bound_id.is_some_and(|bound| row.reports_identity(bound))
        });
        let Some(row) = related.next() else {
            return Ok(None);
        };
        if related.next().is_some()
            || row.kind != "background"
            || row.cwd != cwd
            || row.name.as_deref() != Some(label)
        {
            return Err(refuse());
        }
        let id = row.identity();
        if (!is_uuid(id) && !safe_short_id(id))
            || bound_id.is_some_and(|bound| !id.eq_ignore_ascii_case(bound))
            || self
                .rows
                .iter()
                .any(|other| !std::ptr::eq(other, row) && other.reports_identity(id))
        {
            return Err(refuse());
        }
        Ok(Some(row))
    }

    pub fn selector(&self, id: &str) -> Result<Selector<'_>, String> {
        if !safe_short_id(id) {
            return Err("Claude Code session has no safe short ID".into());
        }
        let Some(row) = self
            .rows
            .iter()
            .find(|row| row.kind == "background" && row.id == id)
        else {
            return Err("Claude Code short ID is not in this inventory".into());
        };
        if self.rows.iter().any(|other| {
            !std::ptr::eq(other, row)
                && (id_collision(id, &other.id)
                    || other.session_id.as_deref().is_some_and(|uuid| id_collision(id, uuid))
                    // Logs also accepts partial names. Never assume precedence of ID lookup.
                    || other.name.as_deref().is_some_and(|name| {
                        strip_controls(name).to_ascii_lowercase().contains(id)
                    }))
        }) {
            return Err("Claude Code short ID is not uniquely safe in the full inventory".into());
        }
        Ok(Selector(&row.id))
    }
}

impl Cli {
    pub fn configured() -> Result<Self, String> {
        let executable = std::env::var_os("COVALENT_CLAUDE_CODE")
            .filter(|path| !path.is_empty())
            .ok_or("Claude Code is disabled; set COVALENT_CLAUDE_CODE to the absolute path of the official native executable")?;
        let home = std::env::var_os("HOME").ok_or("Claude Code requires a trusted HOME")?;
        Self::new(executable.into(), home.into())
    }

    fn new(executable: PathBuf, home: PathBuf) -> Result<Self, String> {
        if !executable.is_absolute() {
            return Err(
                "configure an absolute path to the official native Claude Code executable".into(),
            );
        }
        let executable = executable
            .canonicalize()
            .map_err(|_| "the configured Claude Code executable is unavailable")?;
        let metadata = fs::metadata(&executable)
            .map_err(|_| "the configured Claude Code executable is unavailable")?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
            return Err("the configured Claude Code path is not an executable file".into());
        }
        let mut magic = [0; 4];
        if File::open(&executable)
            .and_then(|mut file| file.read_exact(&mut magic))
            .is_err()
            || !native_binary(magic)
        {
            return Err("configure the native Claude Code binary itself, not a script or package-runner wrapper".into());
        }
        if !home.is_absolute() || !home.is_dir() {
            return Err("Claude Code requires an absolute, existing trusted home directory".into());
        }
        Ok(Self {
            executable,
            executable_identity: Some(ExecutableIdentity::from_metadata(&metadata)),
            home,
            managed_dir: PathBuf::from(MANAGED_DIR),
            capabilities: Arc::new(Mutex::new(false)),
            launch_timeout: LAUNCH_TIMEOUT,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(executable: PathBuf, home: PathBuf, launch_timeout: Duration) -> Self {
        let managed_dir = home.join("fake-system-settings");
        Self {
            executable,
            executable_identity: None,
            home,
            managed_dir,
            capabilities: Default::default(),
            launch_timeout,
        }
    }

    /// Probe command help and subscription auth without issuing a prompt, signing in, or reading
    /// any credentials. `cwd` must be the exact directory the native process is launched from.
    pub fn preflight(&self, cwd: &Path) -> Result<(), String> {
        self.check_settings(cwd)?;
        self.check_capabilities(cwd)?;
        let output = self.control(cwd, &["auth", "status"], CONTROL_BYTES)?;
        if !output.status.success() || !subscription_auth(&output.stdout, &self.home) {
            return Err("Claude Code needs a first-party Claude subscription signed in through the official CLI; Console, API-key, and third-party auth are not supported".into());
        }
        // Recheck settings after auth status as well, before sending any prompt.
        self.check_settings(cwd)
    }

    pub fn launch(&self, cwd: &Path, label: &str, prompt: &str) -> Result<(), LaunchError> {
        if !safe_label(label)
            || prompt.trim().is_empty()
            || prompt.contains('\0')
            || prompt.len() > MAX_PROMPT_BYTES
        {
            return Err(LaunchError::BeforeSpawn(
                "invalid Claude Code dispatch label or prompt".into(),
            ));
        }
        self.preflight(cwd).map_err(LaunchError::BeforeSpawn)?;
        let output = self
            .run(
                cwd,
                &["--bg", "--name", label, "--", prompt],
                self.launch_timeout,
                CONTROL_BYTES,
            )
            .map_err(|error| {
                if error.spawned {
                    LaunchError::Uncertain(error.message.into())
                } else {
                    LaunchError::BeforeSpawn(error.message.into())
                }
            })?;
        if output.status.success() {
            return Ok(());
        }
        // A retryable trust refusal must be the complete startup diagnostic on stderr,
        // with no stdout. Never look for it in prompt echoes or scrubbed terminal output.
        if output.status.code() == Some(1)
            && output.stdout.is_empty()
            && workspace_not_trusted(&output.stderr, cwd)
        {
            return Err(LaunchError::Trust);
        }
        Err(LaunchError::Uncertain(
            "Claude Code background launch did not report success; check inventory before retrying"
                .into(),
        ))
    }

    pub fn capabilities(&self) -> Result<(), String> {
        self.check_settings(&self.home)?;
        self.check_capabilities(&self.home)
    }

    pub fn inventory(&self) -> Result<Inventory, String> {
        self.capabilities()?;
        let output = self.control(&self.home, &["agents", "--json", "--all"], INVENTORY_BYTES)?;
        if !output.status.success() {
            return Err("Claude Code did not return an inventory".into());
        }
        parse_inventory(&output.stdout)
    }

    pub fn logs(&self, selector: Selector<'_>, prompt: Option<&str>) -> Result<Excerpt, String> {
        self.capabilities()?;
        let output = self.control(&self.home, &["logs", selector.0], CONTROL_BYTES)?;
        if !output.status.success() {
            return Err("Claude Code could not read logs for this session".into());
        }
        Ok(sanitize_logs(&output.stdout, prompt))
    }

    pub fn stop(&self, selector: Selector<'_>) -> Result<(), String> {
        self.capabilities()?;
        let output = self.control(&self.home, &["stop", selector.0], CONTROL_BYTES)?;
        if !output.status.success() {
            return Err("Claude Code did not confirm the stop; recheck inventory".into());
        }
        Ok(())
    }

    fn check_capabilities(&self, cwd: &Path) -> Result<(), String> {
        let mut supported = self
            .capabilities
            .lock()
            .map_err(|_| "Claude Code capability check is unavailable")?;
        if *supported {
            return Ok(());
        }
        let root = self.help(cwd, &[], "background launch")?;
        if !has_option(&root, "--bg") || !has_option(&root, "--name") {
            return Err(unsupported("background launch"));
        }
        let agents = self.help(cwd, &["agents"], "complete JSON inventory")?;
        if !has_option(&agents, "--json") || !has_option(&agents, "--all") {
            return Err(unsupported("complete JSON inventory"));
        }
        let logs = self.help(cwd, &["logs"], "logs by short ID")?;
        if !has_id_argument(&logs, &["logs"]) {
            return Err(unsupported("logs by short ID"));
        }
        let stop = self.help(cwd, &["stop"], "stop by short ID")?;
        if !has_id_argument(&stop, &["stop"]) {
            return Err(unsupported("stop by short ID"));
        }
        let auth = self.help(cwd, &["auth", "status"], "JSON authentication status")?;
        if !has_option(&auth, "--json") && !has_option(&auth, "--text") {
            return Err(unsupported("JSON authentication status"));
        }
        *supported = true;
        Ok(())
    }

    fn help(&self, cwd: &Path, command: &[&str], feature: &str) -> Result<String, String> {
        let mut args = command.to_vec();
        args.push("--help");
        let output = self.control(cwd, &args, CONTROL_BYTES)?;
        let text = strip_controls(&String::from_utf8_lossy(&output.stdout));
        if !output.status.success() || !has_usage(&text, command) {
            return Err(unsupported(feature));
        }
        Ok(text)
    }

    fn control(&self, cwd: &Path, args: &[&str], limit: usize) -> Result<Captured, String> {
        self.run(cwd, args, CONTROL_TIMEOUT, limit)
            .map_err(|error| error.message.into())
    }

    fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        timeout: Duration,
        limit: usize,
    ) -> Result<Captured, RunError> {
        // Do not use cached capabilities to run a different binary at the same path.
        if self.executable_identity.as_ref().is_some_and(|expected| {
            !fs::symlink_metadata(&self.executable).is_ok_and(|metadata| {
                metadata.is_file() && ExecutableIdentity::from_metadata(&metadata) == *expected
            })
        }) {
            return Err(RunError {
                message: "the configured Claude Code executable changed; restart Covalent to validate it again",
                spawned: false,
            });
        }
        let (mut stdout, stdout_peer) = capture_stream()?;
        let (mut stderr, stderr_peer) = capture_stream()?;
        let mut command = Command::new(&self.executable);
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", TRUSTED_PATH)
            .env("LANG", LOCALE)
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(stdout_peer)))
            .stderr(Stdio::from(OwnedFd::from(stderr_peer)))
            .process_group(0);
        let mut child = command.spawn().map_err(|_| RunError::before_spawn())?;
        drop(command);
        let deadline = Instant::now() + timeout;
        loop {
            if stdout.drain(limit).is_err() || stderr.drain(limit).is_err() {
                terminate(child);
                return Err(RunError::after_spawn(
                    "Claude Code output was unreadable or exceeded the capture limit",
                ));
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    // The original writer is gone. Drain bytes it wrote just before exit, but
                    // don't wait for EOF: a detached supervisor may have inherited a descriptor.
                    stdout
                        .drain(limit)
                        .and_then(|_| stderr.drain(limit))
                        .map_err(|_| {
                            RunError::after_spawn(
                                "Claude Code output was unreadable or exceeded the capture limit",
                            )
                        })?;
                    return Ok(Captured {
                        status,
                        stdout: stdout.bytes,
                        stderr: stderr.bytes,
                    });
                }
                Ok(None) => {}
                Err(_) => {
                    terminate(child);
                    return Err(RunError::after_spawn(
                        "Claude Code process status could not be read",
                    ));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                terminate(child);
                return Err(RunError::after_spawn("Claude Code command timed out"));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    fn check_settings(&self, cwd: &Path) -> Result<(), String> {
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err("Claude Code requires an absolute, existing launch directory".into());
        }
        check_claude_dir(
            &self.home.join(".claude"),
            &["settings.json", "remote-settings.json"],
        )?;
        if plain_directory(&self.managed_dir)? {
            check_settings_file(&self.managed_dir.join("managed-settings.json"))?;
            check_managed_drop_ins(&self.managed_dir.join("managed-settings.d"))?;
        }
        check_platform_policy()?;
        check_workspace_settings(cwd)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExecutableIdentity {
    dev: u64,
    ino: u64,
    size: u64,
    changed: (i64, i64),
}

impl ExecutableIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.len(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

fn native_binary(magic: [u8; 4]) -> bool {
    #[cfg(target_os = "macos")]
    {
        matches!(
            u32::from_be_bytes(magic),
            0xfeedface
                | 0xfeedfacf
                | 0xcefaedfe
                | 0xcffaedfe
                | 0xcafebabe
                | 0xbebafeca
                | 0xcafebabf
                | 0xbfbafeca
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        &magic == b"\x7fELF"
    }
}

struct Captured {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

struct RunError {
    message: &'static str,
    spawned: bool,
}

impl RunError {
    fn before_spawn() -> Self {
        Self {
            message: "could not start the configured native Claude Code executable",
            spawned: false,
        }
    }

    fn after_spawn(message: &'static str) -> Self {
        Self {
            message,
            spawned: true,
        }
    }
}

struct CaptureStream {
    reader: UnixStream,
    bytes: Vec<u8>,
    eof: bool,
}

fn capture_stream() -> Result<(CaptureStream, UnixStream), RunError> {
    let (reader, writer) = UnixStream::pair().map_err(|_| RunError::before_spawn())?;
    reader
        .set_nonblocking(true)
        .map_err(|_| RunError::before_spawn())?;
    Ok((
        CaptureStream {
            reader,
            bytes: Vec::new(),
            eof: false,
        },
        writer,
    ))
}

impl CaptureStream {
    fn drain(&mut self, limit: usize) -> io::Result<()> {
        let mut buf = [0; 8192];
        while !self.eof {
            match self.reader.read(&mut buf) {
                Ok(0) => self.eof = true,
                Ok(n) if self.bytes.len() + n <= limit => self.bytes.extend_from_slice(&buf[..n]),
                Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn terminate(mut child: Child) {
    unsafe extern "C" {
        fn kill(pid: std::ffi::c_int, sig: std::ffi::c_int) -> std::ffi::c_int;
    }
    // process_group(0) above makes the still-owned child's PID its dedicated group ID. The
    // negative PID targets only that group, never Covalent's group or Claude's existing daemon.
    if let Ok(pid) = i32::try_from(child.id()) {
        if pid > 1 {
            // SAFETY: valid PID/signal arguments; SIGKILL is 9 on the supported Unix hosts.
            unsafe { kill(-pid, 9) };
        }
    }
    let _ = child.kill();
    // Avoid making the request wait for even an uninterruptibly blocked child to be reaped.
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = std::thread::Builder::new()
            .name("claude-cli-reap".into())
            .spawn(move || {
                let _ = child.wait();
            });
    }
}

fn unsupported(feature: &str) -> String {
    format!("the configured Claude Code CLI does not advertise {feature}; use a supported official native release")
}

fn usage_tail<'a>(help: &'a str, command: &[&str]) -> Option<Vec<&'a str>> {
    help.lines().find_map(|line| {
        let mut words = line.trim_start().strip_prefix("Usage:")?.split_whitespace();
        if words.next()? != "claude" || !command.iter().all(|word| words.next() == Some(*word)) {
            return None;
        }
        Some(words.collect())
    })
}

fn has_usage(help: &str, command: &[&str]) -> bool {
    usage_tail(help, command).is_some()
}

fn has_option(help: &str, option: &str) -> bool {
    help.lines().any(|line| {
        let trimmed = line.trim_start();
        // Commander separates the option spellings from the prose with at least two spaces.
        trimmed.starts_with('-')
            && trimmed.split("  ").next().is_some_and(|flags| {
                flags
                    .split(|c: char| c.is_whitespace() || c == ',' || c == '=')
                    .any(|flag| flag == option)
            })
    })
}

fn has_id_argument(help: &str, command: &[&str]) -> bool {
    usage_tail(help, command).is_some_and(|args| {
        args.iter().any(|arg| {
            matches!(
                *arg,
                "<id>"
                    | "<id|name>"
                    | "<idOrName>"
                    | "<id-or-name>"
                    | "<session-id>"
                    | "<sessionId>"
            )
        })
    })
}

fn subscription_auth(bytes: &[u8], home: &Path) -> bool {
    // A typed object rejects duplicates in policy fields. Ignore account/address details; they
    // must never appear in error messages or otherwise leave this process boundary.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Status {
        logged_in: bool,
        auth_method: String,
        api_provider: String,
        subscription_type: String,
        api_key_source: Option<String>,
        token_source: Option<String>,
        forced_login_method: Option<String>,
        allowed_providers: Option<Vec<String>>,
        config_directory: Option<PathBuf>,
    }
    serde_json::from_slice::<Status>(bytes).is_ok_and(|status| {
        status.logged_in
            && status.auth_method == "claude.ai"
            && status.api_provider == "firstParty"
            && status
                .api_key_source
                .as_deref()
                .is_none_or(|source| source == "none")
            && status
                .token_source
                .as_deref()
                .is_none_or(|source| source == "claude.ai")
            && status
                .forced_login_method
                .as_deref()
                .is_none_or(|method| method == "claudeai")
            && status
                .allowed_providers
                .as_ref()
                .is_none_or(|providers| providers.as_slice() == ["firstParty"])
            && matches!(
                status.subscription_type.as_str(),
                "pro" | "max" | "ultra" | "team" | "enterprise"
            )
            && status
                .config_directory
                .as_ref()
                .is_none_or(|dir| dir == &home.join(".claude"))
    })
}

fn parse_inventory(bytes: &[u8]) -> Result<Inventory, String> {
    let rows: Vec<InventoryRow> = serde_json::from_slice(bytes)
        .map_err(|_| "Claude Code returned an unrecognized inventory; no session was selected")?;
    if rows
        .iter()
        .any(|row| !row.cwd.is_absolute() || row.kind.is_empty())
    {
        return Err(
            "Claude Code returned an unrecognized inventory; no session was selected".into(),
        );
    }
    Ok(Inventory { rows })
}

fn safe_short_id(id: &str) -> bool {
    id.len() == 8
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn id_collision(id: &str, other: &str) -> bool {
    let other = strip_controls(other).to_ascii_lowercase();
    let other = other.trim();
    !other.is_empty() && (other.starts_with(id) || id.starts_with(other))
}

fn safe_label(label: &str) -> bool {
    (1..=128).contains(&label.len())
        && label.as_bytes()[0].is_ascii_alphanumeric()
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn workspace_not_trusted(stderr: &[u8], cwd: &Path) -> bool {
    let (Ok(text), Some(cwd)) = (std::str::from_utf8(stderr), cwd.to_str()) else {
        return false;
    };
    if cwd.chars().any(char::is_control) {
        return false;
    }
    let line = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    let line = line.strip_prefix("Error: ").unwrap_or(line);
    [
        (
            "Workspace not trusted. Run `claude` in ",
            " once and accept the trust prompt, then retry.",
        ),
        (
            "Workspace not trusted. Please run `claude` in ",
            " first to review and accept the workspace trust dialog.",
        ),
    ]
    .into_iter()
    .any(|(prefix, suffix)| {
        line.strip_prefix(prefix)
            .and_then(|tail| tail.strip_suffix(suffix))
            .is_some_and(|path| {
                path == cwd
                    || ['\'', '"', '`'].into_iter().any(|quote| {
                        path.strip_prefix(quote)
                            .and_then(|path| path.strip_suffix(quote))
                            == Some(cwd)
                    })
            })
    })
}

fn settings_unreadable() -> String {
    "Claude Code settings could not be safely verified for subscription-only use".into()
}

fn settings_override() -> String {
    "Claude Code settings enable an environment, credential, provider, or executable customization that cannot be verified for subscription-only use".into()
}

fn plain_directory(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(settings_unreadable()),
    }
}

fn read_small_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    // Don't follow a settings-file symlink into e.g. a credential store, or block opening
    // a nonregular file. Compare file identities before reading, in case of a replacement.
    #[cfg(target_os = "macos")]
    const OPEN_FLAGS: i32 = 0x100 | 0x4; // O_NOFOLLOW | O_NONBLOCK
    #[cfg(not(target_os = "macos"))]
    const OPEN_FLAGS: i32 = 0x20000 | 0x800; // Linux O_NOFOLLOW | O_NONBLOCK
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= limit as u64 => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(settings_unreadable()),
    };
    let file = File::options()
        .read(true)
        .custom_flags(OPEN_FLAGS)
        .open(path)
        .map_err(|_| settings_unreadable())?;
    let opened = file.metadata().map_err(|_| settings_unreadable())?;
    if !opened.is_file() || opened.dev() != meta.dev() || opened.ino() != meta.ino() {
        return Err(settings_unreadable());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| settings_unreadable())?;
    if bytes.len() > limit {
        return Err(settings_unreadable());
    }
    Ok(Some(bytes))
}

fn check_settings_file(path: &Path) -> Result<(), String> {
    let Some(bytes) = read_small_file(path, SETTINGS_BYTES)? else {
        return Ok(());
    };
    // Treat unfamiliar/malformed config as a refusal rather than silently ignoring a layer.
    // The map visitor also rejects duplicate keys at the top level, where overrides live.
    struct SettingsVisitor;
    impl<'de> serde::de::Visitor<'de> for SettingsVisitor {
        type Value = bool;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a settings object with unique keys")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<bool, M::Error> {
            let mut keys = std::collections::HashSet::new();
            let mut safe = true;
            while let Some((key, value)) = map.next_entry::<String, Value>()? {
                if !keys.insert(key.clone()) {
                    return Err(serde::de::Error::custom("duplicate settings key"));
                }
                let forbidden = match key.as_str() {
                    // Arbitrary settings-supplied environment variables can influence credentials,
                    // provider, endpoint, proxy, TLS roots and executable/library resolution.
                    "env" | "hooks" | "enabledPlugins" => {
                        !value.as_object().is_some_and(|map| map.is_empty())
                    }
                    "apiKeyHelper"
                    | "awsAuthRefresh"
                    | "awsCredentialExport"
                    | "gcpAuthRefresh"
                    | "otelHeadersHelper"
                    | "policyHelper"
                    | "gateway"
                    | "gatewayUrl"
                    | "apiProvider"
                    | "provider"
                    | "modelOverrides"
                    | "wslInheritsWindowsSettings" => true,
                    "forceLoginMethod" => value.as_str() != Some("claudeai"),
                    "permissions" => {
                        value.get("defaultMode").and_then(Value::as_str)
                            == Some("bypassPermissions")
                    }
                    _ => false,
                };
                safe &= !forbidden;
            }
            Ok(safe)
        }
    }
    let mut json = serde_json::Deserializer::from_slice(&bytes);
    let safe = serde::Deserializer::deserialize_map(&mut json, SettingsVisitor)
        .map_err(|_| settings_unreadable())?;
    json.end().map_err(|_| settings_unreadable())?;
    if safe {
        Ok(())
    } else {
        Err(settings_override())
    }
}

fn check_managed_drop_ins(dir: &Path) -> Result<(), String> {
    if !plain_directory(dir)? {
        return Ok(());
    }
    for (i, entry) in fs::read_dir(dir)
        .map_err(|_| settings_unreadable())?
        .enumerate()
    {
        if i >= 128 {
            return Err(settings_unreadable());
        }
        let entry = entry.map_err(|_| settings_unreadable())?;
        if entry.path().extension().is_some_and(|ext| ext == "json") {
            check_settings_file(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn check_platform_policy() -> Result<(), String> {
    // MDM is not a JSON settings file we can inspect here. Refuse detected profiles instead
    // of trying to read or reinterpret managed credentials via platform utilities.
    let root = Path::new("/Library/Managed Preferences");
    if !plain_directory(root)? {
        return Ok(());
    }
    let inspect = |dir: &Path| {
        for name in [
            "com.anthropic.claudecode.plist",
            "com.anthropic.claude-code.plist",
        ] {
            match fs::symlink_metadata(dir.join(name)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(settings_unreadable()),
            }
        }
        Ok(())
    };
    inspect(root)?;
    for (index, entry) in fs::read_dir(root)
        .map_err(|_| settings_unreadable())?
        .enumerate()
    {
        if index >= 256 {
            return Err(settings_unreadable());
        }
        let entry = entry.map_err(|_| settings_unreadable())?;
        if entry
            .file_type()
            .map_err(|_| settings_unreadable())?
            .is_dir()
        {
            inspect(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn check_platform_policy() -> Result<(), String> {
    Ok(())
}

fn check_claude_dir(dir: &Path, names: &[&str]) -> Result<(), String> {
    if plain_directory(dir)? {
        for name in names {
            check_settings_file(&dir.join(name))?;
        }
    }
    Ok(())
}

fn check_workspace_settings(cwd: &Path) -> Result<(), String> {
    let cwd = cwd.canonicalize().map_err(|_| settings_unreadable())?;
    let names = ["settings.json", "settings.local.json"];
    let mut found_repo = false;
    for dir in cwd.ancestors() {
        check_claude_dir(&dir.join(".claude"), &names)?;
        if found_repo {
            continue;
        }
        let dot_git = dir.join(".git");
        match fs::symlink_metadata(&dot_git) {
            Ok(meta) if meta.is_dir() => found_repo = true,
            Ok(meta) if meta.is_file() => {
                found_repo = true;
                // Claude Code can load local settings from a linked worktree's main checkout.
                // Read just the bounded git pointer/commondir metadata, not git or auth config.
                let pointer = read_small_file(&dot_git, 8192)?.ok_or_else(settings_unreadable)?;
                let gitdir = std::str::from_utf8(&pointer)
                    .ok()
                    .and_then(|s| s.trim_end().strip_prefix("gitdir: "))
                    .filter(|path| !path.is_empty() && !path.contains(['\n', '\r', '\0']))
                    .ok_or_else(settings_unreadable)?;
                let gitdir = dir.join(gitdir);
                if let Some(common) = read_small_file(&gitdir.join("commondir"), 8192)? {
                    let common = std::str::from_utf8(&common)
                        .map_err(|_| settings_unreadable())?
                        .trim_end();
                    if common.is_empty() || common.contains(['\n', '\r', '\0']) {
                        return Err(settings_unreadable());
                    }
                    let common = gitdir
                        .join(common)
                        .canonicalize()
                        .map_err(|_| settings_unreadable())?;
                    if common.file_name().is_some_and(|name| name == ".git") {
                        let main = common.parent().ok_or_else(settings_unreadable)?;
                        check_claude_dir(&main.join(".claude"), &names)?;
                    } else {
                        return Err(settings_unreadable());
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(settings_unreadable()),
        }
    }
    Ok(())
}

/// Strip terminal control sequences, not just SGR color. OSC hyperlinks/titles, DCS, APC,
/// SOS, and PM carry arbitrary payload; none of that payload belongs in a public excerpt.
fn strip_controls(text: &str) -> String {
    #[derive(Clone, Copy)]
    enum State {
        Text,
        Escape,
        Intermediate,
        Csi,
        String { osc: bool, esc: bool },
    }
    use State::*;
    let mut state = Text;
    let mut clean = std::string::String::with_capacity(text.len());
    for ch in text.chars() {
        state = match (state, ch) {
            (String { osc: true, .. }, '\u{7}')
            | (String { .. }, '\u{9c}')
            | (String { esc: true, .. }, '\\') => Text,
            (String { osc, .. }, '\u{1b}') => String { osc, esc: true },
            (String { osc, .. }, _) => String { osc, esc: false },
            (_, '\u{1b}') => Escape,
            (_, '\u{9b}') | (Escape, '[') => Csi,
            (_, '\u{9d}') | (Escape, ']') => String {
                osc: true,
                esc: false,
            },
            (_, '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}') | (Escape, 'P' | 'X' | '^' | '_') => {
                String {
                    osc: false,
                    esc: false,
                }
            }
            (Csi, '\u{20}'..='\u{3f}') => Csi,
            (Csi, '\u{40}'..='\u{7e}') => Text,
            (Csi, _) => Csi,
            (Escape | Intermediate, '\u{20}'..='\u{2f}') => Intermediate,
            (Escape | Intermediate, _) => Text,
            (Text, '\n' | '\t') => {
                clean.push(ch);
                Text
            }
            (Text, ch) => {
                if !ch.is_control()
                    && !matches!(ch,
                    '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                    | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
                {
                    clean.push(ch);
                }
                Text
            }
        };
    }
    clean
}

fn collapse_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn likely_secret(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if [
        "sk-ant-",
        "sk-proj-",
        "sk-live-",
        "sk_test_",
        "sk_live_",
        "akia",
        "asia",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "eyjhb",
        "ya29.",
        "bearer ",
        "basic ",
        "authorization:",
        "proxy-authorization:",
        "set-cookie:",
        ".credentials.json",
        "://",
        "-----begin",
        "-----end",
    ]
    .iter()
    .any(|needle| {
        if *needle == "://" {
            lower.split("://").skip(1).any(|part| {
                part.split(['/', ' ', '\t'])
                    .next()
                    .is_some_and(|host| host.contains('@'))
            })
        } else if matches!(*needle, "akia" | "asia") {
            line.split(|ch: char| !ch.is_ascii_alphanumeric())
                .any(|word| {
                    (word.starts_with("AKIA") || word.starts_with("ASIA")) && word.len() >= 16
                })
        } else if *needle == "basic " {
            lower.contains("authorization") && lower.contains(needle)
        } else {
            lower.contains(needle)
        }
    }) {
        return true;
    }
    lower
        .split([':', '='])
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| {
            let key = pair[0].trim_end_matches([' ', '\t', '"', '\'']);
            let key = key
                .rsplit(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
                .next()
                .unwrap_or("");
            [
                "api_key",
                "apikey",
                "api-key",
                "auth_token",
                "token",
                "secret",
                "password",
                "passwd",
                "credential",
                "cookie",
                "private_key",
                "privatekey",
                "clientsecret",
                "accesskey",
            ]
            .iter()
            .any(|suffix| key.ends_with(suffix))
        })
        || line
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
            .any(|word| word.starts_with("sk-") && word.len() >= 16)
}

fn sanitize_logs(bytes: &[u8], prompt: Option<&str>) -> Excerpt {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Excerpt {
            text: "[log withheld: invalid terminal text]".into(),
            truncated: true,
        };
    };
    let mut text = strip_controls(text);
    let prompt = prompt
        .map(strip_controls)
        .filter(|prompt| !prompt.trim().is_empty());
    if let Some(prompt) = &prompt {
        text = text.replace(prompt.trim(), "[prompt redacted]");
    }
    let normalized_prompt = prompt.as_deref().map(collapse_space);
    let prompt_lines: Vec<_> = prompt
        .as_deref()
        .unwrap_or_default()
        .lines()
        .map(collapse_space)
        .filter(|line| !line.is_empty())
        .collect();
    let mut cleaned = String::with_capacity(text.len());
    let mut private_key = false;
    let mut user_block = false;
    for line in text.lines() {
        let lower = line.trim_start().to_ascii_lowercase();
        let normalized = collapse_space(line);
        let begins_private_key =
            lower.contains("-----begin ") && lower.contains("private key-----");
        let ends_private_key = lower.contains("-----end ") && lower.contains("private key-----");
        let marked_prompt = lower.starts_with(['❯', '»'])
            || [
                "user:",
                "prompt:",
                "initial prompt:",
                "input:",
                "<user>",
                "<prompt>",
            ]
            .iter()
            .any(|prefix| lower.starts_with(prefix));
        let known_echo = prompt_lines
            .iter()
            .any(|part| normalized == *part || (part.len() >= 8 && normalized.contains(part)))
            || (normalized.len() >= 12
                && normalized_prompt
                    .as_deref()
                    .is_some_and(|prompt| prompt.contains(&normalized)));
        let start_user = lower.starts_with("<user>") || lower.starts_with("<prompt>");
        let end_user = lower.contains("</user>") || lower.contains("</prompt>");
        if private_key || begins_private_key || likely_secret(line) {
            if !private_key {
                cleaned.push_str("[sensitive line redacted]\n");
            }
        } else if user_block || marked_prompt || known_echo {
            if !user_block {
                cleaned.push_str("[prompt redacted]\n");
            }
        } else {
            cleaned.push_str(line);
            cleaned.push('\n');
        }
        private_key = (private_key || begins_private_key) && !ends_private_key;
        user_block = (user_block || start_user) && !end_user;
    }
    let cleaned = cleaned.trim_end();
    let mut start = cleaned.len().saturating_sub(PUBLIC_LOG_BYTES);
    let truncated = start > 0;
    while !cleaned.is_char_boundary(start) {
        start += 1;
    }
    Excerpt {
        text: cleaned[start..].into(),
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    const AUTH: &str = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max","email":"private@example.invalid"}"#;
    const UUID: &str = "a1b2c3d4-ef00-4000-a000-0123456789ab";
    const SHORT: &str = "a1b2c3d4";

    struct Fake {
        _root: TempDir,
        cli: Cli,
        workspace: PathBuf,
    }

    impl Fake {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let workspace = root.path().join("worktree with spaces");
            let home = root.path().join("trusted-home");
            fs::create_dir(&workspace).unwrap();
            fs::create_dir(&home).unwrap();
            fs::write(home.join("auth"), AUTH).unwrap();
            let executable = root.path().join("fake claude");
            fs::write(&executable, r#"#!/bin/sh
case "$*" in
  '--help') printf '%s\n' 'Usage: claude [options] [prompt]' '  --bg, --background  Run in background' '  -n, --name <name>  Set the name';;
  'agents --help')
    printf '%s\n' 'Usage: claude agents [options]' '  --json  List as JSON';
    if ! test -f "$HOME/no-all"; then printf '%s\n' '  --all  Include retained sessions'; fi;;
  'logs --help') printf '%s\n' 'Usage: claude logs [options] <id|name>';;
  'stop --help') printf '%s\n' 'Usage: claude stop [options] <id>';;
  'auth status --help') printf '%s\n' 'Usage: claude auth status [options]' '  --text  Format as text instead of JSON';;
  'auth status')
    pwd > "$HOME/auth-cwd";
    /bin/cat "$HOME/auth";;
  'agents --json --all') /bin/cat "$HOME/inventory";;
  'logs a1b2c3d4') printf '\033[31museful result\033[0m\ninitial prompt: private task\nAPI_KEY=not-public\n';;
  'stop a1b2c3d4') printf '%s\n' "$2" > "$HOME/stopped";;
  'slow') /bin/sleep 10;;
  'flood') /usr/bin/yes 'unbounded stderr' >&2;;
  *)
    if [ "$1" = '--bg' ] && [ "$2" = '--name' ] && [ "$4" = '--' ] && [ "$#" = '5' ]; then
      pwd > "$HOME/launch-cwd";
      printf '%s' "$5" > "$HOME/prompt";
      /usr/bin/env > "$HOME/child-env";
      if read unexpected; then exit 8; fi;
      if test -f "$HOME/trust-refusal"; then
        case "$(/bin/cat "$HOME/trust-refusal")" in
          stdout) printf 'Workspace not trusted. Run `claude` in %s once and accept the trust prompt, then retry.\n' "$PWD";;
          extra) printf 'Workspace not trusted. Run `claude` in %s once and accept the trust prompt, then retry.\nadditional stderr\n' "$PWD" >&2;;
          *) printf 'Workspace not trusted. Run `claude` in %s once and accept the trust prompt, then retry.\n' "$PWD" >&2;;
        esac;
        exit 1;
      fi;
      if test -f "$HOME/unknown-failure"; then
        printf '%s\n' 'secret account output' >&2;
        exit 1;
      fi;
      printf '%s\n' 'backgrounded · a1b2c3d4';
    else
      exit 9;
    fi;;
esac
"#).unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            let cli = Cli::for_test(executable, home, Duration::from_secs(1));
            fs::write(
                cli.home.join("inventory"),
                json!([{
                    "kind": "background", "cwd": workspace, "name": "covalent-label", "id": SHORT,
                    "sessionId": UUID, "status": "busy", "pid": 42, "startedAt": 1000,
                }])
                .to_string(),
            )
            .unwrap();
            Self {
                _root: root,
                cli,
                workspace,
            }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.cli.home.join(name)
        }
    }

    #[test]
    fn fake_launch_uses_clean_env_exact_cwd_positional_prompt_and_short_id() {
        let fake = Fake::new();
        // Absolute configured scripts are not accepted as a production Claude binary.
        assert!(Cli::new(fake.cli.executable.clone(), fake.cli.home.clone()).is_err());
        assert!(Cli::new("claude".into(), fake.cli.home.clone()).is_err());
        let prompt = "--exec literal text; $(not-a-command)\nsecond line";
        fake.cli
            .launch(&fake.workspace, "covalent-label", prompt)
            .unwrap();
        let cwd = fake.workspace.canonicalize().unwrap();
        for evidence in ["auth-cwd", "launch-cwd"] {
            assert_eq!(
                fs::read_to_string(fake.file(evidence)).unwrap().trim_end(),
                cwd.to_str().unwrap()
            );
        }
        assert_eq!(fs::read_to_string(fake.file("prompt")).unwrap(), prompt);
        let env = fs::read_to_string(fake.file("child-env")).unwrap();
        let vars: std::collections::HashMap<_, _> = env
            .lines()
            .map(|line| line.split_once('=').unwrap())
            .collect();
        assert_eq!(vars.get("HOME"), Some(&fake.cli.home.to_str().unwrap()));
        assert_eq!(vars.get("PATH"), Some(&TRUSTED_PATH));
        assert_eq!(vars.get("LANG"), Some(&LOCALE));
        // The fixture shell adds PWD (and may add shell bookkeeping); no provider, key,
        // proxy, locale override, or Covalent process configuration was inherited.
        assert!(vars
            .keys()
            .all(|name| matches!(*name, "HOME" | "PATH" | "LANG" | "PWD" | "SHLVL" | "_")));
        let inventory = fake.cli.inventory().unwrap();
        let row = inventory
            .managed("covalent-label", &fake.workspace, Some(UUID))
            .unwrap()
            .unwrap();
        assert_eq!(row.state(), "working");
        let logs = fake
            .cli
            .logs(inventory.selector(&row.id).unwrap(), Some("private task"))
            .unwrap();
        assert_eq!(
            logs.text,
            "useful result\n[prompt redacted]\n[sensitive line redacted]"
        );
        fake.cli.stop(inventory.selector(&row.id).unwrap()).unwrap();
        assert_eq!(
            fs::read_to_string(fake.file("stopped")).unwrap().trim(),
            SHORT
        );
    }

    #[test]
    fn auth_and_capability_fail_before_launch_and_hide_private_output() {
        for (field, value) in [
            ("loggedIn", json!(false)),
            ("authMethod", json!("api_key")),
            ("authMethod", json!("oauth_token")),
            ("authMethod", json!("third_party")),
            ("apiProvider", json!("bedrock")),
            ("subscriptionType", json!("console")),
            ("subscriptionType", Value::Null),
            ("configDirectory", json!("/different-home")),
        ] {
            let fake = Fake::new();
            let mut status: Value = serde_json::from_str(AUTH).unwrap();
            status[field] = value;
            fs::write(fake.file("auth"), status.to_string()).unwrap();
            let error = fake
                .cli
                .launch(&fake.workspace, "covalent-label", "test")
                .unwrap_err();
            assert!(
                matches!(error, LaunchError::BeforeSpawn(ref text) if !text.contains("example.invalid"))
            );
            assert!(!fake.file("launch-cwd").exists());
        }
        let fake = Fake::new();
        fs::write(fake.file("no-all"), "").unwrap();
        let error = fake
            .cli
            .launch(&fake.workspace, "covalent-label", "test")
            .unwrap_err();
        assert!(
            matches!(error, LaunchError::BeforeSpawn(ref text) if text.contains("complete JSON inventory"))
        );
        assert!(!fake.file("auth-cwd").exists());
        assert!(!fake.file("launch-cwd").exists());
        assert!(!subscription_auth(r#"{"loggedIn":false,"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max"}"#.as_bytes(), &fake.cli.home));
    }

    #[test]
    fn settings_overrides_and_unreadable_layers_fail_closed() {
        let fake = Fake::new();
        let main = fake._root.path().join("main");
        let gitdir = main.join(".git/worktrees/branch");
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        fs::write(
            fake.workspace.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        for layer in [
            fake.workspace.join(".claude/settings.json"),
            fake.workspace.join(".claude/settings.local.json"),
            main.join(".claude/settings.local.json"),
            fake.file(".claude/settings.json"),
            fake.file(".claude/remote-settings.json"),
            fake.cli.managed_dir.join("managed-settings.json"),
            fake.cli
                .managed_dir
                .join("managed-settings.d/01-policy.json"),
        ] {
            fs::create_dir_all(layer.parent().unwrap()).unwrap();
            fs::write(
                &layer,
                r#"{"env":{"HTTPS_PROXY":"http://example.invalid"}}"#,
            )
            .unwrap();
            assert!(
                fake.cli.preflight(&fake.workspace).is_err(),
                "unexpectedly accepted {layer:?}"
            );
            assert!(!fake.file("auth-cwd").exists());
            fs::remove_file(&layer).unwrap();
        }
        let file = fake.workspace.join(".claude/settings.json");
        for malformed in [
            r#"{"env": {}, "env": {}}"#,
            r#"{"apiKeyHelper":"must not execute"}"#,
            "not-json",
        ] {
            fs::write(&file, malformed).unwrap();
            assert!(fake.cli.preflight(&fake.workspace).is_err());
            assert!(!fake.file("auth-cwd").exists());
        }
        fs::remove_file(&file).unwrap();
        let credential = fake.file(".claude/.credentials.json");
        fs::write(&credential, "{}^").unwrap();
        std::os::unix::fs::symlink(&credential, &file).unwrap();
        assert!(fake.cli.preflight(&fake.workspace).is_err());
        fs::remove_file(&file).unwrap();
        fs::write(
            &file,
            r#"{"env":{},"model":"sonnet","permissions":{"defaultMode":"default"}}"#,
        )
        .unwrap();
        fake.cli.preflight(&fake.workspace).unwrap();
    }

    #[test]
    fn only_confirmed_trust_refusal_is_classified_as_such() {
        let fake = Fake::new();
        fs::write(fake.file("trust-refusal"), "").unwrap();
        assert!(matches!(
            fake.cli.launch(&fake.workspace, "covalent-label", "test"),
            Err(LaunchError::Trust)
        ));
        for mode in ["stdout", "extra"] {
            fs::write(fake.file("trust-refusal"), mode).unwrap();
            assert!(matches!(
                fake.cli.launch(&fake.workspace, "covalent-label", "test"),
                Err(LaunchError::Uncertain(_))
            ));
        }
        fs::remove_file(fake.file("trust-refusal")).unwrap();
        fs::write(fake.file("unknown-failure"), "").unwrap();
        let error = fake
            .cli
            .launch(&fake.workspace, "covalent-label", "test")
            .unwrap_err();
        assert!(
            matches!(error, LaunchError::Uncertain(ref text) if !text.contains("secret account"))
        );
        assert!(!workspace_not_trusted(b"Workspace not trusted. Run `claude` in /other once and accept the trust prompt, then retry.", &fake.workspace));
    }

    #[test]
    fn replaced_executable_does_not_reuse_capabilities_or_spawn() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("native");
        fs::copy("/bin/ls", &path).unwrap();
        let cli = Cli::new(path.clone(), root.path().into()).unwrap();
        fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        let error = cli
            .control(root.path(), &["--help"], CONTROL_BYTES)
            .err()
            .unwrap();
        assert!(error.contains("executable changed"));
    }

    #[test]
    fn capture_caps_output_and_times_out_without_waiting_for_the_process() {
        let fake = Fake::new();
        let now = Instant::now();
        let timeout = fake
            .cli
            .run(&fake.workspace, &["slow"], Duration::from_millis(40), 1024)
            .err()
            .unwrap();
        assert!(timeout.spawned && timeout.message.contains("timed out"));
        assert!(now.elapsed() < Duration::from_secs(2));
        let flood = fake
            .cli
            .run(&fake.workspace, &["flood"], Duration::from_secs(2), 1024)
            .err()
            .unwrap();
        assert!(flood.spawned && flood.message.contains("capture limit"));
    }

    #[test]
    fn inventory_preserves_stopped_and_non_background_rows_and_rejects_collisions() {
        let target = json!({"kind":"background","cwd":"/target","id":SHORT,"sessionId":UUID,"name":"target","status":"idle","pid":1});
        let stopped = json!({"kind":"background","cwd":"/other","id":"12345678","state":"stopped"});
        let unknown = json!({"kind":"unfamiliar","cwd":"/unknown"});
        let inv = parse_inventory(&serde_json::to_vec(&json!([target, stopped, unknown])).unwrap())
            .unwrap();
        assert_eq!(inv.rows.len(), 3);
        assert_eq!(inv.rows[0].state(), "idle");
        assert_eq!(inv.rows[1].state(), "stopped");
        assert!(!inv.rows[1].is_running());
        assert_eq!(inv.selector(SHORT).unwrap().0, SHORT);
        assert!(inv.selector(UUID).is_err());
        assert!(inv.selector("--all").is_err());
        assert!(inv.selector("a1b2").is_err());
        for other in [
            json!({"kind":"interactive","cwd":"/other","id":SHORT}),
            json!({"kind":"interactive","cwd":"/other","id":"a1b2c3d4-expanded"}),
            json!({"kind":"interactive","cwd":"/other","id":"a1b2"}),
            json!({"kind":"unfamiliar","cwd":"/other","sessionId":"A1B2C3D4-aaaa-4000-a000-0123456789ab"}),
            json!({"kind":"unfamiliar","cwd":"/other","name":"job A1B2C3D4 refactor"}),
        ] {
            let inv =
                parse_inventory(&serde_json::to_vec(&json!([target, other])).unwrap()).unwrap();
            assert!(inv.selector(SHORT).is_err());
        }
        assert!(parse_inventory(br#"[{"cwd":"/x","kind":"interactive","id":1}]"#).is_err());
        assert!(
            parse_inventory(br#"[{"cwd":"/x","kind":"interactive","id":"one","id":"two"}]"#)
                .is_err()
        );
        assert!(parse_inventory(br#"{"items":[]}"#).is_err());
        let cwd = Path::new("/target");
        for duplicate in [
            json!({"kind":"interactive","cwd":"/other","sessionId":UUID.to_ascii_uppercase()}),
            json!({"kind":"interactive","cwd":"/other","id":UUID,"sessionId":"12345678-0000-4000-a000-123456789abc"}),
            json!({"kind":"interactive","cwd":"/other","name":"target"}),
        ] {
            let inv =
                parse_inventory(&serde_json::to_vec(&json!([target, duplicate])).unwrap()).unwrap();
            assert!(inv.managed("target", cwd, None).is_err());
            assert!(inv.managed("target", cwd, Some(UUID)).is_err());
        }
        assert_eq!(
            inv.managed("target", cwd, Some(UUID))
                .unwrap()
                .unwrap()
                .identity(),
            UUID
        );
        assert!(inv.managed("target", cwd, Some(SHORT)).is_err());
        let legacy = json!({"kind":"background","cwd":"/target","id":SHORT,"name":"target"});
        let inv = parse_inventory(&serde_json::to_vec(&json!([legacy])).unwrap()).unwrap();
        assert_eq!(
            inv.managed("target", cwd, Some(SHORT))
                .unwrap()
                .unwrap()
                .identity(),
            SHORT
        );
        for invalid in ["--all", "a1b2", "A1B2C3D4"] {
            let row = json!({"kind":"background","cwd":"/target","id":invalid,"name":"target"});
            let inv = parse_inventory(&serde_json::to_vec(&json!([row])).unwrap()).unwrap();
            assert!(inv.managed("target", cwd, None).is_err());
        }
    }

    #[test]
    fn excerpt_removes_escape_payloads_prompt_echoes_and_secrets_before_clipping() {
        let raw = concat!(
            "\x1b]0;secret title\x07\x1b[31mordinary output\x1b[0m\r\n",
            "\x1b]8;;https://private.example/secret\x1b\\click\x1b]8;;\x1b\\\n",
            "\u{9d}52;c;clipboard secret\u{9c}\x1bPprivate DCS payload\x1b\\safe\u{202e} text\n",
            "later echo: rewrite the parser locally\n",
            "<user>\nalso omit this unknown prompt\n</user>\n",
            "CREDENTIAL_VALUE secret header: Bearer opaque\n",
            "{\"accessToken\": \"would leak\"}\n",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nprivate key body\n-----END OPENSSH PRIVATE KEY-----\n",
            "normal final line\n",
        );
        let log = sanitize_logs(raw.as_bytes(), Some("rewrite the parser locally"));
        assert!(!log.truncated);
        for expected in [
            "ordinary output",
            "click",
            "safe text",
            "normal final line",
            "[prompt redacted]",
        ] {
            assert!(log.text.contains(expected), "{expected}: {}", log.text);
        }
        for forbidden in [
            "secret",
            "private.example",
            "clipboard",
            "rewrite the parser",
            "unknown prompt",
            "opaque",
            "would leak",
            "key body",
            "\x1b",
            "\r",
            "\u{202e}",
        ] {
            assert!(!log.text.contains(forbidden), "{forbidden}: {}", log.text);
        }
        let clipped = sanitize_logs(format!("{}\nlast", "é".repeat(10_000)).as_bytes(), None);
        assert!(
            clipped.truncated
                && clipped.text.len() <= PUBLIC_LOG_BYTES
                && clipped.text.ends_with("last")
        );
        let invalid = sanitize_logs(b"\x9dsecret title", None);
        assert!(invalid.truncated && !invalid.text.contains("secret title"));
    }
}
