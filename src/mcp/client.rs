use std::collections::BTreeMap;
use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::Agent;

/// Error type of every call, for the generated clients.
pub use crate::core::error::AppError as CallError;
use crate::core::error::{AppError, ExitCode};
use crate::core::security::REDACTED;
use crate::mcp::{McpServerProfile, McpTransport};

pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RPC_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_STDERR_TAIL_BYTES: usize = 4096;
const MAX_HTTP_BODY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOOL_LIST_PAGES: usize = 50;
const SHUTDOWN_GRACE_MS: u64 = 200;

/// Persistent synchronous JSON-RPC 2.0 MCP session over child process stdio.
///
/// Spawns the configured command directly via `Command::new(cmd).args(args)` (never a shell)
/// and maintains a bounded reader thread so all RPC exchanges enforce wall-clock timeouts.
pub struct StdioMcpSession {
    child: Child,
    stdin: Option<ChildStdin>,
    response_rx: mpsc::Receiver<Result<String, io::Error>>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    next_id: u64,
}

impl StdioMcpSession {
    /// Spawn the MCP server process and complete the JSON-RPC 2.0 `initialize` handshake.
    pub fn connect(command: &str, args: &[String], timeout: Duration) -> Result<Self, AppError> {
        if command.trim().is_empty() {
            return Err(AppError::validation(
                "EMPTY_MCP_COMMAND",
                "MCP stdio server command cannot be empty",
                "Register the server with a valid executable via --command.",
            ));
        }

        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => AppError::not_found(
                "MCP_COMMAND_NOT_FOUND",
                format!("MCP server command '{command}' was not found"),
                "Verify the command is installed on PATH or re-register with an explicit path.",
            )
            .with_details(json!({ "command": command })),
            io::ErrorKind::PermissionDenied => AppError::operational(
                "MCP_COMMAND_NOT_EXECUTABLE",
                format!("MCP server command '{command}' is not executable: {e}"),
                "Grant execute permission to the MCP server command and retry.",
            )
            .with_details(json!({ "command": command })),
            _ => AppError::operational(
                "MCP_SPAWN_FAILED",
                format!("Failed to start MCP server '{command}': {e}"),
                "Verify the MCP server command and arguments, then retry.",
            )
            .with_details(json!({ "command": command })),
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            AppError::operational(
                "MCP_PIPE_FAILED",
                "Failed to attach stdin pipe to MCP server process",
                "Retry the command.",
            )
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AppError::operational(
                "MCP_PIPE_FAILED",
                "Failed to attach stdout pipe to MCP server process",
                "Retry the command.",
            )
        })?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_bounded_line(&mut reader, MAX_RPC_LINE_BYTES) {
                    Ok(None) => break,
                    Ok(Some(line)) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });

        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut err_pipe) = stderr {
            let tail_ref = Arc::clone(&stderr_tail);
            thread::spawn(move || {
                let mut buf = [0_u8; 1024];
                loop {
                    match err_pipe.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = tail_ref.lock() {
                                guard.extend_from_slice(&buf[..n]);
                                if guard.len() > MAX_STDERR_TAIL_BYTES {
                                    let excess = guard.len() - MAX_STDERR_TAIL_BYTES;
                                    guard.drain(..excess);
                                }
                            }
                        }
                    }
                }
            });
        }

        let mut session = Self {
            child,
            stdin: Some(stdin),
            response_rx: rx,
            stderr_tail,
            next_id: 1,
        };

        session.initialize(timeout)?;
        Ok(session)
    }

    /// Return the OS process ID of the running stdio MCP child process.
    #[must_use]
    pub fn child_pid(&self) -> u32 {
        self.child.id()
    }

    /// Check whether the underlying child process is still running.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Perform the MCP JSON-RPC 2.0 `initialize` + `notifications/initialized` handshake.
    fn initialize(&mut self, timeout: Duration) -> Result<(), AppError> {
        let params = json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "cli-craft",
                "version": env!("CARGO_PKG_VERSION"),
            },
        });
        let _ = self.request("initialize", params, timeout)?;
        self.notify("notifications/initialized", json!({}))?;
        Ok(())
    }

    /// Query `tools/list` (following MCP cursor pagination when present).
    pub fn list_tools(&mut self, timeout: Duration) -> Result<Vec<Value>, AppError> {
        let mut all_tools = Vec::new();
        let mut cursor: Option<String> = None;

        for page in 1..=MAX_TOOL_LIST_PAGES {
            let params = match cursor {
                Some(ref c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let result = self.request("tools/list", params, timeout)?;
            if let Some(arr) = result.get("tools").and_then(Value::as_array) {
                all_tools.extend(arr.iter().cloned());
            } else {
                return Err(AppError::operational(
                    "MCP_PROTOCOL_ERROR",
                    "MCP server tools/list response is missing a 'tools' array",
                    "Verify the target server implements MCP tools/list.",
                ));
            }
            match result.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => {
                    if page == MAX_TOOL_LIST_PAGES || cursor.as_deref() == Some(next) {
                        return Err(AppError::operational(
                            "MCP_INCOMPLETE_DISCOVERY",
                            "tools/list stopped with a pending cursor",
                            "Check pagination or split the server catalog before generation.",
                        ));
                    }
                    cursor = Some(next.to_string());
                }
                _ => break,
            }
        }

        Ok(all_tools)
    }

    /// Invoke `tools/call` on the active warm stdio session.
    pub fn call_tool(
        &mut self,
        tool: &str,
        arguments: &Value,
        timeout: Duration,
    ) -> Result<Value, AppError> {
        let params = json!({
            "name": tool,
            "arguments": arguments,
        });
        let result = self.request("tools/call", params, timeout)?;
        check_tool_result_error(&result, tool, &[])?;
        Ok(result)
    }

    /// Send a JSON-RPC 2.0 request and wait up to `timeout` for the matching response `id`.
    pub fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, AppError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.write_message(&payload)?;

        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(AppError::transient(
                    "MCP_TIMEOUT",
                    format!(
                        "MCP stdio server timed out waiting for '{method}' after {}ms",
                        timeout.as_millis()
                    ),
                    "Check the server and verify any pending write before retrying.",
                )
                .with_retry_after_ms(500)
                .with_details(json!({ "method": method })));
            }
            let remaining = deadline.saturating_duration_since(now);
            match self.response_rx.recv_timeout(remaining) {
                Ok(Ok(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                        // Ignore non-JSON diagnostic lines emitted on stdout by noisy servers.
                        continue;
                    };
                    if msg.get("method").is_some() {
                        self.answer(&msg)?;
                    } else if response_id_matches(&msg, id) {
                        return extract_jsonrpc_result(msg, method, &[]);
                    }
                }
                Ok(Err(io_err)) => {
                    return Err(AppError::operational(
                        "MCP_IO_ERROR",
                        format!("Failed reading MCP stdio response for '{method}': {io_err}"),
                        "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
                    )
                    .with_details(self.stderr_details(method)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(AppError::transient(
                        "MCP_TIMEOUT",
                        format!(
                            "MCP stdio server timed out waiting for '{method}' after {}ms",
                            timeout.as_millis()
                        ),
                        "Check the server and verify any pending write before retrying.",
                    )
                    .with_retry_after_ms(500)
                    .with_details(json!({ "method": method })));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(AppError::operational(
                        "MCP_PROCESS_EXITED",
                        format!(
                            "MCP stdio server exited unexpectedly while handling '{method}'"
                        ),
                        "Verify the MCP server command and restart with 'cli-craft mcp daemon stop'.",
                    )
                    .with_details(self.stderr_details(method)));
                }
            }
        }
    }

    /// Servers may ping, or ask for features that this client does not offer. Silence would
    /// leave them waiting while our own request is pending.
    fn answer(&mut self, msg: &Value) -> Result<(), AppError> {
        let Some(id) = msg.get("id").filter(|id| !id.is_null()) else {
            return Ok(());
        };
        let mut reply = json!({ "jsonrpc": "2.0", "id": id });
        if msg["method"] == "ping" {
            reply["result"] = json!({});
        } else {
            reply["error"] =
                json!({ "code": -32601, "message": "Method not supported by this client" });
        }
        self.write_message(&reply)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), AppError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.write_message(&payload)
    }

    fn write_message(&mut self, payload: &Value) -> Result<(), AppError> {
        let mut line = serde_json::to_string(payload).map_err(|e| {
            AppError::operational(
                "SERIALIZE_FAILED",
                format!("Failed to serialize MCP JSON-RPC message: {e}"),
                "Retry the command.",
            )
        })?;
        line.push('\n');

        let stdin = self.stdin.as_mut().ok_or_else(|| {
            AppError::operational(
                "MCP_STDIN_CLOSED",
                "MCP stdio server stdin pipe is closed",
                "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
            )
        })?;
        stdin.write_all(line.as_bytes()).map_err(|e| {
            AppError::operational(
                "MCP_WRITE_FAILED",
                format!("Failed writing JSON-RPC request to MCP server: {e}"),
                "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
            )
        })?;
        stdin.flush().map_err(|e| {
            AppError::operational(
                "MCP_WRITE_FAILED",
                format!("Failed flushing JSON-RPC request to MCP server: {e}"),
                "Restart the daemon with 'cli-craft mcp daemon stop' and retry.",
            )
        })
    }

    fn stderr_details(&self, method: &str) -> Value {
        let tail = self
            .stderr_tail
            .lock()
            .ok()
            .map(|buf| String::from_utf8_lossy(&buf).trim().to_string())
            .unwrap_or_default();
        if tail.is_empty() {
            json!({ "method": method })
        } else {
            json!({ "method": method, "stderr_tail": tail })
        }
    }

    /// Gracefully close stdin and reap the child process so zero zombies remain.
    pub fn shutdown(&mut self) {
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_millis(SHUTDOWN_GRACE_MS);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
            }
        }

        // Only the server itself. It may have started jobs that must outlive this session.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for StdioMcpSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

