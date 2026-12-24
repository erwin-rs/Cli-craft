pub mod client;
// Windows calls servers directly, so the daemon compiles there without being used.
#[cfg_attr(not(unix), allow(dead_code, unused_imports, unused_variables))]
pub mod daemon;
pub mod sessions;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::core::error::{AppError, ExitCode};
use crate::core::security::{REDACTED, is_secret_key, validate_identifier};
use crate::core::storage::{
    XdgPaths, atomic_update_json_map, atomic_write_bytes, lookup_idempotency, read_json_map,
    record_idempotency,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    Stdio,
    Http,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerProfile {
    pub name: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub header_env: BTreeMap<String, String>,
    pub idle_secs: u64,
}

pub const MCP_LIST_ALLOWED_FIELDS: &[&str] = &[
    "name",
    "transport",
    "command",
    "url",
    "idle_secs",
    "daemon_active",
];

pub const MCP_TOOLS_ALLOWED_FIELDS: &[&str] = &[
    "name",
    "description",
    "read_only",
    "destructive",
    "required_params",
];

#[derive(Debug, Clone)]
pub struct McpRegisterRequest {
    pub name: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub header_env: Vec<String>,
    pub idle_secs: u64,
    pub dry_run: bool,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedToolCatalog {
    server: String,
    fetched_epoch_ms: u128,
    raw_tools: Vec<Value>,
}

/// Register (or dry-run plan) an MCP server profile under `$XDG_CONFIG_HOME/cli-craft/mcp_servers.json`.
pub fn cmd_register(req: &McpRegisterRequest) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    register_with_paths(&paths, req)
}

/// List registered MCP servers with live Unix socket daemon status.
pub fn cmd_list(search: Option<&str>) -> Result<Vec<Value>, AppError> {
    let paths = XdgPaths::resolve();
    list_with_paths(&paths, search)
}

/// Discover or load cached MCP tools for `server` and emit token-savings telemetry.
pub fn cmd_tools(
    server: &str,
    refresh: bool,
    search: Option<&str>,
    dry_run: bool,
) -> Result<(Vec<Value>, Value), AppError> {
    let paths = XdgPaths::resolve();
    if dry_run && (refresh || load_cached_tools(&mcp_cache_file(&paths, server)).is_none()) {
        validate_server_name(server)?;
        let profile = load_server_profile(&paths, server)?;
        // Discovery would start or contact the server, so only describe it.
        let plan = json!({
            "dry_run": true,
            "op": "mcp.tools_list",
            "server": profile.name,
            "transport": profile.transport,
            "starts_process": profile.command,
            "contacts": profile.url,
        });
        return Ok((vec![plan], json!({ "dry_run": true })));
    }
    tools_with_paths(&paths, server, refresh, search)
}

/// Invoke an MCP tool via the persistent Unix socket daemon (stdio) or Streamable HTTP (`ureq`).
pub fn cmd_call(
    server: &str,
    tool: &str,
    params: Value,
    dry_run: bool,
    confirmed: bool,
) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    if !dry_run && !confirmed {
        require_confirmation(&paths, server, tool)?;
    }
    call_with_paths(&paths, server, tool, params, dry_run)
}

/// The protocol treats a tool as destructive unless its annotations say otherwise.
fn require_confirmation(paths: &XdgPaths, server: &str, tool: &str) -> Result<(), AppError> {
    let safe = |tools: &[Value]| {
        tools.iter().find(|t| t["name"] == tool).map(|t| {
            let hints = &t["annotations"];
            hints["readOnlyHint"] == true || hints["destructiveHint"] == false
        })
    };
    validate_server_name(server)?;
    let cached = load_cached_tools(&mcp_cache_file(paths, server)).map(|c| c.raw_tools);
    let mut known = cached.as_deref().and_then(safe);
    if known != Some(true) {
        // The cache may predate the tool or its annotations.
        tools_with_paths(paths, server, true, None)?;
        known = load_cached_tools(&mcp_cache_file(paths, server)).and_then(|c| safe(&c.raw_tools));
    }
    match known {
        // An unknown tool goes on to the server, which rejects it with its own error.
        Some(true) | None => Ok(()),
        Some(false) => Err(AppError::validation(
            "CONFIRMATION_REQUIRED",
            format!("MCP tool '{tool}' may change data"),
            "Preview it with --dry-run. Add --yes only when the user authorized this exact action.",
        )
        .with_details(json!({ "server": server, "tool": tool }))
        .with_next_actions(vec!["cli-craft schema mcp.call --json".to_string()])),
    }
}

/// Inspect status of one or all persistent MCP Unix socket daemons.
pub fn cmd_daemon_status(server: Option<&str>) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    daemon_status_with_paths(&paths, server)
}

/// Gracefully shut down one or all persistent MCP Unix socket daemons.
pub fn cmd_daemon_stop(server: Option<&str>, dry_run: bool) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    if dry_run {
        let status = daemon_status_with_paths(&paths, server)?;
        let entries = status["daemons"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![status.clone()]);
        let planned: Vec<Value> = entries
            .iter()
            .filter(|d| d["active"] == true)
            .map(|d| json!({ "op": "mcp.daemon_stop", "server": d["server"], "pid": d["pid"] }))
            .collect();
        return Ok(json!({ "dry_run": true, "planned_actions": planned }));
    }
    daemon_stop_with_paths(&paths, server)
}

/// Entrypoint invoked by hidden internal `cli-craft --mcp-daemon-serve <SERVER>`.
pub fn serve_daemon_blocking(server: &str) -> Result<(), AppError> {
    let paths = XdgPaths::resolve();
    validate_server_name(server)?;
    let profile = load_server_profile(&paths, server)?;
    daemon::serve_daemon_with_paths(&paths, &profile)
}

