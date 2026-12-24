use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::core::error::{AppError, ExitCode};
use crate::core::storage::{XdgPaths, atomic_write_bytes, ensure_private_dir};
use crate::mcp::client::{DEFAULT_RPC_TIMEOUT, StdioMcpSession, read_bounded_line};
use crate::mcp::{McpServerProfile, McpTransport};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

const DAEMON_SUBDIR: &str = "mcp";
const DEFAULT_DAEMON_START_TIMEOUT_MS: u64 = 30_000;
const DAEMON_POLL_INTERVAL_MS: u64 = 25;
const DAEMON_IDLE_POLL_MAX_MS: u64 = 100;
const DAEMON_STATUS_TIMEOUT_MS: u64 = 500;
const DAEMON_STOP_WAIT_MS: u64 = 1_500;
/// A request may wait for two earlier calls before its own turn.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(95);
const MAX_SOCKET_LINE_BYTES: usize = 16 * 1024 * 1024;
const UNIX_SUN_PATH_SAFE_MAX: usize = 100;

fn daemon_start_timeout_ms() -> u64 {
    env::var("CLI_CRAFT_DAEMON_START_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| (500..=120_000).contains(&ms))
        .unwrap_or(DEFAULT_DAEMON_START_TIMEOUT_MS)
}

/// Live status telemetry for a persistent per-server MCP Unix socket daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusInfo {
    pub server: String,
    pub active: bool,
    pub busy: bool,
    pub pid: Option<u32>,
    pub child_pid: Option<u32>,
    pub calls_served: u64,
    pub started_epoch_ms: Option<u128>,
    pub idle_secs: u64,
    pub socket_path: String,
}

/// Result returned by `request_tools_list` over the warm Unix socket daemon.
#[derive(Debug, Clone)]
pub struct DaemonToolsResponse {
    pub tools: Vec<Value>,
    pub daemon_pid: u32,
    pub child_pid: u32,
    pub calls_served: u64,
}

/// Result returned by `call_tool_via_daemon` over the warm Unix socket daemon.
#[derive(Debug, Clone)]
pub struct DaemonCallResponse {
    pub result: Value,
    pub daemon_pid: u32,
    pub child_pid: u32,
    pub calls_served: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct DaemonRequest {
    token: String,
    op: String,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    arguments: Option<Value>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct DaemonResponse {
    ok: bool,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    child_pid: Option<u32>,
    #[serde(default)]
    calls_served: u64,
    #[serde(default)]
    started_epoch_ms: Option<u128>,
    #[serde(default)]
    idle_secs: u64,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    recovery_hint: Option<String>,
}

/// Constant-time byte slice equality check for local session token authentication.
#[must_use]
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Return `$XDG_RUNTIME_DIR/cli-craft/mcp`, or a short private directory in `/tmp`.
///
/// A socket path has about 100 usable characters, and the temporary directory of macOS
/// already takes half of them.
#[must_use]
pub fn runtime_mcp_dir(paths: &XdgPaths) -> PathBuf {
    let dir = paths.runtime_dir.join(DAEMON_SUBDIR);
    let longest_name = "/s-0123456789abcdef.sock".len();
    if cfg!(unix) && dir.as_os_str().len() + longest_name > UNIX_SUN_PATH_SAFE_MAX {
        let user = crate::core::storage::current_uid_suffix();
        let owner = short_hash(&dir.to_string_lossy());
        return PathBuf::from("/tmp").join(format!("cli-craft-{user}-{}", &owner[..8]));
    }
    dir
}

/// Variables that change what a server can reach. Session noise would restart servers for nothing.
fn shapes_backend(key: &str) -> bool {
    const NOISE: &[&str] = &[
        "CLAUDE",
        "CODEX",
        "CURSOR",
        "VSCODE",
        "SSH_",
        "GPG_",
        "DBUS_",
        "XDG_",
        "TERM",
        "GNOME",
        "KDE_",
        "WAYLAND",
        "CLI_CRAFT",
        "FNM_",
        "NVM_",
        "npm_",
    ];
    const KINDS: &[&str] = &[
        "_URL",
        "_URI",
        "_HOST",
        "_ENDPOINT",
        "_PROFILE",
        "_REGION",
        "_ACCOUNT",
        "_PROJECT",
        "_TENANT",
        "_ENV",
        "_DSN",
    ];
    !NOISE.iter().any(|p| key.starts_with(p))
        && (crate::core::security::is_secret_key(key) || KINDS.iter().any(|k| key.ends_with(k)))
}

/// Name of the daemon for one exact profile and credential set. A new token or a new
/// registration gets its own daemon, and the previous one leaves when it becomes idle.
#[must_use]
pub fn instance_name(profile: &McpServerProfile) -> String {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_vec(profile).unwrap_or_default());
    let mut vars: Vec<(String, String)> = env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.to_string_lossy().into_owned())))
        .filter(|(k, _)| shapes_backend(k))
        .collect();
    vars.sort();
    for (key, value) in vars {
        hasher.update(format!("\0{key}={value}"));
    }
    format!("{}+{}", profile.name, encode_hex(&hasher.finalize()[..6]))
}

/// Return the Unix domain socket path for one daemon inside the `0700` runtime dir.
#[must_use]
pub fn socket_path_for(paths: &XdgPaths, instance: &str) -> PathBuf {
    let dir = runtime_mcp_dir(paths);
    let direct = dir.join(format!("{instance}.sock"));
    if direct.as_os_str().len() <= UNIX_SUN_PATH_SAFE_MAX {
        return direct;
    }
    dir.join(format!("s-{}.sock", short_hash(instance)))
}