static SECRET_LOOKUP: std::sync::OnceLock<fn(&str) -> Option<String>> = std::sync::OnceLock::new();

/// Let the caller answer for a credential that is not in the environment.
pub fn use_secret_lookup(lookup: fn(&str) -> Option<String>) {
    let _ = SECRET_LOOKUP.set(lookup);
}

pub type ResolvedHeaders = (Vec<(String, String)>, Vec<String>);

/// Resolve configured `Header -> ENV_VAR` pairs from the current process environment.
///
/// Returns `(resolved_headers, secret_values_to_scrub)`. Fails with `ExitCode::Auth`
/// if any referenced environment variable is unset or empty, without echoing secret values.
pub fn resolve_header_env(
    header_env: &BTreeMap<String, String>,
) -> Result<ResolvedHeaders, AppError> {
    let mut headers = Vec::with_capacity(header_env.len());
    let mut secrets = Vec::with_capacity(header_env.len());

    for (header_name, env_var) in header_env {
        let stored = || SECRET_LOOKUP.get().and_then(|find| find(env_var));
        let value = env::var(env_var).or_else(|e| stored().ok_or(e)).map_err(|_| {
            AppError::new(
                ExitCode::Auth,
                "MISSING_ENV_VAR",
                format!(
                    "Environment variable '{env_var}' required for HTTP header '{header_name}' is not set"
                ),
                format!("Export {env_var} in your environment and retry."),
            )
            .with_details(json!({ "header": header_name, "env_var": env_var }))
        })?;
        if value.is_empty() {
            return Err(AppError::new(
                ExitCode::Auth,
                "EMPTY_ENV_VAR",
                format!(
                    "Environment variable '{env_var}' required for HTTP header '{header_name}' is empty"
                ),
                format!("Set a non-empty value for {env_var} and retry."),
            )
            .with_details(json!({ "header": header_name, "env_var": env_var })));
        }
        secrets.push(value.clone());
        headers.push((header_name.clone(), value));
    }

    Ok((headers, secrets))
}

