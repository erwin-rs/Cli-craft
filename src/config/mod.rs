use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::core::error::AppError;
use crate::core::security::{display_value_for_key, validate_identifier};
use crate::core::storage::{
    XdgPaths, atomic_write_bytes, lookup_idempotency, read_json_map, record_idempotency,
};

pub const CONFIG_LIST_ALLOWED_FIELDS: &[&str] = &["key", "value", "redacted"];

/// Return resolved XDG Base Directory v0.8 paths as JSON strings with zero disk writes.
#[must_use]
pub fn cmd_path() -> Value {
    let paths = XdgPaths::resolve();
    path_value(&paths)
}

/// Read `$XDG_CONFIG_HOME/cli-forge/config.json`, sort keys deterministically,
/// redact secret-named keys, and optionally filter by case-insensitive substring on `key`.
pub fn cmd_list(search: Option<&str>) -> Result<Vec<Value>, AppError> {
    let paths = XdgPaths::resolve();
    list_with_paths(&paths, search)
}

/// Read a single configuration key with identifier validation and automatic secret redaction.
pub fn cmd_get(key: &str) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    get_with_paths(&paths, key)
}

/// Set a configuration key via CLI flags and/or JSON payload (`--stdin` or `--json-input`),
/// with conflict rejection, secret redaction, `--dry-run`, atomic `0600` persistence,
/// and `--idempotency-key` replay support.
pub fn cmd_set(
    flag_key: Option<&str>,
    flag_value: Option<&str>,
    stdin_json: Option<&str>,
    inline_json: Option<&str>,
    dry_run: bool,
    idempotency_key: Option<&str>,
) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    set_with_paths(
        &paths,
        flag_key,
        flag_value,
        stdin_json,
        inline_json,
        dry_run,
        idempotency_key,
    )
}

fn path_value(paths: &XdgPaths) -> Value {
    json!({
        "config_dir": paths.config_dir.to_string_lossy(),
        "data_dir": paths.data_dir.to_string_lossy(),
        "state_dir": paths.state_dir.to_string_lossy(),
        "cache_dir": paths.cache_dir.to_string_lossy(),
        "runtime_dir": paths.runtime_dir.to_string_lossy(),
    })
}

fn list_with_paths(paths: &XdgPaths, search: Option<&str>) -> Result<Vec<Value>, AppError> {
    let map = read_json_map(&paths.config_file())?;
    let needle = search.map(str::to_ascii_lowercase);

    let sorted: BTreeMap<String, Value> = map.into_iter().collect();
    let mut items = Vec::with_capacity(sorted.len());

    for (key, raw_val) in sorted {
        if let Some(ref q) = needle
            && !key.to_ascii_lowercase().contains(q)
        {
            continue;
        }
        let raw_str = json_value_to_string(&raw_val);
        let (display_val, redacted) = display_value_for_key(&key, &raw_str);
        items.push(json!({
            "key": key,
            "value": display_val,
            "redacted": redacted,
        }));
    }

    Ok(items)
}

fn get_with_paths(paths: &XdgPaths, key: &str) -> Result<Value, AppError> {
    validate_identifier(key, "config key")?;
    let map = read_json_map(&paths.config_file())?;

    let Some(raw_val) = map.get(key) else {
        return Err(AppError::not_found(
            "CONFIG_KEY_NOT_FOUND",
            format!("Config key '{key}' not found"),
            "Run 'cli-forge config list --json' to inspect configured keys.",
        )
        .with_details(json!({ "key": key }))
        .with_next_actions(vec!["cli-forge config list --json".to_string()]));
    };

    let raw_str = json_value_to_string(raw_val);
    let (display_val, redacted) = display_value_for_key(key, &raw_str);
    Ok(json!({
        "key": key,
        "value": display_val,
        "redacted": redacted,
    }))
}