fn mcp_servers_file(paths: &XdgPaths) -> PathBuf {
    paths.config_dir.join("mcp_servers.json")
}

fn mcp_cache_file(paths: &XdgPaths, server: &str) -> PathBuf {
    paths.cache_dir.join("mcp").join(format!("{server}.json"))
}

pub(crate) fn validate_server_name(name: &str) -> Result<(), AppError> {
    validate_identifier(name, "server name")?;
    if name.contains('/') || name.contains('\\') || name.chars().any(char::is_whitespace) {
        return Err(AppError::validation(
            "INVALID_SERVER_NAME",
            format!("Server name '{name}' cannot contain path separators or whitespace"),
            "Use a simple identifier such as 'github' or 'local-tools'.",
        )
        .with_details(json!({ "server": name }))
        .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()]));
    }
    Ok(())
}

fn server_not_found(server: &str) -> AppError {
    AppError::not_found(
        "SERVER_NOT_FOUND",
        format!("MCP server '{server}' is not registered"),
        "Run 'cli-craft mcp list --json' or register the server with 'cli-craft mcp register'.",
    )
    .with_details(json!({ "server": server }))
    .with_next_actions(vec![
        "cli-craft mcp list --json".to_string(),
        "cli-craft schema mcp.register --json".to_string(),
    ])
}

fn parse_header_env_entries(raw_entries: &[String]) -> Result<BTreeMap<String, String>, AppError> {
    let mut map = BTreeMap::new();
    for entry in raw_entries {
        let Some((raw_header, raw_env)) = entry.split_once('=') else {
            return Err(AppError::validation(
                "INVALID_HEADER_ENV",
                "Invalid --header-env format; expected 'Header=ENV_VAR'",
                "Pass --header-env HeaderName=ENV_VAR_NAME (never raw secret values).",
            )
            .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()]));
        };

        let header = raw_header.trim();
        let env_var = raw_env.trim();

        if header.is_empty()
            || !header
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b) && b != b':')
        {
            return Err(AppError::validation(
                "INVALID_HEADER_NAME",
                format!("Invalid HTTP header name '{header}' in --header-env"),
                "Provide a valid ASCII HTTP header name such as 'Authorization' or 'X-Api-Key'.",
            )
            .with_details(json!({ "header": header }))
            .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()]));
        }

        validate_env_var_name(header, env_var)?;
        map.insert(header.to_string(), env_var.to_string());
    }
    Ok(map)
}

pub(crate) fn validate_env_var_name(header: &str, env_var: &str) -> Result<(), AppError> {
    if env_var.is_empty() {
        return Err(AppError::validation(
            "EMPTY_ENV_VAR_NAME",
            format!("Environment variable name for header '{header}' cannot be empty"),
            "Pass --header-env HeaderName=ENV_VAR_NAME.",
        )
        .with_details(json!({ "header": header })));
    }

    if looks_like_raw_secret(env_var) {
        return Err(AppError::new(
            ExitCode::Auth,
            "RAW_SECRET_REJECTED",
            format!(
                "Refusing to store a raw secret value for header '{header}'; only environment variable names are allowed"
            ),
            "Store the secret in an environment variable and pass --header-env Header=ENV_VAR_NAME.",
        )
        .with_details(json!({ "header": header, "value": REDACTED }))
        .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()]));
    }

    let mut chars = env_var.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let rest_ok = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');

    if !first_ok || !rest_ok {
        return Err(AppError::validation(
            "INVALID_ENV_VAR_NAME",
            format!(
                "Invalid environment variable name for header '{header}'; must match [A-Za-z_][A-Za-z0-9_]*"
            ),
            "Pass only an environment variable name such as GITHUB_TOKEN (never a raw token or secret).",
        )
        .with_details(json!({ "header": header, "value": REDACTED }))
        .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()]));
    }

    Ok(())
}

pub(crate) fn looks_like_raw_secret(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    value.chars().any(char::is_whitespace)
        || lower.starts_with("bearer ")
        || lower.starts_with("basic ")
        || lower.starts_with("token ")
        || value.starts_with("ghp_")
        || value.starts_with("gho_")
        || value.starts_with("ghs_")
        || value.starts_with("ghu_")
        || value.starts_with("github_pat_")
        || value.starts_with("sk-")
        || value.starts_with("sk_live_")
        || value.starts_with("sk_test_")
        || value.starts_with("xoxb-")
        || value.starts_with("xoxp_")
        || value.starts_with("xoxb_")
        || value.starts_with("xoxp-")
        || value.starts_with("AIza")
        || value.starts_with("AKIA")
}

pub(crate) fn validate_http_url(url: &str) -> Result<(), AppError> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .ok_or_else(|| {
            AppError::validation(
                "INVALID_MCP_URL",
                format!("HTTP MCP URL '{trimmed}' must start with http:// or https://"),
                "Pass --url starting with http:// or https://.",
            )
            .with_details(json!({ "url": trimmed }))
        })?;

    let host_part = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host_part.is_empty()
        || trimmed
            .chars()
            .any(|c| (c as u32) < 0x20 || c == '\x7f' || c.is_whitespace())
    {
        return Err(AppError::validation(
            "INVALID_MCP_URL",
            format!("HTTP MCP URL '{trimmed}' is malformed"),
            "Provide a valid http:// or https:// endpoint URL.",
        )
        .with_details(json!({ "url": trimmed })));
    }
    Ok(())
}