/// Replace any resolved secret values appearing in an error message with `[REDACTED]`.
#[must_use]
pub fn scrub_secrets(input: &str, secrets: &[String]) -> String {
    let mut out = input.to_string();
    for secret in secrets {
        if !secret.is_empty() && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), REDACTED);
        }
    }
    out
}

/// Query `tools/list` from an MCP server using Streamable HTTP transport via `ureq`.
pub fn fetch_tools_list_http(
    url: &str,
    header_env: &BTreeMap<String, String>,
    timeout: Duration,
) -> Result<Vec<Value>, AppError> {
    let mut http = HttpMcpClient::new(url, header_env, timeout)?;
    http.initialize()?;

    let mut all_tools = Vec::new();
    let mut cursor: Option<String> = None;

    for page in 1..=MAX_TOOL_LIST_PAGES {
        let params = match cursor {
            Some(ref c) => json!({ "cursor": c }),
            None => json!({}),
        };
        let result = http.request("tools/list", params)?;
        if let Some(arr) = result.get("tools").and_then(Value::as_array) {
            all_tools.extend(arr.iter().cloned());
        } else {
            return Err(AppError::operational(
                "MCP_PROTOCOL_ERROR",
                "MCP HTTP server tools/list response is missing a 'tools' array",
                "Verify the endpoint implements MCP Streamable HTTP tools/list.",
            ));
        }
        match result.get("nextCursor").and_then(Value::as_str) {
            Some(next) if !next.is_empty() => {
                if page == MAX_TOOL_LIST_PAGES || cursor.as_deref() == Some(next) {
                    return Err(AppError::operational(
                        "MCP_INCOMPLETE_DISCOVERY",
                        "tools/list stopped with a pending cursor",
                        "Check pagination or split the server catalog before generation.",
                    ));
                }
                cursor = Some(next.to_string());
            }
            _ => break,
        }
    }

    Ok(all_tools)
}