/// Return the `0600` per-session hex token path for one daemon.
#[must_use]
pub fn token_path_for(paths: &XdgPaths, instance: &str) -> PathBuf {
    socket_path_for(paths, instance).with_extension("token")
}

fn spawn_lock_path_for(paths: &XdgPaths, instance: &str) -> PathBuf {
    runtime_mcp_dir(paths).join(format!(".spawn-{}.lock", short_hash(instance)))
}

/// Held by a daemon for its whole life. It tells a busy daemon from a dead one.
fn life_lock_path(sock: &Path) -> PathBuf {
    sock.with_extension("alive")
}

fn short_hash(text: &str) -> String {
    encode_hex(&Sha256::digest(text.as_bytes())[..8])
}

/// True while a daemon process owns this socket, even if it is busy with a long call.
fn owner_alive(sock: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).open(life_lock_path(sock)) else {
        return false;
    };
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(_) => true,
    }
}

struct Found {
    server: String,
    sock: PathBuf,
    token: PathBuf,
    /// None while the daemon is busy with another call.
    status: Option<DaemonResponse>,
}

/// List live daemons and forget sockets whose owner is gone.
fn running(paths: &XdgPaths) -> Vec<Found> {
    let Ok(entries) = fs::read_dir(runtime_mcp_dir(paths)) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for sock in entries.flatten().map(|e| e.path()) {
        if sock.extension().and_then(|e| e.to_str()) != Some("sock") {
            continue;
        }
        let token = sock.with_extension("token");
        let status = send_authenticated_request_at_paths(
            &sock,
            &token,
            "status",
            None,
            Duration::from_millis(DAEMON_STATUS_TIMEOUT_MS),
        )
        .ok()
        .filter(|r| r.ok);
        if status.is_none() && !owner_alive(&sock) {
            continue;
        }
        let stem = sock.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let server = status
            .as_ref()
            .and_then(|r| r.server.clone())
            .unwrap_or_else(|| stem.rsplit_once('+').map_or(stem, |(s, _)| s).to_owned());
        found.push(Found {
            server,
            sock,
            token,
            status,
        });
    }
    found.sort_by(|a, b| a.sock.cmp(&b.sock));
    found
}

/// Fast non-mutating liveness check for any daemon of a server.
#[must_use]
pub fn is_daemon_active(paths: &XdgPaths, server: &str) -> bool {
    running(paths).iter().any(|d| d.server == server)
}

fn responds(paths: &XdgPaths, instance: &str) -> bool {
    socket_path_for(paths, instance).exists()
        && send_authenticated_request(
            paths,
            instance,
            "status",
            None,
            Duration::from_millis(DAEMON_STATUS_TIMEOUT_MS),
        )
        .is_ok_and(|resp| resp.ok)
}

/// Ready means answering, or alive with a socket where a request can wait for its turn.
fn is_ready(paths: &XdgPaths, instance: &str) -> bool {
    let sock = socket_path_for(paths, instance);
    responds(paths, instance)
        || (sock.exists() && token_path_for(paths, instance).exists() && owner_alive(&sock))
}

/// Status of every live daemon of a server, or one inactive entry.
#[must_use]
pub fn query_daemon_status(
    paths: &XdgPaths,
    server: &str,
    default_idle_secs: u64,
) -> Vec<DaemonStatusInfo> {
    let live: Vec<DaemonStatusInfo> = running(paths)
        .into_iter()
        .filter(|d| d.server == server)
        .map(|d| {
            let socket_path = d.sock.to_string_lossy().into_owned();
            let status = d.status.as_ref();
            DaemonStatusInfo {
                server: server.to_owned(),
                active: true,
                busy: status.is_none(),
                pid: status.and_then(|r| r.pid),
                child_pid: status.and_then(|r| r.child_pid),
                calls_served: status.map_or(0, |r| r.calls_served),
                started_epoch_ms: status.and_then(|r| r.started_epoch_ms),
                idle_secs: status.map_or(default_idle_secs, |r| r.idle_secs),
                socket_path,
            }
        })
        .collect();
    if !live.is_empty() {
        return live;
    }
    vec![DaemonStatusInfo {
        server: server.to_owned(),
        active: false,
        busy: false,
        pid: None,
        child_pid: None,
        calls_served: 0,
        started_epoch_ms: None,
        idle_secs: default_idle_secs,
        socket_path: runtime_mcp_dir(paths)
            .join(format!("{server}.sock"))
            .to_string_lossy()
            .into_owned(),
    }]
}

/// Names of servers with a live daemon, without creating any directories.
#[must_use]
pub fn list_socket_server_names(paths: &XdgPaths) -> Vec<String> {
    let mut names: Vec<String> = running(paths).into_iter().map(|d| d.server).collect();
    names.sort();
    names.dedup();
    names
}

/// Ask every daemon of a server to stop. A busy daemon stops after its current call.
pub fn stop_daemon(paths: &XdgPaths, server: &str) -> Result<bool, AppError> {
    let mut stopped = false;
    for daemon in running(paths).into_iter().filter(|d| d.server == server) {
        let wait = if daemon.status.is_some() {
            Duration::from_millis(DAEMON_STOP_WAIT_MS)
        } else {
            DEFAULT_RPC_TIMEOUT
        };
        stopped |=
            send_authenticated_request_at_paths(&daemon.sock, &daemon.token, "stop", None, wait)
                .is_ok_and(|r| r.ok);
        let deadline = Instant::now() + Duration::from_millis(DAEMON_STOP_WAIT_MS);
        while Instant::now() < deadline && owner_alive(&daemon.sock) {
            thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
        }
    }
    Ok(stopped)
}