fn register_with_paths(paths: &XdgPaths, req: &McpRegisterRequest) -> Result<Value, AppError> {
    validate_server_name(&req.name)?;
    if let Some(ref ikey) = req.idempotency_key {
        validate_identifier(ikey, "idempotency key")?;
    }

    if req.idle_secs == 0 || req.idle_secs > 86_400 {
        return Err(AppError::validation(
            "INVALID_IDLE_SECS",
            format!(
                "--idle-secs must be between 1 and 86400 (got {})",
                req.idle_secs
            ),
            "Pass --idle-secs with a value from 1 to 86400.",
        )
        .with_details(json!({ "idle_secs": req.idle_secs, "min": 1, "max": 86_400 })));
    }

    let header_env = parse_header_env_entries(&req.header_env)?;

    let (command, args, url) = match req.transport {
        McpTransport::Stdio => {
            if let Some(ref u) = req.url
                && !u.trim().is_empty()
            {
                return Err(AppError::validation(
                    "TRANSPORT_FIELD_MISMATCH",
                    "Stdio MCP transport does not accept --url",
                    "Use --command/--args for stdio transport or --transport http for --url.",
                ));
            }
            let cmd = req
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::usage(
                        "MISSING_REQUIRED_ARGUMENT",
                        "Stdio MCP transport requires --command <CMD>",
                        "Pass --command <EXECUTABLE> (e.g. --command npx).",
                    )
                    .with_details(json!({ "missing": "--command", "transport": "stdio" }))
                    .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()])
                })?;
            if cmd.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
                return Err(AppError::validation(
                    "CONTROL_CHAR_REJECTED",
                    "Control character (< 0x20) is forbidden in --command",
                    "Remove control characters from --command.",
                ));
            }
            for arg in &req.args {
                if arg.contains('\0') {
                    return Err(AppError::validation(
                        "CONTROL_CHAR_REJECTED",
                        "NUL byte is forbidden in --args",
                        "Remove NUL bytes from --args.",
                    ));
                }
            }
            (Some(cmd.to_string()), req.args.clone(), None)
        }
        McpTransport::Http => {
            if let Some(ref c) = req.command
                && !c.trim().is_empty()
            {
                return Err(AppError::validation(
                    "TRANSPORT_FIELD_MISMATCH",
                    "HTTP MCP transport does not accept --command",
                    "Use --url for http transport or --transport stdio for --command.",
                ));
            }
            let raw_url = req
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::usage(
                        "MISSING_REQUIRED_ARGUMENT",
                        "HTTP MCP transport requires --url <URL>",
                        "Pass --url https://example.com/mcp.",
                    )
                    .with_details(json!({ "missing": "--url", "transport": "http" }))
                    .with_next_actions(vec!["cli-craft schema mcp.register --json".to_string()])
                })?;
            validate_http_url(raw_url)?;
            (None, Vec::new(), Some(raw_url.to_string()))
        }
    };

    let profile = McpServerProfile {
        name: req.name.clone(),
        transport: req.transport,
        command,
        args,
        url,
        header_env,
        idle_secs: req.idle_secs,
    };

    if req.dry_run {
        return Ok(json!({
            "dry_run": true,
            "changed": true,
            "planned_actions": [
                {
                    "op": "mcp.register",
                    "name": profile.name,
                    "transport": profile.transport,
                    "command": profile.command,
                    "args": profile.args,
                    "url": profile.url,
                    "header_env": profile.header_env,
                    "idle_secs": profile.idle_secs,
                }
            ],
        }));
    }

    if let Some(ref ikey) = req.idempotency_key
        && let Some(mut cached) = lookup_idempotency(paths, "mcp.register", ikey)?
    {
        if let Value::Object(ref mut obj) = cached {
            obj.insert("replayed".to_string(), Value::Bool(true));
        }
        return Ok(cached);
    }

    let file = mcp_servers_file(paths);
    let profile_val = serde_json::to_value(&profile).map_err(|e| {
        AppError::operational(
            "SERIALIZE_FAILED",
            format!("Failed to serialize MCP server profile: {e}"),
            "Retry the command.",
        )
    })?;
    let profile_name = profile.name.clone();
    atomic_update_json_map(&file, true, |map| {
        let mut sorted: BTreeMap<String, Value> = std::mem::take(map).into_iter().collect();
        sorted.insert(profile_name.clone(), profile_val.clone());
        *map = sorted.into_iter().collect();
        Ok(())
    })?;

    let response = json!({
        "ok": true,
        "registered": true,
        "name": profile.name,
        "transport": profile.transport,
        "command": profile.command,
        "args": profile.args,
        "url": profile.url,
        "header_env": profile.header_env,
        "idle_secs": profile.idle_secs,
        "replayed": false,
    });

    if let Some(ref ikey) = req.idempotency_key {
        record_idempotency(paths, "mcp.register", ikey, &response)?;
    }

    Ok(response)
}

fn load_all_profiles(paths: &XdgPaths) -> Result<BTreeMap<String, McpServerProfile>, AppError> {
    let map = read_json_map(&mcp_servers_file(paths))?;
    let mut profiles = BTreeMap::new();
    for (name, val) in map {
        let profile: McpServerProfile = serde_json::from_value(val).map_err(|e| {
            AppError::validation(
                "CORRUPT_MCP_REGISTRY",
                format!("Invalid MCP profile entry for '{name}': {e}"),
                "Repair or re-register the MCP server with 'cli-craft mcp register'.",
            )
        })?;
        profiles.insert(name, profile);
    }
    Ok(profiles)
}

pub(crate) fn load_server_profile(
    paths: &XdgPaths,
    server: &str,
) -> Result<McpServerProfile, AppError> {
    let profiles = load_all_profiles(paths)?;
    profiles
        .get(server)
        .cloned()
        .ok_or_else(|| server_not_found(server))
}

