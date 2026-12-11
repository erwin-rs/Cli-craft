use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::json;

use crate::core::error::AppError;

pub const REDACTED: &str = "[REDACTED]";

/// Type-level secret wrapper that never prints its inner value via Debug or Display.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn expose_for_storage(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

/// Detect whether a config/env key name represents sensitive credential material.
#[must_use]
pub fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("apikey")
        || lower.contains("api_key")
        || lower.contains("api-key")
        || lower.ends_with("_key")
        || lower.ends_with("-key")
        || lower == "key"
        || lower.contains("credential")
        || lower.contains("bearer")
}

/// Redact a value if its key name is sensitive.
#[must_use]
pub fn display_value_for_key(key: &str, value: &str) -> (String, bool) {
    if is_secret_key(key) {
        (REDACTED.to_string(), true)
    } else {
        (value.to_string(), false)
    }
}

/// Validate a configuration or identifier key against LLM hallucinations and control chars.
pub fn validate_identifier(name: &str, kind: &str) -> Result<(), AppError> {
    if name.trim().is_empty() {
        return Err(AppError::validation(
            "EMPTY_IDENTIFIER",
            format!("{kind} cannot be empty"),
            format!("Provide a non-empty {kind}."),
        )
        .with_details(json!({ "kind": kind })));
    }
    if name.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err(AppError::validation(
            "CONTROL_CHAR_REJECTED",
            format!("Control character (< 0x20) is forbidden in {kind}"),
            format!("Remove control characters from {kind}."),
        )
        .with_details(json!({ "kind": kind })));
    }
    if name.contains('?') || name.contains('#') {
        return Err(AppError::validation(
            "QUERY_SMUGGLING",
            format!("Embedded query/fragment character '?' or '#' is forbidden in {kind}"),
            format!("Remove '?' or '#' characters from {kind}."),
        )
        .with_details(json!({ "kind": kind })));
    }
    if name.contains("..") {
        return Err(AppError::validation(
            "PATH_TRAVERSAL",
            format!("Traversal sequence '..' is forbidden in {kind}"),
            format!("Provide a clean {kind} without '..'."),
        )
        .with_details(json!({ "kind": kind })));
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%25")
    {
        return Err(AppError::validation(
            "DOUBLE_ENCODING_DETECTED",
            format!("Percent-encoded traversal or double-encoding sequence is forbidden in {kind}"),
            format!("Pass raw decoded characters without percent-encoding in {kind}."),
        )
        .with_details(json!({ "kind": kind })));
    }
    Ok(())
}

/// Result of validating a workspace-bounded filesystem path.
#[derive(Debug, Clone, Serialize)]
pub struct ValidatedPath {
    pub input: String,
    pub normalized: String,
    pub valid: bool,
    pub within_root: bool,
    #[serde(skip)]
    pub resolved: PathBuf,
}