/// Ensure a persistent Unix socket daemon is running for a stdio MCP profile,
/// auto-spawning `current_exe() --mcp-daemon-serve <server>` detached when absent.
pub fn ensure_daemon_running(paths: &XdgPaths, profile: &McpServerProfile) -> Result<(), AppError> {
    if profile.transport != McpTransport::Stdio {
        return Err(AppError::validation(
            "DAEMON_REQUIRES_STDIO",
            format!(
                "MCP server '{}' uses HTTP transport and does not run a stdio daemon",
                profile.name
            ),
            "HTTP MCP servers are called directly over Streamable HTTP.",
        ));
    }

    let instance = instance_name(profile);
    if is_ready(paths, &instance) {
        return Ok(());
    }

    ensure_secure_runtime_dir(paths)?;
    let lock_path = spawn_lock_path_for(paths, &instance);
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| {
            AppError::operational(
                "DAEMON_LOCK_FAILED",
                format!(
                    "Failed to open daemon startup lock '{}': {e}",
                    lock_path.display()
                ),
                "Verify XDG_RUNTIME_DIR permissions and retry.",
            )
        })?;

    lock_file.lock().map_err(|e| {
        AppError::transient(
            "DAEMON_LOCK_BUSY",
            format!("Failed to lock daemon startup coordinator: {e}"),
            "Another process is starting the daemon; retry shortly.",
        )
        .with_retry_after_ms(200)
    })?;

    let res = (|| -> Result<(), AppError> {
        if is_ready(paths, &instance) {
            return Ok(());
        }

        let exe = env::current_exe().map_err(|e| {
            AppError::operational(
                "CURRENT_EXE_FAILED",
                format!("Failed to locate cli-craft binary for daemon spawn: {e}"),
                "Verify the cli-craft executable path and retry.",
            )
        })?;

        let mut cmd = Command::new(&exe);
        cmd.args(["--mcp-daemon-serve", &profile.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Ctrl-C in the terminal of the first caller must not close a shared session.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

        for (key, dir) in [
            ("XDG_CONFIG_HOME", &paths.config_dir),
            ("XDG_DATA_HOME", &paths.data_dir),
            ("XDG_STATE_HOME", &paths.state_dir),
            ("XDG_CACHE_HOME", &paths.cache_dir),
            ("XDG_RUNTIME_DIR", &paths.runtime_dir),
        ] {
            if let Some(parent) = dir.parent() {
                cmd.env(key, parent);
            }
        }

        let mut child = cmd.spawn().map_err(|e| {
            AppError::operational(
                "DAEMON_SPAWN_FAILED",
                format!(
                    "Failed to spawn persistent MCP daemon for '{}': {e}",
                    profile.name
                ),
                "Verify cli-craft permissions and XDG_RUNTIME_DIR.",
            )
        })?;

        let start_timeout_ms = daemon_start_timeout_ms();
        let deadline = Instant::now() + Duration::from_millis(start_timeout_ms);
        while Instant::now() < deadline {
            if is_ready(paths, &instance) {
                return Ok(());
            }
            if let Ok(Some(status)) = child.try_wait() {
                if is_ready(paths, &instance) {
                    return Ok(());
                }
                return Err(AppError::operational(
                    "DAEMON_START_EXITED",
                    format!(
                        "Persistent MCP daemon for '{}' exited early (status {}) before binding socket",
                        profile.name, status
                    ),
                    "Check the registered MCP command and arguments with 'cli-craft mcp list --json'.",
                )
                .with_details(json!({ "server": profile.name })));
            }
            thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
        }

        Err(AppError::transient(
            "DAEMON_START_TIMEOUT",
            format!(
                "Timed out after {}ms waiting for MCP daemon '{}' to become ready",
                start_timeout_ms, profile.name
            ),
            "Retry the command, increase CLI_CRAFT_DAEMON_START_TIMEOUT_MS, or inspect daemon state with 'cli-craft mcp daemon status --json'.",
        )
        .with_retry_after_ms(500)
        .with_details(json!({ "server": profile.name })))
    })();

    let _ = lock_file.unlock();
    res
}

/// Request `tools/list` through the warm persistent Unix socket daemon.
pub fn request_tools_list(
    paths: &XdgPaths,
    profile: &McpServerProfile,
) -> Result<DaemonToolsResponse, AppError> {
    ensure_daemon_running(paths, profile)?;
    let resp = send_authenticated_request(
        paths,
        &instance_name(profile),
        "tools_list",
        None,
        QUEUE_TIMEOUT,
    )?;
    if !resp.ok {
        return Err(daemon_error_to_app_error(&resp, &profile.name));
    }
    let tools = resp.data.as_array().cloned().ok_or_else(|| {
        AppError::operational(
            "DAEMON_PROTOCOL_ERROR",
            "MCP daemon returned non-array payload for tools_list",
            "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
        )
    })?;
    Ok(DaemonToolsResponse {
        tools,
        daemon_pid: resp.pid.unwrap_or(0),
        child_pid: resp.child_pid.unwrap_or(0),
        calls_served: resp.calls_served,
    })
}

/// Invoke `tools/call` through the warm persistent Unix socket daemon.
pub fn call_tool_via_daemon(
    paths: &XdgPaths,
    profile: &McpServerProfile,
    tool: &str,
    arguments: &Value,
) -> Result<DaemonCallResponse, AppError> {
    call_tool_within(paths, profile, tool, arguments, DEFAULT_RPC_TIMEOUT)
}

/// Same call with the time limit of the caller.
pub fn call_tool_within(
    paths: &XdgPaths,
    profile: &McpServerProfile,
    tool: &str,
    arguments: &Value,
    limit: Duration,
) -> Result<DaemonCallResponse, AppError> {
    ensure_daemon_running(paths, profile)?;
    let resp = send_authenticated_request(
        paths,
        &instance_name(profile),
        "tools_call",
        Some((tool.to_string(), arguments.clone(), limit)),
        QUEUE_TIMEOUT + limit,
    )?;
    if !resp.ok {
        return Err(daemon_error_to_app_error(&resp, &profile.name));
    }
    Ok(DaemonCallResponse {
        result: resp.data,
        daemon_pid: resp.pid.unwrap_or(0),
        child_pid: resp.child_pid.unwrap_or(0),
        calls_served: resp.calls_served,
    })
}

/// Run the persistent Unix domain socket MCP daemon blocking until `stop` or `idle_secs` expiry.
pub fn serve_daemon_with_paths(
    paths: &XdgPaths,
    profile: &McpServerProfile,
) -> Result<(), AppError> {
    serve_daemon_with_hooks(paths, profile, None, None)
}

/// Blocking Unix domain socket daemon server with optional readiness and shutdown hooks for tests.
#[cfg(unix)]
pub fn serve_daemon_with_hooks(
    paths: &XdgPaths,
    profile: &McpServerProfile,
    ready_tx: Option<mpsc::Sender<Result<(), AppError>>>,
    shutdown_flag: Option<Arc<AtomicBool>>,
) -> Result<(), AppError> {
    if profile.transport != McpTransport::Stdio {
        let err = AppError::validation(
            "DAEMON_REQUIRES_STDIO",
            format!(
                "Cannot start stdio daemon for non-stdio MCP server '{}'",
                profile.name
            ),
            "Only stdio MCP servers use the persistent Unix socket daemon.",
        );
        if let Some(tx) = ready_tx {
            let _ = tx.send(Err(err.clone()));
        }
        return Err(err);
    }

    let command = match profile.command.as_deref() {
        Some(c) if !c.trim().is_empty() => c,
        _ => {
            let err = AppError::validation(
                "INVALID_SERVER_PROFILE",
                format!("Stdio MCP server '{}' is missing a command", profile.name),
                "Re-register the server with --command.",
            );
            if let Some(tx) = ready_tx {
                let _ = tx.send(Err(err.clone()));
            }
            return Err(err);
        }
    };

    if let Err(err) = ensure_secure_runtime_dir(paths) {
        if let Some(tx) = ready_tx {
            let _ = tx.send(Err(err.clone()));
        }
        return Err(err);
    }

    let instance = instance_name(profile);
    let sock_path = socket_path_for(paths, &instance);
    let token_path = token_path_for(paths, &instance);

    // One owner per instance, for the whole life of the process. A status probe holds this
    // lock for an instant, so try a few times before leaving it to another daemon.
    let life = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(life_lock_path(&sock_path))
        .map_err(|e| {
            AppError::operational(
                "DAEMON_LOCK_FAILED",
                format!("Failed to open daemon ownership lock: {e}"),
                "Verify XDG_RUNTIME_DIR permissions and retry.",
            )
        });
    let life = match life {
        Ok(file) => file,
        Err(err) => {
            if let Some(tx) = ready_tx {
                let _ = tx.send(Err(err.clone()));
            }
            return Err(err);
        }
    };
    if !(0..20).any(|_| {
        let owned = life.try_lock().is_ok();
        if !owned {
            thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
        }
        owned
    }) {
        if let Some(tx) = ready_tx {
            let _ = tx.send(Ok(()));
        }
        return Ok(());
    }

    // This process owns the instance, so any leftover files belong to a dead daemon.
    let _ = fs::remove_file(&sock_path);
    let _ = fs::remove_file(&token_path);

    // Start and initialize the warm stdio MCP server session upfront.
    let mut session = match StdioMcpSession::connect(command, &profile.args, DEFAULT_RPC_TIMEOUT) {
        Ok(s) => s,
        Err(err) => {
            if let Some(tx) = ready_tx {
                let _ = tx.send(Err(err.clone()));
            }
            return Err(err);
        }
    };

    let session_token = match generate_session_token() {
        Ok(tok) => tok,
        Err(err) => {
            session.shutdown();
            if let Some(tx) = ready_tx {
                let _ = tx.send(Err(err.clone()));
            }
            return Err(err);
        }
    };
    if let Err(err) = atomic_write_bytes(&token_path, session_token.as_bytes(), true) {
        session.shutdown();
        if let Some(tx) = ready_tx {
            let _ = tx.send(Err(err.clone()));
        }
        return Err(err);
    }

    let listener = match UnixListener::bind(&sock_path) {
        Ok(l) => l,
        Err(e) => {
            session.shutdown();
            let _ = fs::remove_file(&token_path);
            let err = AppError::operational(
                "SOCKET_BIND_FAILED",
                format!(
                    "Failed to bind MCP daemon Unix socket '{}': {e}",
                    sock_path.display()
                ),
                "Verify XDG_RUNTIME_DIR permissions and socket path length.",
            );
            if let Some(tx) = ready_tx {
                let _ = tx.send(Err(err.clone()));
            }
            return Err(err);
        }
    };

    // Restrict socket file permissions strictly to owner (0600).
    if let Err(e) = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)) {
        drop(listener);
        session.shutdown();
        let _ = fs::remove_file(&sock_path);
        let _ = fs::remove_file(&token_path);
        let err = AppError::operational(
            "CHMOD_FAILED",
            format!("Failed to set 0600 permissions on daemon socket: {e}"),
            "Verify filesystem supports POSIX permissions.",
        );
        if let Some(tx) = ready_tx {
            let _ = tx.send(Err(err.clone()));
        }
        return Err(err);
    }

    if let Err(e) = listener.set_nonblocking(true) {
        drop(listener);
        session.shutdown();
        let _ = fs::remove_file(&sock_path);
        let _ = fs::remove_file(&token_path);
        let err = AppError::operational(
            "SOCKET_CONFIG_FAILED",
            format!("Failed to configure non-blocking daemon socket: {e}"),
            "Retry the command.",
        );
        if let Some(tx) = ready_tx {
            let _ = tx.send(Err(err.clone()));
        }
        return Err(err);
    }

    // RAII guard ensures socket and token files are ALWAYS cleaned up on exit.
    let _cleanup = DaemonCleanupGuard {
        socket_path: sock_path,
        token_path,
    };

    let pid = std::process::id();
    let started_epoch_ms = current_epoch_ms();
    let idle_secs = profile.idle_secs.max(1);
    let idle_limit = Duration::from_secs(idle_secs);
    let mut calls_served: u64 = 0;
    let mut last_activity = Instant::now();

    if let Some(tx) = ready_tx {
        let _ = tx.send(Ok(()));
    }

    let mut idle_sleep_ms = 5_u64;
    loop {
        if let Some(ref flag) = shutdown_flag
            && flag.load(Ordering::Relaxed)
        {
            break;
        }

        match listener.accept() {
            Ok((stream, _addr)) => {
                idle_sleep_ms = 5;
                let should_stop = handle_connection(
                    stream,
                    &session_token,
                    profile,
                    command,
                    &mut session,
                    pid,
                    started_epoch_ms,
                    idle_secs,
                    &mut calls_served,
                );
                // A long call must not count as idle time.
                last_activity = Instant::now();
                if should_stop {
                    break;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if last_activity.elapsed() >= idle_limit {
                    break;
                }
                thread::sleep(Duration::from_millis(idle_sleep_ms));
                idle_sleep_ms = (idle_sleep_ms.saturating_mul(2)).min(DAEMON_IDLE_POLL_MAX_MS);
            }
            Err(_) => {
                if last_activity.elapsed() >= idle_limit {
                    break;
                }
                thread::sleep(Duration::from_millis(idle_sleep_ms));
                idle_sleep_ms = (idle_sleep_ms.saturating_mul(2)).min(DAEMON_IDLE_POLL_MAX_MS);
            }
        }
    }

    session.shutdown();
    Ok(())
}