/// Execute `tools/call` against an MCP server using Streamable HTTP transport via `ureq`.
pub fn call_tool_http(
    url: &str,
    header_env: &BTreeMap<String, String>,
    tool: &str,
    arguments: &Value,
    timeout: Duration,
) -> Result<Value, AppError> {
    let mut http = HttpMcpClient::new(url, header_env, timeout)?;
    http.initialize()?;
    let result = http.request(
        "tools/call",
        json!({
            "name": tool,
            "arguments": arguments,
        }),
    )?;
    check_tool_result_error(&result, tool, &http.secrets)?;
    Ok(result)
}

/// Fetch `tools/list` directly for either `stdio` or `http` profiles.
pub fn fetch_tools_list(profile: &McpServerProfile) -> Result<Vec<Value>, AppError> {
    match profile.transport {
        McpTransport::Stdio => {
            let cmd = profile.command.as_deref().ok_or_else(|| {
                AppError::validation(
                    "INVALID_SERVER_PROFILE",
                    format!("Stdio MCP server '{}' is missing a command", profile.name),
                    "Re-register the server with --command.",
                )
            })?;
            let mut session = StdioMcpSession::connect(cmd, &profile.args, DEFAULT_RPC_TIMEOUT)?;
            let tools = session.list_tools(DEFAULT_RPC_TIMEOUT)?;
            session.shutdown();
            Ok(tools)
        }
        McpTransport::Http => {
            let url = profile.url.as_deref().ok_or_else(|| {
                AppError::validation(
                    "INVALID_SERVER_PROFILE",
                    format!("HTTP MCP server '{}' is missing a URL", profile.name),
                    "Re-register the server with --url.",
                )
            })?;
            fetch_tools_list_http(url, &profile.header_env, DEFAULT_RPC_TIMEOUT)
        }
    }
}

/// Call a tool directly (one-shot stdio or Streamable HTTP).
pub fn call_tool_direct(
    profile: &McpServerProfile,
    tool: &str,
    arguments: &Value,
) -> Result<Value, AppError> {
    call_tool_with_timeout(profile, tool, arguments, DEFAULT_RPC_TIMEOUT)
}

pub fn call_tool_with_timeout(
    profile: &McpServerProfile,
    tool: &str,
    arguments: &Value,
    timeout: Duration,
) -> Result<Value, AppError> {
    match profile.transport {
        McpTransport::Stdio => {
            let cmd = profile.command.as_deref().ok_or_else(|| {
                AppError::validation(
                    "INVALID_SERVER_PROFILE",
                    format!("Stdio MCP server '{}' is missing a command", profile.name),
                    "Re-register the server with --command.",
                )
            })?;
            let mut session = StdioMcpSession::connect(cmd, &profile.args, timeout)?;
            let res = session.call_tool(tool, arguments, timeout)?;
            session.shutdown();
            Ok(res)
        }
        McpTransport::Http => {
            let url = profile.url.as_deref().ok_or_else(|| {
                AppError::validation(
                    "INVALID_SERVER_PROFILE",
                    format!("HTTP MCP server '{}' is missing a URL", profile.name),
                    "Re-register the server with --url.",
                )
            })?;
            call_tool_http(url, &profile.header_env, tool, arguments, timeout)
        }
    }
}

struct HttpMcpClient {
    agent: Agent,
    url: String,
    headers: Vec<(String, String)>,
    secrets: Vec<String>,
    session_id: Option<String>,
    version: String,
    next_id: u64,
}