fn list_with_paths(paths: &XdgPaths, search: Option<&str>) -> Result<Vec<Value>, AppError> {
    let profiles = load_all_profiles(paths)?;
    let needle = search.map(str::to_ascii_lowercase);
    let mut items = Vec::with_capacity(profiles.len());

    for profile in profiles.values() {
        if let Some(ref q) = needle {
            let matches_name = profile.name.to_ascii_lowercase().contains(q);
            let matches_cmd = profile
                .command
                .as_deref()
                .is_some_and(|c| c.to_ascii_lowercase().contains(q));
            let matches_url = profile
                .url
                .as_deref()
                .is_some_and(|u| u.to_ascii_lowercase().contains(q));
            if !matches_name && !matches_cmd && !matches_url {
                continue;
            }
        }

        let daemon_active = profile.transport == McpTransport::Stdio
            && daemon::is_daemon_active(paths, &profile.name);

        items.push(json!({
            "name": profile.name,
            "transport": profile.transport,
            "command": profile.command,
            "url": profile.url,
            "idle_secs": profile.idle_secs,
            "daemon_active": daemon_active,
        }));
    }

    Ok(items)
}

fn tools_with_paths(
    paths: &XdgPaths,
    server: &str,
    refresh: bool,
    search: Option<&str>,
) -> Result<(Vec<Value>, Value), AppError> {
    validate_server_name(server)?;
    let profile = load_server_profile(paths, server)?;
    let cache_path = mcp_cache_file(paths, server);

    let (raw_tools, cache_hit, via_daemon, daemon_pid) = if !refresh
        && let Some(cached) = load_cached_tools(&cache_path)
    {
        (cached.raw_tools, true, false, None)
    } else {
        let (fetched, used_daemon, dpid) = match profile.transport {
            McpTransport::Stdio => match daemon::request_tools_list(paths, &profile) {
                Ok(resp) => (resp.tools, true, Some(resp.daemon_pid)),
                Err(err)
                    if err.code == "DAEMON_START_EXITED" || err.code == "UNSUPPORTED_PLATFORM" =>
                {
                    let direct = client::fetch_tools_list(&profile)?;
                    (direct, false, None)
                }
                Err(err) => return Err(err),
            },
            McpTransport::Http => (client::fetch_tools_list(&profile)?, false, None),
        };

        let catalog = CachedToolCatalog {
            server: profile.name.clone(),
            fetched_epoch_ms: current_epoch_ms(),
            raw_tools: fetched.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&catalog).map_err(|e| {
            AppError::operational(
                "SERIALIZE_FAILED",
                format!("Failed to serialize MCP tool cache: {e}"),
                "Retry the command.",
            )
        })?;
        atomic_write_bytes(&cache_path, &bytes, true)?;
        (fetched, false, used_daemon, dpid)
    };

    let raw_json_bytes = serde_json::to_string(&raw_tools)
        .map(|s| s.len())
        .unwrap_or(0);

    let mut all_summaries: Vec<Value> = raw_tools.iter().map(summarize_mcp_tool).collect();
    all_summaries.sort_by(|a, b| {
        let an = a.get("name").and_then(Value::as_str).unwrap_or("");
        let bn = b.get("name").and_then(Value::as_str).unwrap_or("");
        an.cmp(bn)
    });
    let total_tool_count = all_summaries.len();

    let needle = search.map(str::to_ascii_lowercase);
    let items: Vec<Value> = all_summaries
        .into_iter()
        .filter(|item| match needle {
            None => true,
            Some(ref q) => {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let desc = item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                name.contains(q) || desc.contains(q)
            }
        })
        .collect();

    let compact_summary_bytes = serde_json::to_string(&items).map(|s| s.len()).unwrap_or(0);
    let eager_mcp_tokens = raw_json_bytes / 4;
    let cli_craft_tokens = compact_summary_bytes / 4;
    let savings_pct = if eager_mcp_tokens == 0 {
        0.0
    } else {
        let saved = eager_mcp_tokens.saturating_sub(cli_craft_tokens);
        ((saved as f64 / eager_mcp_tokens as f64) * 1000.0).round() / 10.0
    };

    let meta = json!({
        "server": profile.name,
        "transport": profile.transport,
        "cache_hit": cache_hit,
        "via_daemon": via_daemon,
        "daemon_pid": daemon_pid,
        "cache_path": cache_path.to_string_lossy(),
        "tool_count": total_tool_count,
        "matched_count": items.len(),
        "raw_json_bytes": raw_json_bytes,
        "compact_summary_bytes": compact_summary_bytes,
        "eager_mcp_tokens": eager_mcp_tokens,
        "cli_craft_tokens": cli_craft_tokens,
        "savings_pct": savings_pct,
    });

    Ok((items, meta))
}

fn load_cached_tools(path: &PathBuf) -> Option<CachedToolCatalog> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str::<CachedToolCatalog>(&text).ok()
}