#[cfg(not(unix))]
pub fn serve_daemon_with_hooks(
    _paths: &XdgPaths,
    _profile: &McpServerProfile,
    ready_tx: Option<mpsc::Sender<Result<(), AppError>>>,
    _shutdown_flag: Option<Arc<AtomicBool>>,
) -> Result<(), AppError> {
    let err = AppError::operational(
        "UNSUPPORTED_PLATFORM",
        "Unix domain socket MCP daemon requires a Unix platform",
        "Use direct MCP invocation on non-Unix platforms.",
    );
    if let Some(tx) = ready_tx {
        let _ = tx.send(Err(err.clone()));
    }
    Err(err)
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn handle_connection(
    mut stream: UnixStream,
    expected_token: &str,
    profile: &McpServerProfile,
    command: &str,
    session: &mut StdioMcpSession,
    pid: u32,
    started_epoch_ms: u128,
    idle_secs: u64,
    calls_served: &mut u64,
) -> bool {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(DEFAULT_RPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(DEFAULT_RPC_TIMEOUT));

    let Ok(cloned) = stream.try_clone() else {
        return false;
    };
    let mut reader = BufReader::new(cloned);
    let line = match read_bounded_line(&mut reader, MAX_SOCKET_LINE_BYTES) {
        Ok(Some(l)) => l,
        _ => return false,
    };

    let req: DaemonRequest = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(e) => {
            let resp = error_response(
                "DAEMON_BAD_REQUEST",
                ExitCode::Validation,
                format!("Malformed daemon request: {e}"),
                "Use cli-craft mcp subcommands to communicate with the daemon.",
            );
            write_daemon_response(&mut stream, &resp);
            return false;
        }
    };

    if !constant_time_eq(req.token.as_bytes(), expected_token.as_bytes()) {
        let resp = error_response(
            "DAEMON_UNAUTHORIZED",
            ExitCode::Auth,
            "Invalid daemon session token".to_string(),
            "Verify XDG_RUNTIME_DIR token permissions or restart the daemon with 'cli-craft mcp daemon stop'.",
        );
        write_daemon_response(&mut stream, &resp);
        return false;
    }

    match req.op.as_str() {
        "status" => {
            let resp = DaemonResponse {
                ok: true,
                server: Some(profile.name.clone()),
                pid: Some(pid),
                child_pid: Some(session.child_pid()),
                calls_served: *calls_served,
                started_epoch_ms: Some(started_epoch_ms),
                idle_secs,
                data: json!({
                    "active": true,
                    "child_alive": session.is_alive(),
                }),
                error_code: None,
                exit_code: None,
                message: None,
                recovery_hint: None,
            };
            write_daemon_response(&mut stream, &resp);
            false
        }
        "stop" => {
            let resp = DaemonResponse {
                ok: true,
                server: Some(profile.name.clone()),
                pid: Some(pid),
                child_pid: Some(session.child_pid()),
                calls_served: *calls_served,
                started_epoch_ms: Some(started_epoch_ms),
                idle_secs,
                data: json!({ "stopping": true }),
                error_code: None,
                exit_code: None,
                message: None,
                recovery_hint: None,
            };
            write_daemon_response(&mut stream, &resp);
            true
        }
        "tools_list" => {
            if let Err(err) = ensure_session_alive(session, command, &profile.args) {
                write_daemon_response(&mut stream, &app_error_to_response(&err));
                return false;
            }
            match session.list_tools(DEFAULT_RPC_TIMEOUT) {
                Ok(tools) => {
                    *calls_served = calls_served.saturating_add(1);
                    let resp = DaemonResponse {
                        ok: true,
                        server: Some(profile.name.clone()),
                        pid: Some(pid),
                        child_pid: Some(session.child_pid()),
                        calls_served: *calls_served,
                        started_epoch_ms: Some(started_epoch_ms),
                        idle_secs,
                        data: Value::Array(tools),
                        error_code: None,
                        exit_code: None,
                        message: None,
                        recovery_hint: None,
                    };
                    write_daemon_response(&mut stream, &resp);
                }
                Err(err) => {
                    write_daemon_response(&mut stream, &app_error_to_response(&err));
                }
            }
            false
        }
        "tools_call" => {
            let Some(tool) = req.tool else {
                let resp = error_response(
                    "MISSING_TOOL_NAME",
                    ExitCode::Validation,
                    "Missing tool name in daemon tools_call request".to_string(),
                    "Pass --tool <TOOL>.",
                );
                write_daemon_response(&mut stream, &resp);
                return false;
            };
            let arguments = req.arguments.unwrap_or_else(|| json!({}));
            if let Err(err) = ensure_session_alive(session, command, &profile.args) {
                write_daemon_response(&mut stream, &app_error_to_response(&err));
                return false;
            }
            let limit = req.timeout_ms.map_or(DEFAULT_RPC_TIMEOUT, |ms| {
                Duration::from_millis(ms.min(86_400_000))
            });
            match session.call_tool(&tool, &arguments, limit) {
                Ok(result) => {
                    *calls_served = calls_served.saturating_add(1);
                    let resp = DaemonResponse {
                        ok: true,
                        server: Some(profile.name.clone()),
                        pid: Some(pid),
                        child_pid: Some(session.child_pid()),
                        calls_served: *calls_served,
                        started_epoch_ms: Some(started_epoch_ms),
                        idle_secs,
                        data: result,
                        error_code: None,
                        exit_code: None,
                        message: None,
                        recovery_hint: None,
                    };
                    write_daemon_response(&mut stream, &resp);
                }
                Err(err) => {
                    write_daemon_response(&mut stream, &app_error_to_response(&err));
                }
            }
            false
        }
        other => {
            let resp = error_response(
                "UNKNOWN_DAEMON_OP",
                ExitCode::Validation,
                format!("Unsupported daemon operation '{other}'"),
                "Supported operations: status, tools_list, tools_call, stop.",
            );
            write_daemon_response(&mut stream, &resp);
            false
        }
    }
}