fn set_with_paths(
    paths: &XdgPaths,
    flag_key: Option<&str>,
    flag_value: Option<&str>,
    stdin_json: Option<&str>,
    inline_json: Option<&str>,
    dry_run: bool,
    idempotency_key: Option<&str>,
) -> Result<Value, AppError> {
    if stdin_json.is_some() && inline_json.is_some() {
        return Err(AppError::usage(
            "INPUT_CONFLICT",
            "Cannot supply both --stdin and --json-input simultaneously",
            "Pass JSON parameters via either --stdin or --json-input, not both.",
        )
        .with_details(json!({ "sources": ["stdin", "json_input"] }))
        .with_next_actions(vec!["cli-forge schema config.set --json".to_string()]));
    }

    let (json_source, json_raw) = match (stdin_json, inline_json) {
        (Some(raw), None) => ("--stdin", Some(raw)),
        (None, Some(raw)) => ("--json-input", Some(raw)),
        _ => ("--stdin", None),
    };

    let (json_key, json_value) = if let Some(raw) = json_raw {
        parse_config_json_payload(raw, json_source)?
    } else {
        (None, None)
    };

    if let (Some(fk), Some(jk)) = (flag_key, json_key.as_deref())
        && fk != jk
    {
        return Err(input_conflict_error("key", json_source));
    }

    if let (Some(fv), Some(jv)) = (flag_value, json_value.as_deref())
        && fv != jv
    {
        return Err(input_conflict_error("value", json_source));
    }

    let key = flag_key
        .map(ToString::to_string)
        .or(json_key)
        .ok_or_else(|| {
            AppError::usage(
                "MISSING_REQUIRED_ARGUMENT",
                "Missing required argument: --key",
                "Pass --key <KEY> --value <VALUE> or supply {\"key\":\"...\",\"value\":\"...\"} via --stdin or --json-input.",
            )
            .with_details(json!({ "missing": "key" }))
            .with_next_actions(vec!["cli-forge schema config.set --json".to_string()])
        })?;

    let value = flag_value
        .map(ToString::to_string)
        .or(json_value)
        .ok_or_else(|| {
            AppError::usage(
                "MISSING_REQUIRED_ARGUMENT",
                "Missing required argument: --value",
                "Pass --key <KEY> --value <VALUE> or supply {\"key\":\"...\",\"value\":\"...\"} via --stdin or --json-input.",
            )
            .with_details(json!({ "missing": "value" }))
            .with_next_actions(vec!["cli-forge schema config.set --json".to_string()])
        })?;

    validate_identifier(&key, "config key")?;
    if let Some(ikey) = idempotency_key {
        validate_identifier(ikey, "idempotency key")?;
    }

    let (display_val, redacted) = display_value_for_key(&key, &value);

    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "changed": true,
            "planned_actions": [
                {
                    "op": "config.set",
                    "key": key,
                    "value": display_val,
                    "redacted": redacted,
                }
            ],
        }));
    }

    if let Some(ikey) = idempotency_key
        && let Some(mut cached) = lookup_idempotency(paths, ikey)?
    {
        if let Value::Object(ref mut obj) = cached {
            obj.insert("replayed".to_string(), Value::Bool(true));
        }
        return Ok(cached);
    }

    let file = paths.config_file();
    let map = read_json_map(&file)?;
    let mut sorted: BTreeMap<String, Value> = map.into_iter().collect();
    sorted.insert(key.clone(), Value::String(value));

    let ordered_map: Map<String, Value> = sorted.into_iter().collect();
    let bytes = serde_json::to_vec_pretty(&Value::Object(ordered_map)).map_err(|e| {
        AppError::operational(
            "SERIALIZE_FAILED",
            format!("Failed to serialize configuration store: {e}"),
            "Retry the command.",
        )
    })?;

    atomic_write_bytes(&file, &bytes, true)?;

    let response = json!({
        "ok": true,
        "key": key,
        "value": display_val,
        "redacted": redacted,
        "replayed": false,
    });

    if let Some(ikey) = idempotency_key {
        record_idempotency(paths, ikey, &response)?;
    }

    Ok(response)
}