fn summarize_mcp_tool(tool: &Value) -> Value {
    let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");

    let annotations = tool.get("annotations");
    let read_only = annotations
        .and_then(|a| a.get("readOnlyHint").or_else(|| a.get("read_only")))
        .or_else(|| tool.get("read_only"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let destructive = annotations
        .and_then(|a| a.get("destructiveHint").or_else(|| a.get("destructive")))
        .or_else(|| tool.get("destructive"))
        .and_then(Value::as_bool)
        .unwrap_or(!read_only);

    let required_params: Vec<String> = tool
        .get("inputSchema")
        .or_else(|| tool.get("input_schema"))
        .and_then(|s| s.get("required"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    json!({
        "name": name,
        "description": description,
        "read_only": read_only,
        "destructive": destructive,
        "required_params": required_params,
    })
}

fn call_with_paths(
    paths: &XdgPaths,
    server: &str,
    tool: &str,
    params: Value,
    dry_run: bool,
) -> Result<Value, AppError> {
    validate_server_name(server)?;
    let profile = load_server_profile(paths, server)?;
    validate_identifier(tool, "tool name")?;

    let normalized_params = match params {
        Value::Null => Value::Object(Map::new()),
        Value::Object(map) => Value::Object(map),
        _ => {
            return Err(AppError::validation(
                "INVALID_TOOL_PARAMS",
                "MCP tool parameters must be a JSON object",
                "Pass a JSON object via --params '{...}' or --stdin.",
            )
            .with_details(json!({ "server": server, "tool": tool }))
            .with_next_actions(vec!["cli-craft schema mcp.call --json".to_string()]));
        }
    };

    if dry_run {
        let safe_params = redact_json_secrets(&normalized_params);
        let rpc_request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": safe_params,
            },
        });
        return Ok(json!({
            "dry_run": true,
            "changed": false,
            "server": profile.name,
            "transport": profile.transport,
            "tool": tool,
            "planned_actions": [
                {
                    "op": "mcp.call",
                    "server": profile.name,
                    "transport": profile.transport,
                    "jsonrpc_request": rpc_request,
                    "header_env": profile.header_env,
                }
            ],
        }));
    }

    match profile.transport {
        McpTransport::Stdio => {
            match daemon::call_tool_via_daemon(paths, &profile, tool, &normalized_params) {
                Ok(resp) => Ok(json!({
                    "ok": true,
                    "server": profile.name,
                    "transport": profile.transport,
                    "tool": tool,
                    "via_daemon": true,
                    "daemon_pid": resp.daemon_pid,
                    "child_pid": resp.child_pid,
                    "calls_served": resp.calls_served,
                    "result": resp.result,
                })),
                Err(err)
                    if err.code == "DAEMON_START_EXITED" || err.code == "UNSUPPORTED_PLATFORM" =>
                {
                    let result = client::call_tool_direct(&profile, tool, &normalized_params)?;
                    Ok(json!({
                        "ok": true,
                        "server": profile.name,
                        "transport": profile.transport,
                        "tool": tool,
                        "via_daemon": false,
                        "daemon_pid": null,
                        "child_pid": null,
                        "calls_served": 1,
                        "result": result,
                    }))
                }
                Err(err) => Err(err),
            }
        }
        McpTransport::Http => {
            let url = profile.url.as_deref().ok_or_else(|| {
                AppError::validation(
                    "INVALID_SERVER_PROFILE",
                    format!("HTTP MCP server '{}' is missing a URL", profile.name),
                    "Re-register the server with --url.",
                )
            })?;
            let result = client::call_tool_http(
                url,
                &profile.header_env,
                tool,
                &normalized_params,
                client::DEFAULT_RPC_TIMEOUT,
            )?;
            Ok(json!({
                "ok": true,
                "server": profile.name,
                "transport": profile.transport,
                "tool": tool,
                "via_daemon": false,
                "daemon_pid": null,
                "child_pid": null,
                "calls_served": 1,
                "result": result,
            }))
        }
    }
}

fn daemon_status_with_paths(paths: &XdgPaths, server: Option<&str>) -> Result<Value, AppError> {
    let profiles = load_all_profiles(paths)?;

    if let Some(name) = server {
        validate_server_name(name)?;
        let default_idle = if let Some(p) = profiles.get(name) {
            p.idle_secs
        } else if daemon::is_daemon_active(paths, name) {
            300
        } else {
            return Err(server_not_found(name));
        };
        let mut infos = daemon::query_daemon_status(paths, name, default_idle);
        let mut status = json!(infos.remove(0));
        if !infos.is_empty() {
            // Several credential sets or registrations are in use at the same time.
            status["other_instances"] = json!(infos);
        }
        return Ok(status);
    }

    let mut names: BTreeSet<String> = profiles.keys().cloned().collect();
    for sock_name in daemon::list_socket_server_names(paths) {
        names.insert(sock_name);
    }

    let mut daemons = Vec::with_capacity(names.len());
    let mut active_count = 0usize;
    for name in &names {
        let default_idle = profiles.get(name).map_or(300, |p| p.idle_secs);
        for info in daemon::query_daemon_status(paths, name, default_idle) {
            if info.active {
                active_count += 1;
            }
            daemons.push(json!(info));
        }
    }

    Ok(json!({
        "daemons": daemons,
        "active_count": active_count,
        "total_servers": names.len(),
    }))
}

fn daemon_stop_with_paths(paths: &XdgPaths, server: Option<&str>) -> Result<Value, AppError> {
    let profiles = load_all_profiles(paths)?;

    if let Some(name) = server {
        validate_server_name(name)?;
        let known = profiles.contains_key(name);
        let was_active = daemon::stop_daemon(paths, name)?;
        if !known && !was_active {
            return Err(server_not_found(name));
        }
        return Ok(json!({
            "ok": true,
            "server": name,
            "stopped": was_active,
            "was_active": was_active,
        }));
    }

    let mut names: BTreeSet<String> = profiles.keys().cloned().collect();
    for sock_name in daemon::list_socket_server_names(paths) {
        names.insert(sock_name);
    }

    let mut stopped_servers = Vec::new();
    for name in names {
        if daemon::stop_daemon(paths, &name)? {
            stopped_servers.push(name);
        }
    }

    Ok(json!({
        "ok": true,
        "stopped_servers": stopped_servers,
        "stopped_count": stopped_servers.len(),
    }))
}

fn redact_json_secrets(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                if is_secret_key(k) {
                    out.insert(k.clone(), Value::String(REDACTED.to_string()));
                } else {
                    out.insert(k.clone(), redact_json_secrets(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_json_secrets).collect()),
        other => other.clone(),
    }
}

fn current_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use crate::core::output::{OutputFormat, OutputOptions, render_paginated_list};

    fn test_paths(base: &Path) -> XdgPaths {
        XdgPaths {
            config_dir: base.join("xdg_cfg").join("cli-craft"),
            data_dir: base.join("xdg_data").join("cli-craft"),
            state_dir: base.join("xdg_state").join("cli-craft"),
            cache_dir: base.join("xdg_cache").join("cli-craft"),
            runtime_dir: base.join("xdg_run").join("cli-craft"),
        }
    }

    fn write_mock_mcp_python(dir: &Path) -> PathBuf {
        let script = dir.join("mock_mcp_server.py");
        fs::write(
            &script,
            r#"import json, os, sys

CALL_COUNT = 0

TOOLS_PAGE_1 = [
    {
        "name": "list_issues",
        "description": "List repository issues with rich filtering options",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "required": ["owner", "repo"],
            "properties": {
                "owner": {"type": "string", "description": "Repository organization or user owner name"},
                "repo": {"type": "string", "description": "Repository slug identifier"},
                "state": {"type": "string", "enum": ["open", "closed", "all"], "description": "Filter by issue lifecycle state"},
                "labels": {"type": "array", "items": {"type": "string"}, "description": "Optional list of label names to match"},
                "per_page": {"type": "integer", "minimum": 1, "maximum": 100, "description": "Page size limit for upstream pagination"}
            }
        }
    }
]

TOOLS_PAGE_2 = [
    {
        "name": "delete_branch",
        "description": "Delete a git branch permanently from a repository",
        "annotations": {"readOnlyHint": False, "destructiveHint": True},
        "inputSchema": {
            "type": "object",
            "required": ["owner", "repo", "branch"],
            "properties": {
                "owner": {"type": "string", "description": "Repository owner"},
                "repo": {"type": "string", "description": "Repository name"},
                "branch": {"type": "string", "description": "Full branch ref name to permanently delete"}
            }
        }
    },
    {
        "name": "whoami",
        "description": "Return current mock server PID and call counter",
        "annotations": {"readOnlyHint": True, "destructiveHint": False},
        "inputSchema": {
            "type": "object",
            "required": [],
            "properties": {
                "tag": {"type": "string", "description": "Optional caller tag echoed back"}
            }
        }
    }
]

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        # Also emit an unsolicited notification to prove client skips non-matching messages cleanly.
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/message", "params": {"info": "booting"}}) + "\n")
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock-py-mcp", "version": "1.0.0"}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        cursor = (msg.get("params") or {}).get("cursor")
        if cursor == "page2":
            result = {"tools": TOOLS_PAGE_2}
        else:
            result = {"tools": TOOLS_PAGE_1, "nextCursor": "page2"}
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        CALL_COUNT += 1
        params = msg.get("params") or {}
        tool = params.get("name")
        args = params.get("arguments") or {}
        if tool == "whoami":
            result = {
                "content": [{
                    "type": "text",
                    "text": json.dumps({"pid": os.getpid(), "call_num": CALL_COUNT, "tag": args.get("tag")})
                }],
                "isError": False
            }
            sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
            sys.stdout.flush()
        elif tool == "fail_tool":
            result = {
                "content": [{"type": "text", "text": "simulated tool failure"}],
                "isError": True
            }
            sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
            sys.stdout.flush()
        else:
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32601, "message": f"Unknown tool: {tool}"}
            }) + "\n")
            sys.stdout.flush()