fn ensure_session_alive(
    session: &mut StdioMcpSession,
    command: &str,
    args: &[String],
) -> Result<(), AppError> {
    if session.is_alive() {
        return Ok(());
    }
    let fresh = StdioMcpSession::connect(command, args, DEFAULT_RPC_TIMEOUT)?;
    *session = fresh;
    Ok(())
}

#[cfg(unix)]
fn write_daemon_response(stream: &mut UnixStream, resp: &DaemonResponse) {
    if let Ok(mut serialized) = serde_json::to_string(resp) {
        serialized.push('\n');
        let _ = stream.write_all(serialized.as_bytes());
        let _ = stream.flush();
    }
}

fn send_authenticated_request(
    paths: &XdgPaths,
    instance: &str,
    op: &str,
    call: Option<(String, Value, Duration)>,
    timeout: Duration,
) -> Result<DaemonResponse, AppError> {
    let sock = socket_path_for(paths, instance);
    let token_path = token_path_for(paths, instance);
    send_authenticated_request_at_paths(&sock, &token_path, op, call, timeout)
}

#[cfg(unix)]
fn send_authenticated_request_at_paths(
    sock_path: &Path,
    token_path: &Path,
    op: &str,
    call: Option<(String, Value, Duration)>,
    timeout: Duration,
) -> Result<DaemonResponse, AppError> {
    let token = fs::read_to_string(token_path)
        .map_err(|e| {
            AppError::new(
                ExitCode::Auth,
                "DAEMON_TOKEN_READ_FAILED",
                format!(
                    "Failed to read MCP daemon session token '{}': {e}",
                    token_path.display()
                ),
                "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
            )
        })?
        .trim()
        .to_string();

    send_raw_request(sock_path, &token, op, call, timeout)
}