impl HttpMcpClient {
    fn new(
        url: &str,
        header_env: &BTreeMap<String, String>,
        timeout: Duration,
    ) -> Result<Self, AppError> {
        // Intentionally select `ring` to avoid pulling `aws-lc-sys` and requiring CMake.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (headers, secrets) = resolve_header_env(header_env)?;
        let config = Agent::config_builder()
            .timeout_global(Some(timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        let agent: Agent = config.into();
        Ok(Self {
            agent,
            url: url.to_string(),
            headers,
            secrets,
            session_id: None,
            version: MCP_PROTOCOL_VERSION.to_owned(),
            next_id: 1,
        })
    }

    fn initialize(&mut self) -> Result<(), AppError> {
        let params = json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "cli-craft",
                "version": env!("CARGO_PKG_VERSION"),
            },
        });
        let reply = self.request("initialize", params)?;
        // Later requests carry the version that the server chose, not the one we offered.
        if let Some(version) = reply["protocolVersion"].as_str().filter(|v| {
            v.len() <= 32
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        }) {
            self.version = version.to_owned();
        }
        // Best-effort initialized notification per Streamable HTTP MCP spec.
        let _ = self.send_notification("notifications/initialized", json!({}));
        Ok(())
    }

    fn send_notification(&self, method: &str, params: Value) -> Result<(), AppError> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let mut req = self
            .agent
            .post(&self.url)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", self.version.as_str());
        if let Some(ref sid) = self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        for (name, val) in &self.headers {
            req = req.header(name.as_str(), val.as_str());
        }
        let _ = req.send_json(&payload);
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, AppError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let mut req = self
            .agent
            .post(&self.url)
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", self.version.as_str());
        if let Some(ref sid) = self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        for (name, val) in &self.headers {
            req = req.header(name.as_str(), val.as_str());
        }

        let mut response = req
            .send_json(&payload)
            .map_err(|err| map_ureq_error(&err, &self.url, method, &self.secrets))?;

        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if self.session_id.is_none()
            && let Some(sid) = response
                .headers()
                .get("mcp-session-id")
                .and_then(|h| h.to_str().ok())
                .filter(|s| !s.is_empty())
        {
            self.session_id = Some(sid.to_string());
        }

        let body_text = response
            .body_mut()
            .with_config()
            .limit(MAX_HTTP_BODY_BYTES)
            .read_to_string()
            .map_err(|err| map_ureq_error(&err, &self.url, method, &self.secrets))?;

        if !(200..300).contains(&status) {
            return Err(map_http_status_error(
                status,
                &body_text,
                &self.url,
                method,
                &self.secrets,
            ));
        }

        let rpc_msg = if content_type.starts_with("text/event-stream")
            || body_text.trim_start().starts_with("data:")
            || body_text.trim_start().starts_with("event:")
        {
            parse_sse_jsonrpc(&body_text, id).ok_or_else(|| {
                AppError::operational(
                    "MCP_INVALID_SSE",
                    format!(
                        "MCP HTTP server returned an event stream without a JSON-RPC response for '{method}'"
                    ),
                    "Verify the remote MCP endpoint speaks Streamable HTTP JSON-RPC 2.0.",
                )
            })?
        } else {
            serde_json::from_str::<Value>(&body_text).map_err(|e| {
                let scrubbed = scrub_secrets(&e.to_string(), &self.secrets);
                AppError::operational(
                    "MCP_INVALID_JSON",
                    format!("MCP HTTP server returned invalid JSON for '{method}': {scrubbed}"),
                    "Verify the URL points to a valid Streamable HTTP MCP endpoint.",
                )
            })?
        };

        extract_jsonrpc_result(rpc_msg, method, &self.secrets)
    }
}

fn parse_sse_jsonrpc(body: &str, expected_id: u64) -> Option<Value> {
    let mut fallback: Option<Value> = None;
    let mut data_lines: Vec<&str> = Vec::new();

    for raw_line in body.lines().chain(std::iter::once("")) {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if !data_lines.is_empty() {
                let joined = data_lines.join("\n");
                data_lines.clear();
                if let Ok(parsed) = serde_json::from_str::<Value>(joined.trim()) {
                    if response_id_matches(&parsed, expected_id) {
                        return Some(parsed);
                    }
                    if fallback.is_none()
                        && (parsed.get("result").is_some() || parsed.get("error").is_some())
                    {
                        fallback = Some(parsed);
                    }
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim_start());
        }
    }
    fallback
}

fn response_id_matches(msg: &Value, expected_id: u64) -> bool {
    match msg.get("id") {
        Some(Value::Number(n)) => n.as_u64() == Some(expected_id),
        Some(Value::String(s)) => s.parse::<u64>().ok() == Some(expected_id),
        _ => false,
    }
}

fn extract_jsonrpc_result(msg: Value, method: &str, secrets: &[String]) -> Result<Value, AppError> {
    if let Some(err_obj) = msg.get("error") {
        return Err(map_jsonrpc_error(err_obj, method, secrets));
    }
    msg.get("result").cloned().ok_or_else(|| {
        AppError::operational(
            "MCP_PROTOCOL_ERROR",
            format!("MCP JSON-RPC response for '{method}' contained neither 'result' nor 'error'"),
            "Verify the target MCP server conforms to JSON-RPC 2.0.",
        )
    })
}

