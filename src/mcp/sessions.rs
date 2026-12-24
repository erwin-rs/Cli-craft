//! Named sessions of generated MCP clients. Each session is a daemon that keeps one local
//! server open, so a later call finds the same page, file or job.

use std::time::Duration;

use serde_json::{Value, json};

use super::daemon;
use super::{McpServerProfile, McpTransport};
use crate::core::error::AppError;
use crate::core::storage::XdgPaths;

fn named(
    profile: &McpServerProfile,
    client: &str,
    session: &str,
) -> Result<McpServerProfile, AppError> {
    let valid = (1..=32).contains(&session.len())
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid {
        return Err(AppError::validation(
            "INVALID_SESSION_NAME",
            format!("invalid session name '{session}'"),
            "Use 1 to 32 letters, digits, '-' or '_'.",
        ));
    }
    if profile.transport != McpTransport::Stdio {
        return Err(AppError::validation(
            "SESSION_REQUIRES_LOCAL_SERVER",
            "only local MCP servers can stay open",
            "Call the command without --keep-session.",
        ));
    }
    let mut profile = profile.clone();
    profile.name = format!("{client}@{session}");
    Ok(profile)
}

/// Call a tool in a named session, starting the server when needed.
pub fn call(
    profile: &McpServerProfile,
    client: &str,
    session: &str,
    tool: &str,
    arguments: &Value,
    timeout: Duration,
) -> Result<Value, AppError> {
    let profile = named(profile, client, session)?;
    let paths = XdgPaths::resolve();
    daemon::call_tool_within(&paths, &profile, tool, arguments, timeout).map(|r| r.result)
}

/// List the open sessions of a client, or close one.
pub fn manage(client: &str, stop: Option<&str>) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    let prefix = format!("{client}@");
    if let Some(session) = stop {
        let closed = daemon::stop_daemon(&paths, &format!("{prefix}{session}"))?;
        return Ok(json!({ "session": session, "closed": closed }));
    }
    let open: Vec<Value> = daemon::list_socket_server_names(&paths)
        .iter()
        .filter(|name| name.starts_with(&prefix))
        .flat_map(|name| daemon::query_daemon_status(&paths, name, 0))
        .map(|d| {
            json!({
                "session": d.server[prefix.len()..],
                "busy": d.busy,
                "calls_served": d.calls_served,
                "started_epoch_ms": d.started_epoch_ms,
                "closes_after_idle_secs": d.idle_secs,
                "server_pid": d.child_pid,
            })
        })
        .collect();
    Ok(json!({ "sessions": open }))
}

/// Entry point of the background process of a session.
pub fn serve(profile: &Value, client: &str, name: &str) -> Result<(), AppError> {
    let profile: McpServerProfile = serde_json::from_value(profile.clone()).map_err(|_| {
        AppError::validation(
            "INVALID_SERVER_PROFILE",
            "the client has no valid MCP server profile",
            "Generate the client again.",
        )
    })?;
    let session = name.strip_prefix(&format!("{client}@")).unwrap_or_default();
    let profile = named(&profile, client, session)?;
    daemon::serve_daemon_with_paths(&XdgPaths::resolve(), &profile)
}