#[cfg(not(unix))]
fn send_authenticated_request_at_paths(
    _sock_path: &Path,
    _token_path: &Path,
    _op: &str,
    _call: Option<(String, Value, Duration)>,
    _timeout: Duration,
) -> Result<DaemonResponse, AppError> {
    Err(AppError::operational(
        "UNSUPPORTED_PLATFORM",
        "Unix domain socket MCP daemon requires a Unix platform",
        "Use direct MCP invocation on non-Unix platforms.",
    ))
}

#[cfg(unix)]
fn send_raw_request(
    sock_path: &Path,
    token: &str,
    op: &str,
    call: Option<(String, Value, Duration)>,
    timeout: Duration,
) -> Result<DaemonResponse, AppError> {
    let mut stream = UnixStream::connect(sock_path).map_err(|e| {
        AppError::transient(
            "DAEMON_CONNECT_FAILED",
            format!(
                "Failed to connect to MCP daemon socket '{}': {e}",
                sock_path.display()
            ),
            "Retry the command or run 'cli-craft mcp daemon status --json'.",
        )
        .with_retry_after_ms(250)
    })?;

    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let (tool, arguments, limit) = call.map_or((None, None, None), |(tool, arguments, limit)| {
        (Some(tool), Some(arguments), Some(limit))
    });
    let req = DaemonRequest {
        token: token.to_string(),
        op: op.to_string(),
        tool,
        arguments,
        timeout_ms: limit.and_then(|t| u64::try_from(t.as_millis()).ok()),
    };
    let mut line = serde_json::to_string(&req).map_err(|e| {
        AppError::operational(
            "SERIALIZE_FAILED",
            format!("Failed to serialize daemon request: {e}"),
            "Retry the command.",
        )
    })?;
    line.push('\n');

    stream.write_all(line.as_bytes()).map_err(|e| {
        AppError::transient(
            "DAEMON_WRITE_FAILED",
            format!("Failed writing request to MCP daemon: {e}"),
            "Retry the command.",
        )
        .with_retry_after_ms(250)
    })?;
    stream.flush().map_err(|e| {
        AppError::transient(
            "DAEMON_WRITE_FAILED",
            format!("Failed flushing request to MCP daemon: {e}"),
            "Retry the command.",
        )
        .with_retry_after_ms(250)
    })?;

    let mut reader = BufReader::new(stream);
    let raw = read_bounded_line(&mut reader, MAX_SOCKET_LINE_BYTES)
        .map_err(|e| {
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) {
                let timed_out = AppError::transient(
                    "DAEMON_TIMEOUT",
                    format!("Timed out waiting for MCP daemon response to '{op}'"),
                    "Inspect daemon health with 'cli-craft mcp daemon status --json'. After a tool call, check its effect before trying again.",
                );
                if op == "tools_call" {
                    timed_out.without_retry()
                } else {
                    timed_out.with_retry_after_ms(500)
                }
            } else {
                AppError::operational(
                    "DAEMON_READ_FAILED",
                    format!("Failed reading MCP daemon response: {e}"),
                    "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
                )
            }
        })?
        .ok_or_else(|| {
            AppError::operational(
                "DAEMON_EOF",
                "MCP daemon closed connection before sending a response",
                "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
            )
        })?;

    serde_json::from_str::<DaemonResponse>(raw.trim()).map_err(|e| {
        AppError::operational(
            "DAEMON_INVALID_RESPONSE",
            format!("MCP daemon returned malformed JSON response: {e}"),
            "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
        )
    })
}