/// Map a JSON-RPC 2.0 `error` object into a semantic RFC 9457 `AppError`.
#[must_use]
pub fn map_jsonrpc_error(err_obj: &Value, context: &str, secrets: &[String]) -> AppError {
    let rpc_code = err_obj
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(-32000);
    let raw_message = err_obj
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Unknown MCP JSON-RPC error");
    let message = scrub_secrets(raw_message, secrets);

    let lower = message.to_ascii_lowercase();
    // Compare whole words: "author not found" is not an authentication problem.
    let mentions = |terms: &[&str]| {
        let spaced: String = lower
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect();
        let padded = format!(
            " {} ",
            spaced.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        terms.iter().any(|t| padded.contains(&format!(" {t} ")))
    };
    let (exit_code, code, hint) = match rpc_code {
        -32601 => (
            ExitCode::NotFound,
            "MCP_METHOD_OR_TOOL_NOT_FOUND",
            "Run 'cli-craft mcp tools --server <NAME> --refresh --json' to list available tools.",
        ),
        -32602 => (
            ExitCode::Validation,
            "MCP_INVALID_PARAMS",
            "Inspect tool input parameters with 'cli-craft mcp tools --server <NAME> --json'.",
        ),
        _ if mentions(&[
            "unauthorized",
            "unauthenticated",
            "forbidden",
            "authentication",
            "authorization",
            "not authorized",
            "not authenticated",
            "auth",
            "permission denied",
            "access denied",
            "invalid token",
            "token expired",
            "expired token",
            "invalid api key",
            "missing api key",
            "invalid credentials",
            "missing credentials",
            "401",
            "403",
        ]) =>
        {
            (
                ExitCode::Auth,
                "MCP_AUTH_ERROR",
                "Verify credentials referenced in header_env and retry.",
            )
        }
        _ if mentions(&[
            "not found",
            "does not exist",
            "no such",
            "unknown tool",
            "404",
        ]) =>
        {
            (
                ExitCode::NotFound,
                "MCP_TOOL_NOT_FOUND",
                "Run 'cli-craft mcp tools --server <NAME> --refresh --json' to list available tools.",
            )
        }
        _ if mentions(&[
            "timeout",
            "timed out",
            "rate limit",
            "rate limited",
            "too many requests",
            "429",
        ]) =>
        {
            (
                ExitCode::Transient,
                "MCP_TRANSIENT_ERROR",
                "Wait briefly and retry the MCP call.",
            )
        }
        _ => (
            ExitCode::Operational,
            "MCP_RPC_ERROR",
            "Inspect the MCP server logs and the configured transport.",
        ),
    };

    let mut app_err = AppError::new(
        exit_code,
        code,
        format!("MCP '{context}' failed (JSON-RPC {rpc_code}): {message}"),
        hint,
    )
    .with_details(json!({
        "context": context,
        "rpc_code": rpc_code,
    }));

    if exit_code == ExitCode::Transient {
        app_err = app_err.with_retry_after_ms(1000);
    }
    app_err
}

/// Inspect an MCP `tools/call` result for `"isError": true` and fail truthfully if set.
pub fn check_tool_result_error(
    result: &Value,
    tool: &str,
    secrets: &[String],
) -> Result<(), AppError> {
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return Ok(());
    }

    let detail_text = result
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default();

    let scrubbed = scrub_secrets(&detail_text, secrets);
    let msg = if scrubbed.is_empty() {
        format!("MCP tool '{tool}' reported an execution error")
    } else {
        format!("MCP tool '{tool}' failed: {scrubbed}")
    };

    Err(
        AppError::operational("MCP_TOOL_ERROR", msg, "Inspect tool arguments and retry.")
            .with_details({
                let mut details = json!({ "tool": tool, "is_error": true });
                if let Some(answer) = result.get("structuredContent").filter(|v| !v.is_null()) {
                    details["answer"] = answer.clone();
                }
                details
            }),
    )
}

fn map_ureq_error(err: &ureq::Error, url: &str, method: &str, secrets: &[String]) -> AppError {
    let scrubbed = scrub_secrets(&err.to_string(), secrets);
    match err {
        ureq::Error::Timeout(_) => AppError::transient(
            "MCP_HTTP_TIMEOUT",
            format!("HTTP MCP request '{method}' to '{url}' timed out: {scrubbed}"),
            "Verify the remote MCP endpoint is reachable and retry.",
        )
        .with_retry_after_ms(1000)
        .with_details(json!({ "method": method })),
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Io(_) => {
            AppError::transient(
                "MCP_HTTP_UNREACHABLE",
                format!("Failed to reach HTTP MCP server for '{method}': {scrubbed}"),
                "Check network connectivity and the registered MCP server URL, then retry.",
            )
            .with_retry_after_ms(1000)
            .with_details(json!({ "method": method }))
        }
        _ => AppError::operational(
            "MCP_HTTP_TRANSPORT_ERROR",
            format!("HTTP MCP transport error during '{method}': {scrubbed}"),
            "Verify the registered MCP server URL and transport headers.",
        )
        .with_details(json!({ "method": method })),
    }
}

