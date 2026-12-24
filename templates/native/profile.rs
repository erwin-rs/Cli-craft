use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub mod client;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

/// A compiled client carries no background process. The packed build of the same client does.
pub mod sessions {
    use super::McpServerProfile;
    use crate::core::error::AppError;
    use serde_json::Value;

    fn unsupported() -> AppError {
        AppError::validation(
            "SESSIONS_NOT_AVAILABLE",
            "this compiled client cannot keep a server open",
            "Generate it with --build-mode pack, or call the command without --keep-session.",
        )
    }
    pub fn call(
        _: &McpServerProfile,
        _: &str,
        _: &str,
        _: &str,
        _: &Value,
        _: std::time::Duration,
    ) -> Result<Value, AppError> {
        Err(unsupported())
    }
    pub fn manage(_: &str, _: Option<&str>) -> Result<Value, AppError> {
        Err(unsupported())
    }
}