fn ensure_secure_runtime_dir(paths: &XdgPaths) -> Result<PathBuf, AppError> {
    ensure_private_dir(&paths.runtime_dir)?;
    let mcp_dir = runtime_mcp_dir(paths);
    ensure_private_dir(&mcp_dir)?;
    Ok(mcp_dir)
}

fn generate_session_token() -> Result<String, AppError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| {
        AppError::operational(
            "CSPRNG_FAILED",
            format!("Failed to generate cryptographically secure daemon session token: {e}"),
            "Verify OS entropy source availability and retry.",
        )
    })?;
    Ok(encode_hex(&raw))
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn current_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn error_response(code: &str, exit_code: ExitCode, message: String, hint: &str) -> DaemonResponse {
    DaemonResponse {
        ok: false,
        server: None,
        pid: None,
        child_pid: None,
        calls_served: 0,
        started_epoch_ms: None,
        idle_secs: 0,
        data: Value::Null,
        error_code: Some(code.to_string()),
        exit_code: Some(exit_code.as_i32()),
        message: Some(message),
        recovery_hint: Some(hint.to_string()),
    }
}

fn app_error_to_response(err: &AppError) -> DaemonResponse {
    DaemonResponse {
        ok: false,
        server: None,
        pid: None,
        child_pid: None,
        calls_served: 0,
        started_epoch_ms: None,
        idle_secs: 0,
        data: err.details.clone(),
        error_code: Some(err.code.clone()),
        exit_code: Some(err.exit_code.as_i32()),
        message: Some(err.message.clone()),
        recovery_hint: Some(err.recovery_hint.clone()),
    }
}

