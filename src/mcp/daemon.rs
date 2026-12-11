use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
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
use crate::core::storage::{XdgPaths, atomic_write_bytes};
use crate::mcp::client::{DEFAULT_RPC_TIMEOUT, StdioMcpSession};
use crate::mcp::{McpServerProfile, McpTransport};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

const DAEMON_SUBDIR: &str = "mcp";
const DAEMON_START_TIMEOUT_MS: u64 = 4_000;
const DAEMON_POLL_INTERVAL_MS: u64 = 25;
const DAEMON_STATUS_TIMEOUT_MS: u64 = 500;
const DAEMON_STOP_WAIT_MS: u64 = 1_500;
const MAX_SOCKET_LINE_BYTES: usize = 16 * 1024 * 1024;
const UNIX_SUN_PATH_SAFE_MAX: usize = 100;

/// Live status telemetry for a persistent per-server MCP Unix socket daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusInfo {
    pub server: String,
    pub active: bool,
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

/// Return `$XDG_RUNTIME_DIR/cli-forge/mcp`.
#[must_use]
pub fn runtime_mcp_dir(paths: &XdgPaths) -> PathBuf {
    paths.runtime_dir.join(DAEMON_SUBDIR)
}

/// Return the Unix domain socket path for `server` inside the `0700` runtime dir.
#[must_use]
pub fn socket_path_for(paths: &XdgPaths, server: &str) -> PathBuf {
    let dir = runtime_mcp_dir(paths);
    let direct = dir.join(format!("{server}.sock"));
    if direct.as_os_str().len() <= UNIX_SUN_PATH_SAFE_MAX {
        return direct;
    }
    let short = short_server_hash(server);
    dir.join(format!("s-{short}.sock"))
}

/// Return the `0600` per-session hex token path for `server` inside the `0700` runtime dir.
#[must_use]
pub fn token_path_for(paths: &XdgPaths, server: &str) -> PathBuf {
    let dir = runtime_mcp_dir(paths);
    let direct_sock = dir.join(format!("{server}.sock"));
    if direct_sock.as_os_str().len() <= UNIX_SUN_PATH_SAFE_MAX {
        return dir.join(format!("{server}.token"));
    }
    let short = short_server_hash(server);
    dir.join(format!("s-{short}.token"))
}

fn spawn_lock_path_for(paths: &XdgPaths, server: &str) -> PathBuf {
    let dir = runtime_mcp_dir(paths);
    let short = short_server_hash(server);
    dir.join(format!(".spawn-{short}.lock"))
}

fn short_server_hash(server: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(server.as_bytes());
    let digest = hasher.finalize();
    encode_hex(&digest[..8])
}

/// Fast non-mutating liveness check for a server's Unix socket daemon.
#[must_use]
pub fn is_daemon_active(paths: &XdgPaths, server: &str) -> bool {
    let sock = socket_path_for(paths, server);
    let token_path = token_path_for(paths, server);
    if !sock.exists() || !token_path.exists() {
        return false;
    }
    send_authenticated_request(
        paths,
        server,
        "status",
        None,
        None,
        Duration::from_millis(DAEMON_STATUS_TIMEOUT_MS),
    )
    .is_ok_and(|resp| resp.ok)
}

/// Query status telemetry for a single server daemon without mutating runtime directories.
#[must_use]
pub fn query_daemon_status(
    paths: &XdgPaths,
    server: &str,
    default_idle_secs: u64,
) -> DaemonStatusInfo {
    let sock = socket_path_for(paths, server);
    let socket_path = sock.to_string_lossy().into_owned();

    if sock.exists()
        && let Ok(resp) = send_authenticated_request(
            paths,
            server,
            "status",
            None,
            None,
            Duration::from_millis(DAEMON_STATUS_TIMEOUT_MS),
        )
        && resp.ok
    {
        return DaemonStatusInfo {
            server: resp.server.unwrap_or_else(|| server.to_string()),
            active: true,
            pid: resp.pid,
            child_pid: resp.child_pid,
            calls_served: resp.calls_served,
            started_epoch_ms: resp.started_epoch_ms,
            idle_secs: resp.idle_secs,
            socket_path,
        };
    }

    DaemonStatusInfo {
        server: server.to_string(),
        active: false,
        pid: None,
        child_pid: None,
        calls_served: 0,
        started_epoch_ms: None,
        idle_secs: default_idle_secs,
        socket_path,
    }
}