/// Validate a path against traversal, control chars, query/fragment smuggling,
/// double percent-encoding, and symlink escape outside `root`.
pub fn validate_safe_path(input: &str, root: &Path) -> Result<ValidatedPath, AppError> {
    if input.trim().is_empty() {
        return Err(AppError::validation(
            "EMPTY_PATH",
            "Path cannot be empty",
            "Provide a non-empty relative path inside the workspace root.",
        )
        .with_details(json!({ "input": input }))
        .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
    }

    // 1. Reject ASCII control chars (< 0x20, DEL, NUL)
    if input.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err(AppError::validation(
            "CONTROL_CHAR_REJECTED",
            "Control character (< 0x20) is forbidden in paths",
            "Remove non-printable control characters from the path.",
        )
        .with_details(json!({ "input": input }))
        .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
    }

    // 2. Reject explicit '..' traversal components (POSIX or Windows separator)
    let raw_path = Path::new(input);
    let has_parent_dir = raw_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
        || input.split(['/', '\\']).any(|seg| seg == "..");
    if has_parent_dir {
        return Err(AppError::validation(
            "PATH_TRAVERSAL",
            "Path traversal segment '..' is forbidden",
            "Provide a relative path inside the workspace root without '..' segments.",
        )
        .with_details(json!({ "input": input }))
        .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
    }

    // 3. Reject URL query or fragment smuggling
    if input.contains('?') || input.contains('#') {
        return Err(AppError::validation(
            "QUERY_SMUGGLING",
            "Embedded query/fragment character '?' or '#' is forbidden in paths",
            "Strip query or fragment suffixes before passing a filesystem path.",
        )
        .with_details(json!({ "input": input }))
        .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
    }

    // 4. Reject percent-encoded traversal / double encoding
    let lower = input.to_ascii_lowercase();
    if lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%25")
    {
        return Err(AppError::validation(
            "DOUBLE_ENCODING_DETECTED",
            "Percent-encoded traversal or double-encoding sequence is forbidden in paths",
            "Provide an unencoded relative path inside the workspace root.",
        )
        .with_details(json!({ "input": input }))
        .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
    }

    // 5. Enforce boundary relative to canonical root
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());

    if raw_path.is_absolute() {
        let canonical_target = canonicalize_with_nonexistent_tail(raw_path)?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err(AppError::validation(
                "ROOT_ESCAPE",
                "Absolute path escapes the workspace root boundary",
                "Provide a path located inside the configured --root directory.",
            )
            .with_details(json!({ "input": input }))
            .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
        }
        let rel = canonical_target
            .strip_prefix(&canonical_root)
            .unwrap_or(&canonical_target);
        return Ok(ValidatedPath {
            input: input.to_string(),
            normalized: normalize_slashes(rel),
            valid: true,
            within_root: true,
            resolved: canonical_target,
        });
    }

    // Normalize relative path lexically (strip leading `./`)
    let mut clean_rel = PathBuf::new();
    for comp in raw_path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => clean_rel.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::validation(
                    "PATH_TRAVERSAL",
                    "Path traversal segment '..' is forbidden",
                    "Provide a relative path inside the workspace root without '..' segments.",
                )
                .with_details(json!({ "input": input }))
                .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
            }
        }
    }

    let candidate = canonical_root.join(&clean_rel);
    let canonical_target = canonicalize_with_nonexistent_tail(&candidate)?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(AppError::validation(
            "SYMLINK_ESCAPE",
            "Resolved path escapes the workspace root boundary via symlink",
            "Use a path whose symlinks stay inside the configured --root directory.",
        )
        .with_details(json!({ "input": input }))
        .with_next_actions(vec!["cli-craft schema validate-path --json".to_string()]));
    }

    let normalized = normalize_slashes(&clean_rel);
    Ok(ValidatedPath {
        input: input.to_string(),
        normalized,
        valid: true,
        within_root: true,
        resolved: canonical_target,
    })
}

fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf, AppError> {
    if path.exists() {
        return path.canonicalize().map_err(|e| {
            AppError::operational(
                "PATH_CANONICALIZE_FAILED",
                format!("Failed to canonicalize path: {e}"),
                "Verify directory permissions and retry.",
            )
        });
    }
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    while !existing.exists() {
        if let Some(name) = existing.file_name() {
            tail.push(name.to_os_string());
        } else {
            break;
        }
        if !existing.pop() {
            break;
        }
    }
    let mut base = if existing.exists() {
        existing.canonicalize().map_err(|e| {
            AppError::operational(
                "PATH_CANONICALIZE_FAILED",
                format!("Failed to canonicalize ancestor directory: {e}"),
                "Verify directory permissions and retry.",
            )
        })?
    } else {
        existing
    };
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    Ok(base)
}

fn normalize_slashes(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.is_empty() { ".".to_string() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_never_leaks_in_debug_or_display() {
        let s = SecretString::new("sk-live-99999");
        assert_eq!(format!("{s}"), "[REDACTED]");
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        assert_eq!(s.expose_for_storage(), "sk-live-99999");
    }

    #[test]
    fn rejects_traversal_control_query_and_double_encoding() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            validate_safe_path("../../etc/passwd", tmp.path())
                .unwrap_err()
                .code,
            "PATH_TRAVERSAL"
        );
        assert_eq!(
            validate_safe_path("bad\x07path", tmp.path())
                .unwrap_err()
                .code,
            "CONTROL_CHAR_REJECTED"
        );
        assert_eq!(
            validate_safe_path("file.json?x=1", tmp.path())
                .unwrap_err()
                .code,
            "QUERY_SMUGGLING"
        );
        assert_eq!(
            validate_safe_path("dir/%2e%2e/secret", tmp.path())
                .unwrap_err()
                .code,
            "DOUBLE_ENCODING_DETECTED"
        );
    }

    #[test]
    fn accepts_unicode_relative_paths() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ok = validate_safe_path("İstanbul/straße-🚀.json", tmp.path()).expect("valid");
        assert_eq!(ok.normalized, "İstanbul/straße-🚀.json");
        assert!(ok.valid && ok.within_root);
    }
}