"#,
        )
        .expect("write mock mcp python script");
        script
    }

    #[test]
    fn case_21_mcp_register_dry_run_matches_spec_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let req = McpRegisterRequest {
            name: "github".to_string(),
            transport: McpTransport::Stdio,
            command: Some("npx".to_string()),
            args: vec![
                "-y".to_string(),
                "@modelcontextprotocol/server-github".to_string(),
            ],
            url: None,
            header_env: vec!["Authorization=GITHUB_TOKEN".to_string()],
            idle_secs: 300,
            dry_run: true,
            idempotency_key: None,
        };

        let val = register_with_paths(&paths, &req).expect("dry run ok");
        let rendered = serde_json::to_string(&val).expect("compact json");
        let expected = r#"{"dry_run":true,"changed":true,"planned_actions":[{"op":"mcp.register","name":"github","transport":"stdio","command":"npx","args":["-y","@modelcontextprotocol/server-github"],"url":null,"header_env":{"Authorization":"GITHUB_TOKEN"},"idle_secs":300}]}"#;
        assert_eq!(rendered, expected);
        assert!(!paths.config_dir.exists(), "dry-run must never touch disk");
    }

    #[test]
    fn case_22_mcp_list_empty_matches_spec_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let items = list_with_paths(&paths, None).expect("list empty ok");
        assert!(items.is_empty());

        let opts = OutputOptions {
            format: OutputFormat::Json,
            fields: None,
            limit: 25,
            cursor: None,
            max_bytes: None,
            full: false,
            quiet: false,
            verbose: false,
        };
        let rendered = render_paginated_list(
            &items,
            MCP_LIST_ALLOWED_FIELDS,
            "cli-craft schema mcp.list",
            &opts,
        )
        .expect("render empty list");
        let expected = r#"{"items":[],"total":0,"has_more":false,"next_cursor":null}"#;
        assert_eq!(rendered, expected);
    }

    #[test]
    fn case_23_mcp_call_unknown_server_matches_spec_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let err = call_with_paths(&paths, "missing-srv", "list_issues", json!({}), false)
            .expect_err("must fail with SERVER_NOT_FOUND");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        let expected = r#"{"ok":false,"error":{"type":"urn:cli-craft:error:not_found","code":"SERVER_NOT_FOUND","category":"not_found","message":"MCP server 'missing-srv' is not registered","retryable":false,"retry_after_ms":null,"details":{"server":"missing-srv"},"recovery_hint":"Run 'cli-craft mcp list --json' or register the server with 'cli-craft mcp register'.","next_actions":["cli-craft mcp list --json","cli-craft schema mcp.register --json"]}}"#;
        assert_eq!(err.render_json(), expected);
    }

    #[test]
    fn register_rejects_raw_secrets_and_invalid_transport_and_honors_idempotency() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());

        // Raw secret in --header-env MUST be rejected without echoing the secret!
        let bad_secret_req = McpRegisterRequest {
            name: "gh".to_string(),
            transport: McpTransport::Http,
            command: None,
            args: vec![],
            url: Some("https://mcp.example.invalid/rpc".to_string()),
            header_env: vec!["Authorization=Bearer sk-live-99999".to_string()],
            idle_secs: 60,
            dry_run: false,
            idempotency_key: None,
        };
        let err = register_with_paths(&paths, &bad_secret_req).expect_err("must reject raw secret");
        assert_eq!(err.exit_code, ExitCode::Auth);
        assert_eq!(err.code, "RAW_SECRET_REJECTED");
        assert!(!err.render_json().contains("sk-live-99999"));

        // ghp_ prefix rejected too
        let ghp_req = McpRegisterRequest {
            header_env: vec!["Authorization=ghp_1234567890abcdef".to_string()],
            ..bad_secret_req.clone()
        };
        let err2 = register_with_paths(&paths, &ghp_req).expect_err("must reject ghp token");
        assert_eq!(err2.exit_code, ExitCode::Auth);
        assert!(!err2.render_json().contains("ghp_1234567890abcdef"));

        // HTTP without http:// or https:// rejected
        let bad_url = McpRegisterRequest {
            header_env: vec!["Authorization=API_TOKEN".to_string()],
            url: Some("ftp://invalid.example".to_string()),
            ..bad_secret_req.clone()
        };
        let err3 = register_with_paths(&paths, &bad_url).expect_err("must reject ftp url");
        assert_eq!(err3.exit_code, ExitCode::Validation);
        assert_eq!(err3.code, "INVALID_MCP_URL");

        // Valid HTTP registration with idempotency replay
        let good_http = McpRegisterRequest {
            name: "remote-api".to_string(),
            transport: McpTransport::Http,
            command: None,
            args: vec![],
            url: Some("https://mcp.example.invalid/rpc".to_string()),
            header_env: vec!["Authorization=REMOTE_MCP_TOKEN".to_string()],
            idle_secs: 120,
            dry_run: false,
            idempotency_key: Some("reg-key-1".to_string()),
        };
        let first = register_with_paths(&paths, &good_http).expect("first register ok");
        assert_eq!(first["ok"], true);
        assert_eq!(first["replayed"], false);

        let second = register_with_paths(&paths, &good_http).expect("replayed register ok");
        assert_eq!(second["replayed"], true);

        let listed = list_with_paths(&paths, Some("remote")).expect("list filtered");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["name"], "remote-api");
        assert_eq!(listed[0]["transport"], "http");
        assert_eq!(listed[0]["daemon_active"], false);
    }

    #[test]
    fn call_dry_run_redacts_secret_params_and_emits_jsonrpc_plan() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let reg = McpRegisterRequest {
            name: "demo".to_string(),
            transport: McpTransport::Stdio,
            command: Some("python3".to_string()),
            args: vec!["-V".to_string()],
            url: None,
            header_env: vec!["Authorization=DEMO_TOKEN".to_string()],
            idle_secs: 60,
            dry_run: false,
            idempotency_key: None,
        };
        register_with_paths(&paths, &reg).expect("register demo");

        let plan = call_with_paths(
            &paths,
            "demo",
            "create_secret",
            json!({"repo": "cli-craft", "api_token": "super-secret-value-123"}),
            true,
        )
        .expect("dry-run plan ok");
        assert_eq!(plan["dry_run"], true);
        assert_eq!(
            plan["planned_actions"][0]["jsonrpc_request"]["method"],
            "tools/call"
        );
        assert_eq!(
            plan["planned_actions"][0]["jsonrpc_request"]["params"]["arguments"]["api_token"],
            REDACTED
        );
        assert!(!plan.to_string().contains("super-secret-value-123"));
    }

    #[cfg(unix)]
    #[test]
    fn end_to_end_stdio_session_and_persistent_unix_socket_daemon_reuse_and_token_savings() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let script = write_mock_mcp_python(tmp.path());

        // 1. Direct StdioMcpSession test: paginated tools/list + tools/call + error mapping
        {
            let mut direct = client::StdioMcpSession::connect(
                "python3",
                &[script.to_string_lossy().into_owned()],
                Duration::from_secs(5),
            )
            .expect("direct stdio session connect");
            let tools = direct
                .list_tools(Duration::from_secs(5))
                .expect("paginated tools/list");
            assert_eq!(tools.len(), 3, "must aggregate both tools/list pages");

            let call_res = direct
                .call_tool("whoami", &json!({"tag": "direct"}), Duration::from_secs(5))
                .expect("direct whoami call");
            let text = call_res["content"][0]["text"].as_str().expect("text");
            let parsed: Value = serde_json::from_str(text).expect("json body");
            assert_eq!(parsed["call_num"], 1);
            assert_eq!(parsed["tag"], "direct");

            // Tool reporting isError: true fails truthfully
            let tool_err = direct
                .call_tool("fail_tool", &json!({}), Duration::from_secs(5))
                .expect_err("isError must fail");
            assert_eq!(tool_err.exit_code, ExitCode::Operational);
            assert_eq!(tool_err.code, "MCP_TOOL_ERROR");

            // Unknown tool returns JSON-RPC -32601 -> ExitCode::NotFound
            let missing_err = direct
                .call_tool("no_such_tool", &json!({}), Duration::from_secs(5))
                .expect_err("unknown tool must fail");
            assert_eq!(missing_err.exit_code, ExitCode::NotFound);
        }

        // 2. Register server profile and launch real 0700 Unix socket daemon thread!
        let reg = McpRegisterRequest {
            name: "py-mock".to_string(),
            transport: McpTransport::Stdio,
            command: Some("python3".to_string()),
            args: vec![script.to_string_lossy().into_owned()],
            url: None,
            header_env: vec![],
            idle_secs: 60,
            dry_run: false,
            idempotency_key: None,
        };
        register_with_paths(&paths, &reg).expect("register py-mock");
        let profile = load_server_profile(&paths, "py-mock").expect("load profile");

        let (ready_tx, ready_rx) = mpsc::channel();
        let d_paths = paths.clone();
        let d_profile = profile.clone();
        let daemon_handle = thread::spawn(move || {
            daemon::serve_daemon_with_hooks(&d_paths, &d_profile, Some(ready_tx), None)
        });
        ready_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("ready signal")
            .expect("daemon bound cleanly");

        // Verify mcp list shows daemon_active == true
        let listed = list_with_paths(&paths, None).expect("list active");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["daemon_active"], true);

        // 3. First `mcp tools` queries warm daemon, caches atomically, computes real token savings!
        let (items1, meta1) =
            tools_with_paths(&paths, "py-mock", false, None).expect("tools cache miss");
        assert_eq!(items1.len(), 3);
        assert_eq!(meta1["cache_hit"], false);
        assert_eq!(meta1["via_daemon"], true);
        let eager = meta1["eager_mcp_tokens"].as_u64().expect("eager tokens");
        let compact = meta1["cli_craft_tokens"].as_u64().expect("compact tokens");
        let savings_pct = meta1["savings_pct"].as_f64().expect("savings pct");
        assert!(
            eager > compact,
            "expected token savings: eager={eager}, compact={compact}"
        );
        assert!(
            savings_pct > 30.0,
            "expected >30% savings, got {savings_pct}"
        );

        // Verify summarized fields match MCP_TOOLS_ALLOWED_FIELDS
        let list_issues = items1
            .iter()
            .find(|t| t["name"] == "list_issues")
            .expect("list_issues present");
        assert_eq!(list_issues["read_only"], true);
        assert_eq!(list_issues["destructive"], false);
        assert_eq!(list_issues["required_params"], json!(["owner", "repo"]));

        // Second `mcp tools` hits disk cache without hitting daemon!
        let (items2, meta2) =
            tools_with_paths(&paths, "py-mock", false, Some("branch")).expect("tools cache hit");
        assert_eq!(meta2["cache_hit"], true);
        assert_eq!(items2.len(), 1);
        assert_eq!(items2[0]["name"], "delete_branch");
        assert_eq!(items2[0]["destructive"], true);

        // 4. Multiple `mcp call` invocations MUST reuse the exact same warm child process PID!
        let c1 = call_with_paths(&paths, "py-mock", "whoami", json!({"tag": "first"}), false)
            .expect("first warm call");
        let c2 = call_with_paths(&paths, "py-mock", "whoami", json!({"tag": "second"}), false)
            .expect("second warm call");
        let c3 = call_with_paths(&paths, "py-mock", "whoami", json!({"tag": "third"}), false)
            .expect("third warm call");

        assert_eq!(c1["via_daemon"], true);
        assert_eq!(c2["via_daemon"], true);
        assert_eq!(c3["via_daemon"], true);

        // calls_served: 1 (tools_list) -> 2 (c1) -> 3 (c2) -> 4 (c3)
        assert_eq!(c1["calls_served"], 2);
        assert_eq!(c2["calls_served"], 3);
        assert_eq!(c3["calls_served"], 4);

        let p1: Value =
            serde_json::from_str(c1["result"]["content"][0]["text"].as_str().expect("t1"))
                .expect("p1");
        let p2: Value =
            serde_json::from_str(c2["result"]["content"][0]["text"].as_str().expect("t2"))
                .expect("p2");
        let p3: Value =
            serde_json::from_str(c3["result"]["content"][0]["text"].as_str().expect("t3"))
                .expect("p3");

        // Exact same child OS PID & monotonic in-process call counter prove warm session reuse!
        assert_eq!(p1["pid"], p2["pid"]);
        assert_eq!(p2["pid"], p3["pid"]);
        assert_eq!(p1["call_num"], 1);
        assert_eq!(p2["call_num"], 2);
        assert_eq!(p3["call_num"], 3);

        // 5. Inspect daemon status
        let status = daemon_status_with_paths(&paths, Some("py-mock")).expect("daemon status");
        assert_eq!(status["active"], true);
        assert_eq!(status["calls_served"], 4);
        assert!(status["pid"].as_u64().is_some());
        assert!(status["started_epoch_ms"].as_u64().is_some());

        // 6. Gracefully stop daemon via `cmd_daemon_stop` and verify cleanup!
        let stopped = daemon_stop_with_paths(&paths, Some("py-mock")).expect("daemon stop");
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["stopped"], true);
        assert_eq!(stopped["was_active"], true);

        daemon_handle
            .join()
            .expect("daemon thread joined")
            .expect("daemon exited cleanly");

        let status_after =
            daemon_status_with_paths(&paths, Some("py-mock")).expect("status after stop");
        assert_eq!(status_after["active"], false);
        assert!(!daemon::socket_path_for(&paths, "py-mock").exists());
        assert!(!daemon::token_path_for(&paths, "py-mock").exists());
    }
}