fn parse_config_json_payload(
    raw: &str,
    source_label: &str,
) -> Result<(Option<String>, Option<String>), AppError> {
    let parsed: Value = serde_json::from_str(raw).map_err(|e| {
        AppError::validation(
            "INVALID_JSON_INPUT",
            format!("Invalid JSON payload from {source_label}: {e}"),
            "Pass a valid JSON object of the form {\"key\":\"...\",\"value\":\"...\"}.",
        )
        .with_details(json!({ "source": source_label }))
        .with_next_actions(vec!["cli-forge schema config.set --json".to_string()])
    })?;

    let Value::Object(obj) = parsed else {
        return Err(AppError::validation(
            "INVALID_JSON_INPUT",
            format!("JSON payload from {source_label} must be a JSON object"),
            "Pass a valid JSON object of the form {\"key\":\"...\",\"value\":\"...\"}.",
        )
        .with_details(json!({ "source": source_label }))
        .with_next_actions(vec!["cli-forge schema config.set --json".to_string()]));
    };

    let key = match obj.get("key") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err(AppError::validation(
                "INVALID_JSON_INPUT",
                "Field 'key' in JSON payload must be a string",
                "Provide \"key\" as a JSON string.",
            )
            .with_details(json!({ "field": "key", "source": source_label }))
            .with_next_actions(vec!["cli-forge schema config.set --json".to_string()]));
        }
        None => None,
    };

    let value = match obj.get("value") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err(AppError::validation(
                "INVALID_JSON_INPUT",
                "Field 'value' in JSON payload must be a string",
                "Provide \"value\" as a JSON string.",
            )
            .with_details(json!({ "field": "value", "source": source_label }))
            .with_next_actions(vec!["cli-forge schema config.set --json".to_string()]));
        }
        None => None,
    };

    Ok((key, value))
}

fn input_conflict_error(field: &str, source_label: &str) -> AppError {
    AppError::usage(
        "INPUT_CONFLICT",
        format!("Conflicting values for '{field}' supplied via both CLI flag and {source_label} JSON"),
        format!(
            "Pass parameters via either CLI flags or {source_label} JSON without conflicting values."
        ),
    )
    .with_details(json!({ "field": field }))
    .with_next_actions(vec!["cli-forge schema config.set --json".to_string()])
}