fn map_http_status_error(
    status: u16,
    body: &str,
    url: &str,
    method: &str,
    secrets: &[String],
) -> AppError {
    let snippet: String = body.chars().take(240).collect();
    let scrubbed_snippet = scrub_secrets(snippet.trim(), secrets);

    let (exit_code, code, hint) = match status {
        401 | 403 => (
            ExitCode::Auth,
            "MCP_HTTP_UNAUTHORIZED",
            "Check authentication environment variables configured via --header-env.",
        ),
        404 => (
            ExitCode::NotFound,
            "MCP_ENDPOINT_NOT_FOUND",
            "Verify the registered MCP HTTP endpoint URL.",
        ),
        408 | 429 | 502 | 503 | 504 => (
            ExitCode::Transient,
            "MCP_HTTP_TRANSIENT",
            "The remote MCP endpoint returned a transient HTTP error; retry shortly.",
        ),
        _ => (
            ExitCode::Operational,
            "MCP_HTTP_ERROR",
            "Inspect the remote MCP server status and request payload.",
        ),
    };

    let msg = if scrubbed_snippet.is_empty() {
        format!("MCP HTTP endpoint '{url}' returned HTTP {status} for '{method}'")
    } else {
        format!(
            "MCP HTTP endpoint '{url}' returned HTTP {status} for '{method}': {scrubbed_snippet}"
        )
    };

    let mut err = AppError::new(exit_code, code, msg, hint).with_details(json!({
        "status": status,
        "method": method,
    }));
    if exit_code == ExitCode::Transient {
        err = err.with_retry_after_ms(1000);
    }
    err
}

pub(crate) fn read_bounded_line<R: BufRead>(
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
                    "MCP JSON-RPC line exceeded maximum byte budget",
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
                "MCP JSON-RPC line exceeded maximum byte budget",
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader as StdBufReader;
    use std::net::TcpListener;

    #[test]
    fn resolve_header_env_resolves_present_var_and_tracks_secret() {
        let mut map = BTreeMap::new();
        map.insert("X-Test-Path".to_string(), "PATH".to_string());
        let (headers, secrets) = resolve_header_env(&map).expect("PATH env var should exist");
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].0, "X-Test-Path");
        assert!(!headers[0].1.is_empty());
        assert_eq!(secrets, vec![headers[0].1.clone()]);
    }

    #[test]
    fn stdio_session_enforces_rpc_timeout_and_missing_binary_truthfully() {
        let missing = StdioMcpSession::connect(
            "/nonexistent/cli-craft-missing-mcp-bin-99999",
            &[],
            Duration::from_secs(2),
        )
        .err()
        .expect("missing binary must fail");
        assert_eq!(missing.exit_code, ExitCode::NotFound);
        assert_eq!(missing.code, "MCP_COMMAND_NOT_FOUND");

        // Hung MCP server that replies to initialize but hangs on tools/call
        let tmp = tempfile::tempdir().expect("tempdir");
        let script = tmp.path().join("hang_mcp.py");
        std::fs::write(
            &script,
            r#"import json, sys, time
for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":msg["id"],"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"hang","version":"1"}}}) + "\n")
        sys.stdout.flush()
    elif msg.get("method") == "tools/call":
        time.sleep(10)
