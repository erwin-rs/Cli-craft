use serde::Serialize;
use serde_json::{Map, Value, json};

/// Semantic exit codes per the 2026 Agent-First CLI Standard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ExitCode {
    Ok = 0,
    Operational = 1,
    Usage = 2,
    Validation = 3,
    Auth = 4,
    Transient = 5,
    NotFound = 6,
    Interrupted = 130,
}

impl ExitCode {
    #[must_use]
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    #[must_use]
    pub const fn category(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Operational => "operational",
            Self::Usage => "usage",
            Self::Validation => "validation",
            Self::Auth => "auth",
            Self::Transient => "transient",
            Self::NotFound => "not_found",
            Self::Interrupted => "interrupted",
        }
    }
}

/// RFC 9457-inspired structured error payload emitted strictly to stderr.
#[derive(Debug, Clone, Serialize)]
pub struct ErrorBody {
    #[serde(rename = "type")]
    pub error_type: String,
    pub code: String,
    pub category: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
    pub details: Value,
    pub recovery_hint: String,
    pub next_actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorEnvelope {
    pub ok: bool,
    pub error: ErrorBody,
}

#[derive(Debug, Clone)]
pub struct AppErrorInner {
    pub exit_code: ExitCode,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: Option<u64>,
    pub details: Value,
    pub recovery_hint: String,
    pub next_actions: Vec<String>,
}

/// Boxed error keeps `Result<T, AppError>` small (8 bytes) across the entire crate.
#[derive(Debug, Clone)]
pub struct AppError(Box<AppErrorInner>);

impl std::ops::Deref for AppError {
    type Target = AppErrorInner;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AppError {
    #[must_use]
    pub fn new(
        exit_code: ExitCode,
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self(Box::new(AppErrorInner {
            exit_code,
            code: code.into(),
            message: message.into(),
            retryable: matches!(exit_code, ExitCode::Transient),
            retry_after_ms: None,
            details: Value::Object(Map::new()),
            recovery_hint: recovery_hint.into(),
            next_actions: Vec::new(),
        }))
    }

    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.0.details = details;
        self
    }

    #[must_use]
    pub fn with_next_actions(mut self, actions: Vec<String>) -> Self {
        self.0.next_actions = actions;
        self
    }

    #[must_use]
    pub fn with_retry_after_ms(mut self, ms: u64) -> Self {
        self.0.retryable = true;
        self.0.retry_after_ms = Some(ms);
        self
    }

    /// Keep the transient category for an outcome that nobody should repeat blindly.
    #[must_use]
    pub fn without_retry(mut self) -> Self {
        self.0.retryable = false;
        self.0.retry_after_ms = None;
        self
    }

    #[must_use]
    pub fn usage(
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self::new(ExitCode::Usage, code, message, recovery_hint)
    }

    #[must_use]
    pub fn validation(
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self::new(ExitCode::Validation, code, message, recovery_hint)
    }

    #[must_use]
    pub fn auth(
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self::new(ExitCode::Auth, code, message, recovery_hint)
    }

    #[must_use]
    pub fn not_found(
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self::new(ExitCode::NotFound, code, message, recovery_hint)
    }

    #[must_use]
    pub fn operational(
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self::new(ExitCode::Operational, code, message, recovery_hint)
    }

    #[must_use]
    pub fn transient(
        code: impl Into<String>,
        message: impl Into<String>,
        recovery_hint: impl Into<String>,
    ) -> Self {
        Self::new(ExitCode::Transient, code, message, recovery_hint)
    }

    #[must_use]
    pub fn to_envelope(&self) -> ErrorEnvelope {
        let cat = self.exit_code.category().to_string();
        ErrorEnvelope {
            ok: false,
            error: ErrorBody {
                error_type: format!("urn:cli-craft:error:{cat}"),
                code: self.code.clone(),
                category: cat,
                message: self.message.clone(),
                retryable: self.retryable,
                retry_after_ms: self.retry_after_ms,
                details: self.details.clone(),
                recovery_hint: self.recovery_hint.clone(),
                next_actions: self.next_actions.clone(),
            },
        }
    }

    #[must_use]
    pub fn render_json(&self) -> String {
        serde_json::to_string(&self.to_envelope()).unwrap_or_else(|_| {
            "{\"ok\":false,\"error\":{\"type\":\"urn:cli-craft:error:operational\",\"code\":\"SERIALIZATION_ERROR\",\"category\":\"operational\",\"message\":\"Failed to serialize error envelope\",\"retryable\":false,\"retry_after_ms\":null,\"details\":{},\"recovery_hint\":\"Retry with --json.\",\"next_actions\":[]}}".to_string()
        })
    }