fn json_value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::error::ExitCode;

    fn test_paths(base: &std::path::Path) -> XdgPaths {
        XdgPaths {
            config_dir: base.join("config").join("cli-forge"),
            data_dir: base.join("data").join("cli-forge"),
            state_dir: base.join("state").join("cli-forge"),
            cache_dir: base.join("cache").join("cli-forge"),
            runtime_dir: base.join("runtime").join("cli-forge"),
        }
    }

    #[test]
    fn dry_run_secret_matches_approved_case_17_byte_for_byte_without_disk_writes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let stdin = r#"{"key":"api_token","value":"sk-live-SUPERSECRET-999"}"#;
        let expected = r#"{"dry_run":true,"changed":true,"planned_actions":[{"op":"config.set","key":"api_token","value":"[REDACTED]","redacted":true}]}"#;

        let res =
            set_with_paths(&paths, None, None, Some(stdin), None, true, None).expect("dry run ok");
        let rendered = serde_json::to_string(&res).expect("valid json");
        assert_eq!(rendered, expected);
        assert!(!paths.config_dir.exists());
        assert!(!paths.state_dir.exists());
    }

    #[test]
    fn input_conflict_matches_approved_case_18_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let stdin = r#"{"key":"theme","value":"light"}"#;
        let expected = r#"{"ok":false,"error":{"type":"urn:cli-forge:error:usage","code":"INPUT_CONFLICT","category":"usage","message":"Conflicting values for 'value' supplied via both CLI flag and --stdin JSON","retryable":false,"retry_after_ms":null,"details":{"field":"value"},"recovery_hint":"Pass parameters via either CLI flags or --stdin JSON without conflicting values.","next_actions":["cli-forge schema config.set --json"]}}"#;

        let err = set_with_paths(
            &paths,
            Some("theme"),
            Some("dark"),
            Some(stdin),
            None,
            false,
            None,
        )
        .expect_err("must reject conflicting value");
        assert_eq!(err.exit_code, ExitCode::Usage);
        assert_eq!(err.render_json(), expected);
    }

    #[test]
    fn key_conflict_reports_key_field() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let stdin = r#"{"key":"other","value":"dark"}"#;

        let err = set_with_paths(
            &paths,
            Some("theme"),
            Some("dark"),
            Some(stdin),
            None,
            false,
            None,
        )
        .expect_err("must reject conflicting key");
        assert_eq!(err.exit_code, ExitCode::Usage);
        assert_eq!(err.code, "INPUT_CONFLICT");
        assert_eq!(err.details["field"], "key");
    }

    #[test]
    fn set_get_list_redacts_secrets_and_sorts_deterministically() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());

        let r1 = set_with_paths(&paths, Some("theme"), Some("dark"), None, None, false, None)
            .expect("set theme");
        assert_eq!(r1["ok"], true);
        assert_eq!(r1["value"], "dark");
        assert_eq!(r1["redacted"], false);
        assert_eq!(r1["replayed"], false);

        let r2 = set_with_paths(
            &paths,
            None,
            None,
            None,
            Some(r#"{"key":"api_secret","value":"top-secret-42"}"#),
            false,
            None,
        )
        .expect("set secret");
        assert_eq!(r2["value"], "[REDACTED]");
        assert_eq!(r2["redacted"], true);

        let got = get_with_paths(&paths, "api_secret").expect("get secret");
        assert_eq!(got["value"], "[REDACTED]");
        assert_eq!(got["redacted"], true);

        let listed = list_with_paths(&paths, None).expect("list all");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0]["key"], "api_secret");
        assert_eq!(listed[0]["value"], "[REDACTED]");
        assert_eq!(listed[1]["key"], "theme");
        assert_eq!(listed[1]["value"], "dark");

        let filtered = list_with_paths(&paths, Some("THEM")).expect("search list");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0]["key"], "theme");
    }

    #[test]
    fn idempotency_key_replays_cached_response() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());

        let first = set_with_paths(
            &paths,
            Some("endpoint"),
            Some("https://example.invalid"),
            None,
            None,
            false,
            Some("req-001"),
        )
        .expect("first set");
        assert_eq!(first["replayed"], false);

        let second = set_with_paths(
            &paths,
            Some("endpoint"),
            Some("https://changed.invalid"),
            None,
            None,
            false,
            Some("req-001"),
        )
        .expect("replayed set");
        assert_eq!(second["replayed"], true);
        assert_eq!(second["value"], "https://example.invalid");

        // Underlying config still holds the original value because the mutation was deduplicated.
        let stored = get_with_paths(&paths, "endpoint").expect("stored value");
        assert_eq!(stored["value"], "https://example.invalid");
    }

    #[test]
    fn get_missing_key_returns_not_found() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let err = get_with_paths(&paths, "missing_key").expect_err("missing key");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        assert_eq!(err.code, "CONFIG_KEY_NOT_FOUND");
    }

    #[test]
    fn invalid_json_payload_returns_validation_error() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let err = set_with_paths(&paths, None, None, Some("{broken"), None, false, None)
            .expect_err("broken json");
        assert_eq!(err.exit_code, ExitCode::Validation);
        assert_eq!(err.code, "INVALID_JSON_INPUT");
    }

    #[test]
    fn path_value_returns_all_xdg_fields_without_creating_dirs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = test_paths(tmp.path());
        let v = path_value(&paths);
        assert!(v["config_dir"].is_string());
        assert!(v["data_dir"].is_string());
        assert!(v["state_dir"].is_string());
        assert!(v["cache_dir"].is_string());
        assert!(v["runtime_dir"].is_string());
        assert!(!paths.config_dir.exists());
    }
}