"#,
        )
        .expect("write hung script");

        let mut session = StdioMcpSession::connect(
            "python3",
            &[script.to_string_lossy().into_owned()],
            Duration::from_secs(3),
        )
        .expect("initialize ok");

        let err = session
            .call_tool("slow", &json!({}), Duration::from_millis(200))
            .expect_err("must time out");
        assert_eq!(err.exit_code, ExitCode::Transient);
        assert_eq!(err.code, "MCP_TIMEOUT");
        assert!(err.retryable);
    }

    #[test]
    fn scrub_secrets_redacts_all_occurrences() {
        let secrets = vec!["ghp_super_secret_999".to_string()];
        let msg = "HTTP 401: invalid token ghp_super_secret_999 (got ghp_super_secret_999)";
        let scrubbed = scrub_secrets(msg, &secrets);
        assert!(!scrubbed.contains("ghp_super_secret_999"));
        assert_eq!(
            scrubbed,
            "HTTP 401: invalid token [REDACTED] (got [REDACTED])"
        );
    }

    #[test]
    fn parse_sse_jsonrpc_matches_request_id() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{}}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[]}}\n\n";
        let parsed = parse_sse_jsonrpc(sse, 2).expect("matched sse payload");
        assert_eq!(parsed["id"], 2);
        assert!(parsed["result"]["tools"].is_array());
    }

    #[test]
    fn map_jsonrpc_error_maps_standard_codes_to_semantic_exits() {
        let e1 = map_jsonrpc_error(
            &json!({"code": -32601, "message": "Method not found"}),
            "tools/call",
            &[],
        );
        assert_eq!(e1.exit_code, ExitCode::NotFound);

        let e2 = map_jsonrpc_error(
            &json!({"code": -32602, "message": "Invalid params"}),
            "tools/call",
            &[],
        );
        assert_eq!(e2.exit_code, ExitCode::Validation);
    }

    #[test]
    fn http_streamable_client_handles_json_sse_session_and_redacts_secrets() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral http port");
        let addr = listener.local_addr().expect("local addr");
        let secret_val = "Bearer cf_test_secret_token_88421";
        let env_var = "CLI_CRAFT_TEST_MCP_HTTP_AUTH_88421";
        // Spawn mock Streamable HTTP MCP server handling:
        // 1. initialize (returns Mcp-Session-Id + JSON)
        // 2. notifications/initialized (202 Accepted)
        // 3. tools/call (returns SSE text/event-stream)
        // 4. initialize + tools/call for error test returning 401 echoing secret header
        let handle = thread::spawn(move || {
            for req_idx in 0..5 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = StdBufReader::new(stream.try_clone().expect("clone tcp"));
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                let mut content_length: usize = 0;
                let mut auth_header = String::new();
                let mut session_header = String::new();
                loop {
                    let mut hline = String::new();
                    let _ = reader.read_line(&mut hline);
                    if hline == "\r\n" || hline == "\n" || hline.is_empty() {
                        break;
                    }
                    let lower = hline.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                    if lower.starts_with("authorization:") {
                        auth_header = hline
                            .split_once(':')
                            .map(|(_, v)| v.trim().to_string())
                            .unwrap_or_default();
                    }
                    if lower.starts_with("mcp-session-id:") {
                        session_header = hline
                            .split_once(':')
                            .map(|(_, v)| v.trim().to_string())
                            .unwrap_or_default();
                    }
                }
                let mut body = vec![0u8; content_length];
                let _ = reader.read_exact(&mut body);
                let parsed: Value = serde_json::from_slice(&body).unwrap_or_default();
                let method = parsed["method"].as_str().unwrap_or("");
                let id = parsed["id"].as_u64().unwrap_or(0);

                if req_idx == 3 {
                    // Simulate 401 echoing the secret header back in body to verify redaction!
                    let err_body = format!("unauthorized token: {auth_header}");
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        err_body.len(),
                        err_body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    break;
                }

                match method {
                    "initialize" => {
                        let resp_body = serde_json::to_string(&json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": MCP_PROTOCOL_VERSION,
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "mock-http", "version": "1.0"}
                            }
                        }))
                        .expect("json");
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sess-42\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    "notifications/initialized" => {
                        let resp = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    "tools/call" => {
                        let sse_data = serde_json::to_string(&json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{"type": "text", "text": format!("ok session={session_header}")}],
                                "isError": false
                            }
                        }))
                        .expect("json");
                        let sse_body = format!("event: message\ndata: {sse_data}\n\n");
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse_body.len(),
                            sse_body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    _ => {}
                }
            }
        });

        let mut header_env = BTreeMap::new();
        header_env.insert("Authorization".to_string(), env_var.to_string());

        // Use a dedicated subprocess-free env helper? Wait: in Edition 2024 `env::set_var` is unsafe!
        // Because `#![forbid(unsafe_code)]` is enabled, test HttpMcpClient directly with explicit headers
        // OR test missing env var cleanly without calling unsafe set_var!
        let missing_err = resolve_header_env(&header_env).expect_err("unset env var must fail");
        assert_eq!(missing_err.exit_code, ExitCode::Auth);
        assert_eq!(missing_err.code, "MISSING_ENV_VAR");

        // Test live Streamable HTTP client with explicit auth header + SSE + Mcp-Session-Id + 401 redaction!
        let url = format!("http://{addr}/mcp");
        // Intentionally select `ring` to avoid pulling `aws-lc-sys` and requiring CMake.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        let mut client = HttpMcpClient {
            agent: config.into(),
            url: url.clone(),
            headers: vec![("Authorization".to_string(), secret_val.to_string())],
            secrets: vec![secret_val.to_string()],
            session_id: None,
            version: MCP_PROTOCOL_VERSION.to_owned(),
            next_id: 1,
        };
        client.initialize().expect("http initialize");
        assert_eq!(client.session_id.as_deref(), Some("sess-42"));

        let res = client
            .request("tools/call", json!({"name": "echo", "arguments": {}}))
            .expect("http sse tool call");
        assert_eq!(res["content"][0]["text"], "ok session=sess-42");

        // 4th request returns HTTP 401 echoing our secret — verify it is scrubbed!
        let err = client
            .request("tools/call", json!({"name": "echo", "arguments": {}}))
            .expect_err("must fail with 401");
        assert_eq!(err.exit_code, ExitCode::Auth);
        assert_eq!(err.code, "MCP_HTTP_UNAUTHORIZED");
        assert!(
            !err.message.contains(secret_val),
            "secret leaked in error message: {}",
            err.message
        );
        assert!(err.message.contains(REDACTED));

        handle.join().expect("mock http server joined");
    }
}