/// Discover server names from existing `*.sock` entries without creating any directories.
#[must_use]
pub fn list_socket_server_names(paths: &XdgPaths) -> Vec<String> {
    let dir = runtime_mcp_dir(paths);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("sock")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            if let Ok(resp) = send_authenticated_request_at_paths(
                &path,
                &dir.join(format!("{stem}.token")),
                "status",
                None,
                None,
                Duration::from_millis(DAEMON_STATUS_TIMEOUT_MS),
            ) && resp.ok
                && let Some(srv) = resp.server
            {
                names.push(srv);
                continue;
            }
            if !stem.starts_with("s-") {
                names.push(stem.to_string());
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Send a graceful `stop` command to an active daemon and remove any stale socket/token files.
///
/// Returns `Ok(true)` if an active daemon was shut down, or `Ok(false)` if none was active.
pub fn stop_daemon(paths: &XdgPaths, server: &str) -> Result<bool, AppError> {
    let sock = socket_path_for(paths, server);
    let token = token_path_for(paths, server);

    if !sock.exists() && !token.exists() {
        return Ok(false);
    }

    let was_active = match send_authenticated_request(
        paths,
        server,
        "stop",
        None,
        None,
        Duration::from_millis(DAEMON_STOP_WAIT_MS),
    ) {
        Ok(resp) => resp.ok,
        Err(_) => false,
    };

    if was_active {
        let deadline = Instant::now() + Duration::from_millis(DAEMON_STOP_WAIT_MS);
        while Instant::now() < deadline {
            if !sock.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
        }
    }

    // Clean up any leftover stale socket/token files if the daemon is gone.
    if !is_daemon_active(paths, server) {
        let _ = fs::remove_file(&sock);
        let _ = fs::remove_file(&token);
    }

    Ok(was_active)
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

    // Fast path: already warm and responsive.
    if is_daemon_active(paths, &profile.name) {
        return Ok(());
    }

    ensure_secure_runtime_dir(paths)?;
    let lock_path = spawn_lock_path_for(paths, &profile.name);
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
        if is_daemon_active(paths, &profile.name) {
            return Ok(());
        }

        let exe = env::current_exe().map_err(|e| {
            AppError::operational(
                "CURRENT_EXE_FAILED",
                format!("Failed to locate cli-forge binary for daemon spawn: {e}"),
                "Verify the cli-forge executable path and retry.",
            )
        })?;

        let mut cmd = Command::new(&exe);
        cmd.args(["--mcp-daemon-serve", &profile.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if let Some(p) = paths.config_dir.parent() {
            cmd.env("XDG_CONFIG_HOME", p);
        }
        if let Some(p) = paths.data_dir.parent() {
            cmd.env("XDG_DATA_HOME", p);
        }
        if let Some(p) = paths.state_dir.parent() {
            cmd.env("XDG_STATE_HOME", p);
        }
        if let Some(p) = paths.cache_dir.parent() {
            cmd.env("XDG_CACHE_HOME", p);
        }
        if let Some(p) = paths.runtime_dir.parent() {
            cmd.env("XDG_RUNTIME_DIR", p);
        }

        let mut child = cmd.spawn().map_err(|e| {
            AppError::operational(
                "DAEMON_SPAWN_FAILED",
                format!(
                    "Failed to spawn persistent MCP daemon for '{}': {e}",
                    profile.name
                ),
                "Verify cli-forge permissions and XDG_RUNTIME_DIR.",
            )
        })?;

        let deadline = Instant::now() + Duration::from_millis(DAEMON_START_TIMEOUT_MS);
        while Instant::now() < deadline {
            if is_daemon_active(paths, &profile.name) {
                return Ok(());
            }
            if let Ok(Some(status)) = child.try_wait() {
                if is_daemon_active(paths, &profile.name) {
                    return Ok(());
                }
                return Err(AppError::operational(
                    "DAEMON_START_EXITED",
                    format!(
                        "Persistent MCP daemon for '{}' exited early (status {}) before binding socket",
                        profile.name, status
                    ),
                    "Check the registered MCP command and arguments with 'cli-forge mcp list --json'.",
                )
                .with_details(json!({ "server": profile.name })));
            }
            thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
        }

        Err(AppError::transient(
            "DAEMON_START_TIMEOUT",
            format!(
                "Timed out after {}ms waiting for MCP daemon '{}' to become ready",
                DAEMON_START_TIMEOUT_MS, profile.name
            ),
            "Retry the command or inspect daemon state with 'cli-forge mcp daemon status --json'.",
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
        &profile.name,
        "tools_list",
        None,
        None,
        DEFAULT_RPC_TIMEOUT,
    )?;
    if !resp.ok {
        return Err(daemon_error_to_app_error(&resp, &profile.name));
    }
    let tools = resp.data.as_array().cloned().ok_or_else(|| {
        AppError::operational(
            "DAEMON_PROTOCOL_ERROR",
            "MCP daemon returned non-array payload for tools_list",
            "Restart the daemon with 'cli-forge mcp daemon stop' and retry.",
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
    ensure_daemon_running(paths, profile)?;
    let resp = send_authenticated_request(
        paths,
        &profile.name,
        "tools_call",
        Some(tool.to_string()),
        Some(arguments.clone()),
        DEFAULT_RPC_TIMEOUT,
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

    // If another healthy daemon is already serving this server, exit cleanly.
    if is_daemon_active(paths, &profile.name) {
        if let Some(tx) = ready_tx {
            let _ = tx.send(Ok(()));
        }
        return Ok(());
    }

    let sock_path = socket_path_for(paths, &profile.name);
    let token_path = token_path_for(paths, &profile.name);

    // Clean any dead/stale socket before binding.
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    if token_path.exists() {
        let _ = fs::remove_file(&token_path);
    }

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

    let session_token = generate_session_token();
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

    loop {
        if let Some(ref flag) = shutdown_flag
            && flag.load(Ordering::Relaxed)
        {
            break;
        }

        match listener.accept() {
            Ok((stream, _addr)) => {
                last_activity = Instant::now();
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
                if should_stop {
                    break;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if last_activity.elapsed() >= idle_limit {
                    break;
                }
                thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
            }
            Err(_) => {
                if last_activity.elapsed() >= idle_limit {
                    break;
                }
                thread::sleep(Duration::from_millis(DAEMON_POLL_INTERVAL_MS));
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
                "Use cli-forge mcp subcommands to communicate with the daemon.",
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
            "Verify XDG_RUNTIME_DIR token permissions or restart the daemon with 'cli-forge mcp daemon stop'.",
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
            match session.call_tool(&tool, &arguments, DEFAULT_RPC_TIMEOUT) {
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
    server: &str,
    op: &str,
    tool: Option<String>,
    arguments: Option<Value>,
    timeout: Duration,
) -> Result<DaemonResponse, AppError> {
    let sock = socket_path_for(paths, server);
    let token_path = token_path_for(paths, server);
    send_authenticated_request_at_paths(&sock, &token_path, op, tool, arguments, timeout)
}

#[cfg(unix)]
fn send_authenticated_request_at_paths(
    sock_path: &Path,
    token_path: &Path,
    op: &str,
    tool: Option<String>,
    arguments: Option<Value>,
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
                "Restart the daemon with 'cli-forge mcp daemon stop' and retry.",
            )
        })?
        .trim()
        .to_string();

    send_raw_request(sock_path, &token, op, tool, arguments, timeout)
}

#[cfg(not(unix))]
fn send_authenticated_request_at_paths(
    _sock_path: &Path,
    _token_path: &Path,
    _op: &str,
    _tool: Option<String>,
    _arguments: Option<Value>,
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
    tool: Option<String>,
    arguments: Option<Value>,
    timeout: Duration,
) -> Result<DaemonResponse, AppError> {
    let mut stream = UnixStream::connect(sock_path).map_err(|e| {
        AppError::transient(
            "DAEMON_CONNECT_FAILED",
            format!(
                "Failed to connect to MCP daemon socket '{}': {e}",
                sock_path.display()
            ),
            "Retry the command or run 'cli-forge mcp daemon status --json'.",
        )
        .with_retry_after_ms(250)
    })?;

    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = DaemonRequest {
        token: token.to_string(),
        op: op.to_string(),
        tool,
        arguments,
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
                AppError::transient(
                    "DAEMON_TIMEOUT",
                    format!("Timed out waiting for MCP daemon response to '{op}'"),
                    "Retry the command or inspect daemon health with 'cli-forge mcp daemon status --json'.",
                )
                .with_retry_after_ms(500)
            } else {
                AppError::operational(
                    "DAEMON_READ_FAILED",
                    format!("Failed reading MCP daemon response: {e}"),
                    "Restart the daemon with 'cli-forge mcp daemon stop' and retry.",
                )
            }
        })?
        .ok_or_else(|| {
            AppError::operational(
                "DAEMON_EOF",
                "MCP daemon closed connection before sending a response",
                "Restart the daemon with 'cli-forge mcp daemon stop' and retry.",
            )
        })?;

    serde_json::from_str::<DaemonResponse>(raw.trim()).map_err(|e| {
        AppError::operational(
            "DAEMON_INVALID_RESPONSE",
            format!("MCP daemon returned malformed JSON response: {e}"),
            "Restart the daemon with 'cli-forge mcp daemon stop' and retry.",
        )
    })
}

fn ensure_secure_runtime_dir(paths: &XdgPaths) -> Result<PathBuf, AppError> {
    let mcp_dir = runtime_mcp_dir(paths);
    fs::create_dir_all(&mcp_dir).map_err(|e| {
        AppError::operational(
            "RUNTIME_DIR_CREATE_FAILED",
            format!(
                "Failed to create MCP runtime directory '{}': {e}",
                mcp_dir.display()
            ),
            "Verify XDG_RUNTIME_DIR permissions and retry.",
        )
    })?;

    #[cfg(unix)]
    {
        fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).map_err(
            |e| {
                AppError::operational(
                    "CHMOD_FAILED",
                    format!(
                        "Failed to set 0700 permissions on '{}': {e}",
                        paths.runtime_dir.display()
                    ),
                    "Ensure the runtime directory is owned by the current user.",
                )
            },
        )?;
        fs::set_permissions(&mcp_dir, fs::Permissions::from_mode(0o700)).map_err(|e| {
            AppError::operational(
                "CHMOD_FAILED",
                format!(
                    "Failed to set 0700 permissions on '{}': {e}",
                    mcp_dir.display()
                ),
                "Ensure the MCP runtime directory is owned by the current user.",
            )
        })?;

        let meta = fs::metadata(&mcp_dir).map_err(|e| {
            AppError::operational(
                "RUNTIME_DIR_STAT_FAILED",
                format!("Failed to inspect '{}': {e}", mcp_dir.display()),
                "Verify XDG_RUNTIME_DIR permissions.",
            )
        })?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(AppError::new(
                ExitCode::Auth,
                "INSECURE_RUNTIME_DIR",
                format!(
                    "MCP runtime directory '{}' has insecure permissions ({mode:04o}); 0700 required",
                    mcp_dir.display()
                ),
                "Set directory permissions to 0700 or use a private XDG_RUNTIME_DIR.",
            ));
        }
    }

    Ok(mcp_dir)
}

fn generate_session_token() -> String {
    let mut raw = [0u8; 32];
    if let Ok(mut urandom) = File::open("/dev/urandom")
        && urandom.read_exact(&mut raw).is_ok()
    {
        return encode_hex(&raw);
    }

    // Fallback entropy mixer if /dev/urandom is unavailable.
    let mut hasher = Sha256::new();
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(current_epoch_ms().to_le_bytes());
    let instant_nanos = Instant::now().elapsed().as_nanos();
    hasher.update(instant_nanos.to_le_bytes());
    let digest = hasher.finalize();
    encode_hex(&digest)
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
        "Inspect daemon status with 'cli-forge mcp daemon status --json'.".to_string()
    });
    let mut err = AppError::new(exit_code, code, message, hint);
    if !resp.data.is_null() {
        err = err.with_details(resp.data.clone());
    }
    err
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, io::Error> {
    let mut buf = Vec::new();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let chunk_len = pos + 1;
            if total + chunk_len > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "daemon line exceeded maximum byte budget",
                ));
            }
            buf.extend_from_slice(&available[..chunk_len]);
            reader.consume(chunk_len);
            break;
        }
        let chunk_len = available.len();
        if total + chunk_len > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "daemon line exceeded maximum byte budget",
            ));
        }
        buf.extend_from_slice(available);
        total += chunk_len;
        reader.consume(chunk_len);
    }
    let text = String::from_utf8(buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("invalid UTF-8: {e}")))?;
    Ok(Some(text))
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

    #[test]
    fn generate_session_token_produces_64_hex_chars_and_unique_values() {
        let t1 = generate_session_token();
        let t2 = generate_session_token();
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
            config_dir: base.join("cfg").join("cli-forge"),
            data_dir: base.join("data").join("cli-forge"),
            state_dir: base.join("state").join("cli-forge"),
            cache_dir: base.join("cache").join("cli-forge"),
            runtime_dir: base.join("run").join("cli-forge"),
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

        let token_path = token_path_for(&paths, "idle-test");
        let token_mode = fs::metadata(&token_path)
            .expect("token meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(token_mode, 0o600);

        let sock_path = socket_path_for(&paths, "idle-test");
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