    #[must_use]
    pub fn render_plain(&self) -> String {
        format!(
            "error [{}]: {}\nhint: {}",
            self.code, self.message, self.recovery_hint
        )
    }
}

/// Translate clap parsing errors into deterministic RFC 9457 usage errors.
#[must_use]
pub fn from_clap_error(err: &clap::Error, raw_args: &[String]) -> AppError {
    use clap::error::{ContextKind, ErrorKind};

    let subcmd_tokens = extract_subcommand_path(raw_args);
    let help_cmd = if subcmd_tokens.is_empty() {
        "cli-craft --help".to_string()
    } else {
        format!("cli-craft {} --help", subcmd_tokens.join(" "))
    };
    let schema_cmd = if subcmd_tokens.is_empty() {
        "cli-craft schema --json".to_string()
    } else {
        format!("cli-craft schema {}", subcmd_tokens.join("."))
    };

    match err.kind() {
        ErrorKind::UnknownArgument => {
            let flag = err
                .get(ContextKind::InvalidArg)
                .map(ToString::to_string)
                .unwrap_or_else(|| "unknown".to_string());
            AppError::usage(
                "UNKNOWN_FLAG",
                format!("Unknown flag '{flag}'"),
                format!("Run '{help_cmd}' or '{schema_cmd}' to inspect valid flags."),
            )
            .with_details(json!({ "flag": flag }))
            .with_next_actions(vec![help_cmd, schema_cmd])
        }
        ErrorKind::InvalidSubcommand => {
            let sub = err
                .get(ContextKind::InvalidSubcommand)
                .map(ToString::to_string)
                .unwrap_or_else(|| "unknown".to_string());
            AppError::usage(
                "UNKNOWN_COMMAND",
                format!("Unknown command '{sub}'"),
                "Run 'cli-craft schema --json' to list available commands.",
            )
            .with_details(json!({ "command": sub }))
            .with_next_actions(vec![
                "cli-craft --help".to_string(),
                "cli-craft schema --json".to_string(),
            ])
        }
        ErrorKind::MissingRequiredArgument => {
            let missing = err
                .get(ContextKind::InvalidArg)
                .map(ToString::to_string)
                .unwrap_or_else(|| "argument".to_string());
            AppError::usage(
                "MISSING_REQUIRED_ARGUMENT",
                format!("Missing required argument: {missing}"),
                format!("Run '{help_cmd}' or '{schema_cmd}' to inspect required arguments."),
            )
            .with_details(json!({ "missing": missing }))
            .with_next_actions(vec![help_cmd, schema_cmd])
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            let arg = err
                .get(ContextKind::InvalidArg)
                .map(ToString::to_string)
                .unwrap_or_else(|| "argument".to_string());
            let val = err
                .get(ContextKind::InvalidValue)
                .map(ToString::to_string)
                .unwrap_or_default();
            AppError::usage(
                "INVALID_ARGUMENT_VALUE",
                format!("Invalid value '{val}' for {arg}"),
                format!("Run '{help_cmd}' or '{schema_cmd}' to inspect allowed values."),
            )
            .with_details(json!({ "arg": arg, "value": val }))
            .with_next_actions(vec![help_cmd, schema_cmd])
        }
        _ => {
            let first_line = err
                .to_string()
                .lines()
                .next()
                .unwrap_or("Invalid CLI usage")
                .trim_start_matches("error: ")
                .to_string();
            AppError::usage(
                "USAGE_ERROR",
                first_line,
                format!("Run '{help_cmd}' or '{schema_cmd}' for valid usage."),
            )
            .with_next_actions(vec![help_cmd, schema_cmd])
        }
    }
}

fn extract_subcommand_path(raw_args: &[String]) -> Vec<String> {
    const TOP_COMMANDS: &[&str] = &[
        "research",
        "generate",
        "version",
        "schema",
        "skill",
        "config",
        "validate-path",
        "audit",
        "mcp",
        "openapi",
        "app",
        "preview",
        "matrix",
    ];
    const SUB_COMMANDS: &[&str] = &[
        "render",
        "path",
        "list",
        "get",
        "set",
        "list-rules",
        "run",
        "register",
        "tools",
        "call",
        "daemon",
        "inspect",
        "validate",
        "capture",
        "can",
        "preflight",
    ];

    let mut path = Vec::new();
    let mut skip_next = false;
    for arg in raw_args.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg.starts_with('-') {
            if matches!(
                arg.as_str(),
                "--format"
                    | "--fields"
                    | "--limit"
                    | "--cursor"
                    | "--max-bytes"
                    | "--idempotency-key"
                    | "--output"
                    | "--out"
                    | "--root"
                    | "--kind"
                    | "--search"
                    | "--bin"
                    | "--runs"
                    | "--timeout-ms"
                    | "--key"
                    | "--value"
                    | "--json-input"
                    | "--name"
                    | "--transport"
                    | "--command"
                    | "--args"
                    | "--url"
                    | "--header-env"
                    | "--idle-secs"
                    | "--server"
                    | "--tool"
                    | "--params"
                    | "--spec"
                    | "--tag"
                    | "--operation"
                    | "--base-url"
                    | "--auth-env"
                    | "--manifest"
                    | "--app"
                    | "--recipe"
                    | "--artifact"
                    | "--summary"
                    | "--session"
                    | "--out-root"
                    | "--target"
                    | "--registry"
                    | "--query"
                    | "--matrix"
                    | "--from"
                    | "--source"
                    | "--openapi"
                    | "--mcp"
                    | "--cli"
                    | "--bin-dir"
                    | "--adapter"
                    | "--inventory"
                    | "--script"
                    | "--evidence"
                    | "--observations"
                    | "--get"
                    | "--docs"
                    | "--rea"
            ) {
                skip_next = true;
            }
            continue;
        }
        if path.is_empty() && TOP_COMMANDS.contains(&arg.as_str()) {
            path.push(arg.clone());
        } else if path.len() == 1 && SUB_COMMANDS.contains(&arg.as_str()) {
            path.push(arg.clone());
            break;
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_envelope_has_required_rfc9457_fields() {
        let err = AppError::validation("BAD_INPUT", "bad input", "fix it")
            .with_details(json!({"field": "x"}))
            .with_next_actions(vec!["cli-craft schema --json".to_string()]);
        let raw = err.render_json();
        let v: Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["type"], "urn:cli-craft:error:validation");
        assert_eq!(v["error"]["code"], "BAD_INPUT");
        assert_eq!(v["error"]["category"], "validation");
        assert_eq!(v["error"]["retryable"], false);
        assert_eq!(v["error"]["recovery_hint"], "fix it");
    }
}