fn daemon_error_to_app_error(resp: &DaemonResponse, server: &str) -> AppError {
    let exit_code = match resp.exit_code.unwrap_or(ExitCode::Operational.as_i32()) {
        2 => ExitCode::Usage,
        3 => ExitCode::Validation,
        4 => ExitCode::Auth,
        5 => ExitCode::Transient,
        6 => ExitCode::NotFound,
        _ => ExitCode::Operational,
    };
    let code = resp
        .error_code
        .clone()
        .unwrap_or_else(|| "DAEMON_RPC_ERROR".to_string());
    let message = resp
        .message
        .clone()
        .unwrap_or_else(|| format!("MCP daemon for '{server}' returned an error"));
    let hint = resp.recovery_hint.clone().unwrap_or_else(|| {
        "Inspect daemon status with 'cli-craft mcp daemon status --json'.".to_string()
    });
    let mut err = AppError::new(exit_code, code, message, hint);
    if !resp.data.is_null() {
        err = err.with_details(resp.data.clone());
    }
    err
}

struct DaemonCleanupGuard {
    socket_path: PathBuf,
    token_path: PathBuf,
}

impl Drop for DaemonCleanupGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
        let _ = fs::remove_file(&self.token_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_handles_matching_and_differing_slices() {
        assert!(constant_time_eq(b"abcdef0123", b"abcdef0123"));
        assert!(!constant_time_eq(b"abcdef0123", b"abcdef0124"));
        assert!(!constant_time_eq(b"short", b"longer"));
        assert!(constant_time_eq(b"", b""));
    }

    #[cfg(unix)]
    #[test]
    fn socket_paths_fit_in_long_runtime_directories() {
        let long = PathBuf::from(format!("/var/folders/{}/T/run/cli-craft", "x".repeat(70)));
        let paths = XdgPaths {
            config_dir: long.clone(),
            data_dir: long.clone(),
            state_dir: long.clone(),
            cache_dir: long.clone(),
            runtime_dir: long,
        };
        for instance in [
            "a+0123456789ab",
            &format!("{}+0123456789ab", "n".repeat(60)),
        ] {
            let sock = socket_path_for(&paths, instance);
            assert!(
                sock.as_os_str().len() <= UNIX_SUN_PATH_SAFE_MAX,
                "{}",
                sock.display()
            );
            assert!(sock.starts_with("/tmp"));
        }
    }

    #[test]
    fn generate_session_token_produces_64_hex_chars_and_unique_values() {
        let t1 = generate_session_token().expect("token 1");
        let t2 = generate_session_token().expect("token 2");
        assert_eq!(t1.len(), 64);
        assert_eq!(t2.len(), 64);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t1, t2);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_invalid_token_and_enforces_0700_dir_and_0600_token_and_idle_shutdown() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let base = tmp.path();
        let script = base.join("mock_mcp.py");
        fs::write(
            &script,
            r#"import json, os, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "mock", "version": "1.0"}}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/list":
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"tools": [{"name": "ping", "description": "Return server PID", "inputSchema": {"type": "object", "properties": {}, "required": []}}]}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": str(os.getpid())}], "isError": False}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        )
        .expect("write mock python server");

        let paths = XdgPaths {
            config_dir: base.join("cfg").join("cli-craft"),
            data_dir: base.join("data").join("cli-craft"),
            state_dir: base.join("state").join("cli-craft"),
            cache_dir: base.join("cache").join("cli-craft"),
            runtime_dir: base.join("run").join("cli-craft"),
        };

        let profile = McpServerProfile {
            name: "idle-test".to_string(),
            transport: McpTransport::Stdio,
            command: Some("python3".to_string()),
            args: vec![script.to_string_lossy().into_owned()],
            url: None,
            header_env: std::collections::BTreeMap::new(),
            idle_secs: 1,
        };

        let (ready_tx, ready_rx) = mpsc::channel();
        let paths_clone = paths.clone();
        let profile_clone = profile.clone();
        let handle = thread::spawn(move || {
            serve_daemon_with_hooks(&paths_clone, &profile_clone, Some(ready_tx), None)
        });

        ready_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("daemon ready signal")
            .expect("daemon started cleanly");

        // Verify 0700 runtime dir and 0600 token & socket files!
        let mcp_dir = runtime_mcp_dir(&paths);
        let dir_mode = fs::metadata(&mcp_dir)
            .expect("dir meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);

        let token_path = token_path_for(&paths, &instance_name(&profile));
        let token_mode = fs::metadata(&token_path)
            .expect("token meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(token_mode, 0o600);

        let sock_path = socket_path_for(&paths, &instance_name(&profile));
        let sock_mode = fs::metadata(&sock_path)
            .expect("sock meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(sock_mode, 0o600);

        // Unauthorized request with wrong token MUST be rejected!
        let bad_resp = send_raw_request(
            &sock_path,
            "0000000000000000000000000000000000000000000000000000000000000000",
            "status",
            None,
            Duration::from_secs(2),
        )
        .expect("received unauthorized envelope");
        assert!(!bad_resp.ok);
        assert_eq!(bad_resp.error_code.as_deref(), Some("DAEMON_UNAUTHORIZED"));
        assert_eq!(bad_resp.exit_code, Some(ExitCode::Auth.as_i32()));

        // Wait for 1-second automatic idle shutdown and confirm cleanup!
        let res = handle.join().expect("daemon thread joined");
        assert!(res.is_ok());
        assert!(
            !sock_path.exists(),
            "socket file must be removed on idle exit"
        );
        assert!(
            !token_path.exists(),
            "token file must be removed on idle exit"
        );
    }
}
