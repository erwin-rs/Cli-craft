use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::core::error::{AppError, ExitCode};
use crate::core::security::{
    REDACTED, SecretString, is_secret_key, validate_identifier, validate_safe_path,
};

pub const OPENAPI_INSPECT_ALLOWED_FIELDS: &[&str] = &[
    "id",
    "method",
    "path",
    "summary",
    "read_only",
    "destructive",
    "tags",
];

const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options"];
const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_ERROR_BODY_SNIPPET: usize = 512;

/// Request descriptor for invoking an operation defined in an OpenAPI 3.0/3.1 JSON spec.
#[derive(Debug, Clone)]
pub struct OpenApiCallRequest {
    pub spec_path: String,
    pub operation: String,
    pub params: Value,
    pub base_url: Option<String>,
    pub auth_env: Option<String>,
    pub dry_run: bool,
    pub confirmed: bool,
    pub allow_insecure_http: bool,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
struct ParameterDef {
    name: String,
    location: String,
    required: bool,
}

#[derive(Debug, Clone)]
struct OperationDef {
    id: String,
    method: String,
    path: String,
    summary: String,
    read_only: bool,
    destructive: bool,
    tags: Vec<String>,
    parameters: Vec<ParameterDef>,
}

struct LoadedSpec {
    normalized_path: String,
    default_base_url: Option<String>,
    operations: Vec<OperationDef>,
}

/// Parse an OpenAPI 3.0/3.1 JSON specification into Agent-First operation descriptors,
/// optionally filtered by tag and case-insensitive search substring.
pub fn cmd_inspect(
    spec_path: &str,
    search: Option<&str>,
    tag: Option<&str>,
    root: &Path,
) -> Result<Vec<Value>, AppError> {
    let loaded = load_openapi_spec(spec_path, root, "cli-craft schema openapi.inspect --json")?;
    let needle = search.map(str::to_ascii_lowercase);
    let mut items = Vec::with_capacity(loaded.operations.len());

    for op in loaded.operations {
        if let Some(target_tag) = tag
            && !op.tags.iter().any(|t| t.eq_ignore_ascii_case(target_tag))
        {
            continue;
        }
        if let Some(ref q) = needle {
            let matches_text = op.id.to_ascii_lowercase().contains(q)
                || op.method.to_ascii_lowercase().contains(q)
                || op.path.to_ascii_lowercase().contains(q)
                || op.summary.to_ascii_lowercase().contains(q)
                || op.tags.iter().any(|t| t.to_ascii_lowercase().contains(q));
            if !matches_text {
                continue;
            }
        }
        items.push(json!({
            "id": op.id,
            "method": op.method,
            "path": op.path,
            "summary": op.summary,
            "read_only": op.read_only,
            "destructive": op.destructive,
            "tags": op.tags,
        }));
    }

    Ok(items)
}

/// Validate parameters, resolve auth/URL, and either emit a `--dry-run` plan
/// or execute a real HTTP request via `ureq`.
pub fn cmd_call(req: &OpenApiCallRequest, root: &Path) -> Result<Value, AppError> {
    call_with_env(req, root, |name| env::var(name).ok())
}

fn call_with_env<F>(req: &OpenApiCallRequest, root: &Path, env_lookup: F) -> Result<Value, AppError>
where
    F: Fn(&str) -> Option<String>,
{
    let schema_cmd = "cli-craft schema openapi.call --json";
    let loaded = load_openapi_spec(&req.spec_path, root, schema_cmd)?;

    let Some(op) = loaded
        .operations
        .iter()
        .find(|candidate| candidate.id == req.operation)
    else {
        let inspect_cmd = format!(
            "cli-craft openapi inspect --spec {} --json",
            loaded.normalized_path
        );
        return Err(AppError::not_found(
            "OPERATION_NOT_FOUND",
            format!(
                "OpenAPI operation '{}' not found in '{}'",
                req.operation, loaded.normalized_path
            ),
            format!("Run '{inspect_cmd}' to list available operations."),
        )
        .with_details(json!({
            "operation": req.operation,
            "spec": loaded.normalized_path,
        }))
        .with_next_actions(vec![inspect_cmd]));
    };

    let base_url = resolve_base_url(
        req.base_url.as_deref(),
        loaded.default_base_url.as_deref(),
        schema_cmd,
    )?;

    let params_map = match &req.params {
        Value::Object(map) => map,
        Value::Null => {
            static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
            EMPTY.get_or_init(Map::new)
        }
        _ => {
            return Err(AppError::validation(
                "INVALID_PARAMS",
                "OpenAPI call parameters must be a JSON object",
                "Pass --params as a valid JSON object (e.g. '{\"id\":\"pet-42\"}').",
            )
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    };

    // Collect all path parameters (declared in:path plus any {placeholder} in the URL template).
    let mut path_param_names: Vec<String> = Vec::new();
    let mut seen_path_params: HashSet<String> = HashSet::new();
    for p in &op.parameters {
        if p.location == "path" && seen_path_params.insert(p.name.clone()) {
            path_param_names.push(p.name.clone());
        }
    }
    for placeholder in extract_template_placeholders(&op.path) {
        if seen_path_params.insert(placeholder.clone()) {
            path_param_names.push(placeholder);
        }
    }

    let mut path_values: Map<String, Value> = Map::new();
    for pname in &path_param_names {
        let raw_val = match params_map.get(pname) {
            Some(v) if !v.is_null() => v,
            _ => {
                return Err(AppError::validation(
                    "MISSING_REQUIRED_PARAM",
                    format!("Missing required path parameter '{pname}'"),
                    format!("Supply '{pname}' inside --params JSON."),
                )
                .with_details(json!({
                    "operation": op.id,
                    "param": pname,
                    "in": "path",
                }))
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
        };
        let val_str = scalar_param_to_string(raw_val, pname, schema_cmd)?;
        validate_path_param(&val_str, pname)?;
        path_values.insert(pname.clone(), Value::String(val_str));
    }

    let rendered_path = substitute_path_template(&op.path, &path_values);
    let trimmed_base = base_url.trim_end_matches('/');
    let full_url = if rendered_path.starts_with('/') {
        format!("{trimmed_base}{rendered_path}")
    } else {
        format!("{trimmed_base}/{rendered_path}")
    };

    // Collect query and header parameters declared by the operation.
    let mut query_map: Map<String, Value> = Map::new();
    let mut query_pairs: Vec<(String, String)> = Vec::new();
    let mut display_headers: Map<String, Value> = Map::new();
    let mut wire_headers: Vec<(String, SecretString)> = Vec::new();

    for p in &op.parameters {
        if p.location == "query" {
            match params_map.get(&p.name) {
                Some(v) if !v.is_null() => {
                    let s = scalar_param_to_string(v, &p.name, schema_cmd)?;
                    validate_no_control_chars(&s, &format!("query parameter '{}'", p.name))
                        .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;
                    query_map.insert(p.name.clone(), Value::String(s.clone()));
                    query_pairs.push((p.name.clone(), s));
                }
                _ if p.required => {
                    return Err(AppError::validation(
                        "MISSING_REQUIRED_PARAM",
                        format!("Missing required query parameter '{}'", p.name),
                        format!("Supply '{}' inside --params JSON.", p.name),
                    )
                    .with_details(json!({
                        "operation": op.id,
                        "param": p.name,
                        "in": "query",
                    }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                _ => {}
            }
        } else if p.location == "header" {
            match params_map.get(&p.name) {
                Some(v) if !v.is_null() => {
                    let s = scalar_param_to_string(v, &p.name, schema_cmd)?;
                    validate_no_control_chars(&s, &format!("header parameter '{}'", p.name))
                        .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;
                    let display_val = if is_secret_key(&p.name) {
                        REDACTED.to_string()
                    } else {
                        s.clone()
                    };
                    display_headers.insert(p.name.clone(), Value::String(display_val));
                    wire_headers.push((p.name.clone(), SecretString::new(s)));
                }
                _ if p.required => {
                    return Err(AppError::validation(
                        "MISSING_REQUIRED_PARAM",
                        format!("Missing required header parameter '{}'", p.name),
                        format!("Supply '{}' inside --params JSON.", p.name),
                    )
                    .with_details(json!({
                        "operation": op.id,
                        "param": p.name,
                        "in": "header",
                    }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                _ => {}
            }
        }
    }

    // Resolve optional bearer authentication from environment variable (never print raw token).
    if let Some(ref env_name) = req.auth_env {
        validate_identifier(env_name, "auth env variable")
            .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;
        let token = env_lookup(env_name)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                AppError::new(
                    ExitCode::Auth,
                    "MISSING_AUTH_ENV",
                    format!("Environment variable '{env_name}' is not set or empty"),
                    format!("Export {env_name} in the environment before calling this operation."),
                )
                .with_details(json!({ "auth_env": env_name }))
                .with_next_actions(vec![schema_cmd.to_string()])
            })?;
        validate_no_control_chars(&token, &format!("auth token from '{env_name}'"))
            .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;
        let secret = SecretString::new(format!("Bearer {token}"));
        display_headers.insert(
            "Authorization".to_string(),
            Value::String(format!("Bearer {REDACTED}")),
        );
        wire_headers.push(("Authorization".to_string(), secret));
    }

    let body_val = params_map.get("body").cloned().unwrap_or(Value::Null);

    if req.dry_run {
        return Ok(json!({
            "dry_run": true,
            "operation": op.id,
            "method": op.method,
            "url": full_url,
            "headers": Value::Object(display_headers),
            "query": Value::Object(query_map),
            "body": body_val,
            "destructive": op.destructive,
            "planned_actions": [
                {
                    "op": "http.request",
                    "method": op.method,
                    "url": full_url,
                }
            ],
        }));
    }

    if !op.read_only && !req.confirmed {
        return Err(AppError::validation(
            "CONFIRMATION_REQUIRED",
            format!("'{}' sends {} and may change data", op.id, op.method),
            "Preview it with --dry-run. Add --yes only when the user authorized this exact action.",
        )
        .with_details(json!({ "operation": op.id, "method": op.method }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }
    let carries_secret = req.auth_env.is_some()
        || op
            .parameters
            .iter()
            .any(|p| p.location == "header" && is_secret_key(&p.name));
    if carries_secret
        && full_url.starts_with("http://")
        && !is_loopback_url(&full_url)
        && !req.allow_insecure_http
    {
        return Err(AppError::validation(
            "INSECURE_AUTH_URL",
            "Refusing to send credentials over cleartext http:// to another machine",
            "Use https://, or pass --allow-insecure-http for a trusted private network.",
        )
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    execute_http_request(
        op,
        &full_url,
        &wire_headers,
        &query_pairs,
        &body_val,
        req.timeout_ms,
        schema_cmd,
    )
}

fn is_loopback_url(url: &str) -> bool {
    let host = url
        .split_once("://")
        .map_or("", |(_, rest)| rest.split(['/', '?']).next().unwrap_or(""));
    host.starts_with("[::1]") || matches!(host.split(':').next(), Some("localhost" | "127.0.0.1"))
}

fn load_openapi_spec(
    spec_path: &str,
    root: &Path,
    schema_cmd: &str,
) -> Result<LoadedSpec, AppError> {
    let validated = validate_safe_path(spec_path, root)?;

    let raw = match fs::read_to_string(&validated.resolved) {
        Ok(content) => content,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(AppError::not_found(
                "SPEC_NOT_FOUND",
                format!("OpenAPI spec '{}' not found", validated.normalized),
                "Verify the --spec file exists inside the workspace root.",
            )
            .with_details(json!({ "spec": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
        Err(e) => {
            return Err(AppError::operational(
                "SPEC_READ_FAILED",
                format!(
                    "Failed to read OpenAPI spec '{}': {e}",
                    validated.normalized
                ),
                "Check file permissions and retry.",
            )
            .with_details(json!({ "spec": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    };

    let is_yaml = matches!(
        validated
            .resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("yaml" | "yml")
    );
    let doc: Value = if is_yaml {
        crate::generate::yaml::parse(raw.as_bytes()).map_err(|e| {
            AppError::validation(
                "INVALID_OPENAPI_SPEC",
                format!(
                    "Failed to parse OpenAPI YAML spec '{}': {e:#}",
                    validated.normalized
                ),
                "Provide a valid OpenAPI 3.0 or 3.1 JSON or YAML document.",
            )
            .with_details(json!({ "spec": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()])
        })?
    } else {
        serde_json::from_str(&raw).map_err(|e| {
            AppError::validation(
                "INVALID_OPENAPI_SPEC",
                format!(
                    "Failed to parse OpenAPI JSON spec '{}': {e}",
                    validated.normalized
                ),
                "Provide a valid OpenAPI 3.0 or 3.1 JSON or YAML document.",
            )
            .with_details(json!({ "spec": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()])
        })?
    };

    let Some(root_obj) = doc.as_object() else {
        return Err(AppError::validation(
            "INVALID_OPENAPI_SPEC",
            format!(
                "OpenAPI spec '{}' root must be a JSON object",
                validated.normalized
            ),
            "Provide a valid OpenAPI 3.0 or 3.1 JSON document.",
        )
        .with_details(json!({ "spec": validated.normalized }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    };

    if let Some(version_val) = root_obj.get("openapi") {
        let valid_version = version_val
            .as_str()
            .is_some_and(|v| v.starts_with("3.0") || v.starts_with("3.1"));
        if !valid_version {
            return Err(AppError::validation(
                "INVALID_OPENAPI_SPEC",
                format!(
                    "OpenAPI spec '{}' has unsupported 'openapi' version (expected 3.0.x or 3.1.x)",
                    validated.normalized
                ),
                "Provide an OpenAPI 3.0 or 3.1 JSON specification.",
            )
            .with_details(json!({ "spec": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    }

    let Some(paths_obj) = root_obj.get("paths").and_then(Value::as_object) else {
        return Err(AppError::validation(
            "INVALID_OPENAPI_SPEC",
            format!(
                "OpenAPI spec '{}' is missing a valid 'paths' object",
                validated.normalized
            ),
            "Ensure the OpenAPI document defines a top-level 'paths' object.",
        )
        .with_details(json!({ "spec": validated.normalized }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    };

    let default_base_url = root_obj
        .get("servers")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
        .and_then(|s| s.get("url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let mut operations = Vec::new();
    for (path_template, path_item_val) in paths_obj {
        let Some(path_item) = resolve_local_ref(&doc, path_item_val).and_then(Value::as_object)
        else {
            continue;
        };
        let path_level_params = parse_parameters(&doc, path_item.get("parameters"));

        for &method_lower in HTTP_METHODS {
            let Some(op_obj) = path_item.get(method_lower).and_then(Value::as_object) else {
                continue;
            };
            let method_upper = method_lower.to_ascii_uppercase();
            let id = op_obj
                .get("operationId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| fallback_operation_id(method_lower, path_template));
            let summary = op_obj
                .get("summary")
                .and_then(Value::as_str)
                .or_else(|| op_obj.get("description").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let read_only = matches!(method_upper.as_str(), "GET" | "HEAD" | "OPTIONS");
            let destructive = method_upper == "DELETE";
            let tags: Vec<String> = op_obj
                .get("tags")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();

            let op_level_params = parse_parameters(&doc, op_obj.get("parameters"));
            let parameters = merge_parameters(&path_level_params, &op_level_params);

            operations.push(OperationDef {
                id,
                method: method_upper,
                path: path_template.clone(),
                summary,
                read_only,
                destructive,
                tags,
                parameters,
            });
        }
    }

    Ok(LoadedSpec {
        normalized_path: validated.normalized,
        default_base_url,
        operations,
    })
}

fn resolve_local_ref<'a>(root: &'a Value, node: &'a Value) -> Option<&'a Value> {
    let mut current = node;
    for _ in 0..16 {
        let Some(ptr) = current.get("$ref").and_then(Value::as_str) else {
            return Some(current);
        };
        let rest = ptr.strip_prefix("#/")?;
        current = root.pointer(&format!("/{rest}"))?;
    }
    None
}

fn parse_parameters(root: &Value, raw: Option<&Value>) -> Vec<ParameterDef> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = resolve_local_ref(root, item).and_then(Value::as_object) else {
            continue;
        };
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(location) = obj.get("in").and_then(Value::as_str) else {
            continue;
        };
        let required = obj
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(location == "path");
        out.push(ParameterDef {
            name: name.to_string(),
            location: location.to_ascii_lowercase(),
            required,
        });
    }
    out
}

fn merge_parameters(path_params: &[ParameterDef], op_params: &[ParameterDef]) -> Vec<ParameterDef> {
    let mut merged = path_params.to_vec();
    for op_p in op_params {
        if let Some(existing) = merged
            .iter_mut()
            .find(|p| p.name == op_p.name && p.location == op_p.location)
        {
            *existing = op_p.clone();
        } else {
            merged.push(op_p.clone());
        }
    }
    merged
}

fn fallback_operation_id(method_lower: &str, path_template: &str) -> String {
    let mut sanitized = String::with_capacity(path_template.len());
    let mut prev_underscore = true;
    for ch in path_template.chars() {
        if ch.is_ascii_alphanumeric() {
            sanitized.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore {
            sanitized.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        format!("{method_lower}_root")
    } else {
        format!("{method_lower}_{trimmed}")
    }
}

fn resolve_base_url(
    override_url: Option<&str>,
    spec_url: Option<&str>,
    schema_cmd: &str,
) -> Result<String, AppError> {
    let chosen = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| spec_url.map(str::trim).filter(|s| !s.is_empty()))
        .ok_or_else(|| {
            AppError::validation(
                "MISSING_BASE_URL",
                "No base URL provided and OpenAPI spec defines no servers[0].url",
                "Pass --base-url <URL> or define servers[0].url in the OpenAPI spec.",
            )
            .with_next_actions(vec![schema_cmd.to_string()])
        })?;

    validate_no_control_chars(chosen, "base URL")
        .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;

    if !(chosen.starts_with("http://") || chosen.starts_with("https://")) {
        return Err(AppError::validation(
            "INVALID_BASE_URL",
            format!("Base URL '{chosen}' must start with http:// or https://"),
            "Provide an http:// or https:// base URL.",
        )
        .with_details(json!({ "base_url": chosen }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    Ok(chosen.to_string())
}

fn validate_path_param(val: &str, pname: &str) -> Result<(), AppError> {
    let kind = format!("path parameter '{pname}'");
    let next = vec!["cli-craft schema openapi.call --json".to_string()];

    if val.trim().is_empty() {
        return Err(AppError::validation(
            "EMPTY_IDENTIFIER",
            format!("{kind} cannot be empty"),
            format!("Provide a non-empty {kind}."),
        )
        .with_details(json!({ "kind": kind }))
        .with_next_actions(next));
    }
    if val.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err(AppError::validation(
            "CONTROL_CHAR_REJECTED",
            format!("Control character (< 0x20) is forbidden in {kind}"),
            format!("Remove control characters from {kind}."),
        )
        .with_details(json!({ "kind": kind }))
        .with_next_actions(next));
    }
    // Check traversal '..' before '?'/'#' so compound injection payloads report PATH_TRAVERSAL.
    if val.contains("..") {
        return Err(AppError::validation(
            "PATH_TRAVERSAL",
            format!("Traversal sequence '..' is forbidden in {kind}"),
            format!("Provide a clean {kind} without '..'."),
        )
        .with_details(json!({ "kind": kind }))
        .with_next_actions(next));
    }
    if val.contains('?') || val.contains('#') {
        return Err(AppError::validation(
            "QUERY_SMUGGLING",
            format!("Embedded query/fragment character '?' or '#' is forbidden in {kind}"),
            format!("Remove '?' or '#' characters from {kind}."),
        )
        .with_details(json!({ "kind": kind }))
        .with_next_actions(next));
    }
    let lower = val.to_ascii_lowercase();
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
        .with_details(json!({ "kind": kind }))
        .with_next_actions(next));
    }
    if val.contains('/') || val.contains('\\') {
        return Err(AppError::validation(
            "PATH_SEGMENT_INJECTION",
            format!("Path separator '/' or '\\' is forbidden in {kind}"),
            format!("Provide a single path segment for {kind} without slashes."),
        )
        .with_details(json!({ "kind": kind }))
        .with_next_actions(next));
    }

    validate_identifier(val, &kind).map_err(|e| e.with_next_actions(next))
}

fn validate_no_control_chars(val: &str, kind: &str) -> Result<(), AppError> {
    if val.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err(AppError::validation(
            "CONTROL_CHAR_REJECTED",
            format!("Control character (< 0x20) is forbidden in {kind}"),
            format!("Remove control characters from {kind}."),
        )
        .with_details(json!({ "kind": kind })));
    }
    Ok(())
}

fn scalar_param_to_string(val: &Value, pname: &str, schema_cmd: &str) -> Result<String, AppError> {
    match val {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(AppError::validation(
            "INVALID_PARAM_VALUE",
            format!("Parameter '{pname}' must be a JSON string, number, or boolean"),
            format!("Pass a scalar value for parameter '{pname}'."),
        )
        .with_details(json!({ "param": pname }))
        .with_next_actions(vec![schema_cmd.to_string()])),
    }
}

fn extract_template_placeholders(template: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        let name = after_open[..close].trim();
        if !name.is_empty() {
            names.push(name.to_string());
        }
        rest = &after_open[close + 1..];
    }
    names
}

fn substitute_path_template(template: &str, values: &Map<String, Value>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push('{');
            out.push_str(after_open);
            return out;
        };
        let key = after_open[..close].trim();
        if let Some(Value::String(replacement)) = values.get(key) {
            out.push_str(&percent_encode_segment(replacement));
        } else {
            out.push('{');
            out.push_str(&after_open[..close]);
            out.push('}');
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    out
}

fn percent_encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            encoded.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    encoded
}

fn execute_http_request(
    op: &OperationDef,
    full_url: &str,
    wire_headers: &[(String, SecretString)],
    query_pairs: &[(String, String)],
    body_val: &Value,
    timeout_ms: u64,
    schema_cmd: &str,
) -> Result<Value, AppError> {
    let effective_timeout_ms = if timeout_ms == 0 {
        DEFAULT_TIMEOUT_MS
    } else {
        timeout_ms
    };

    let agent = crate::core::http::build_agent(Duration::from_millis(effective_timeout_ms), 0);

    let response_res = match op.method.as_str() {
        "GET" => send_without_body(agent.get(full_url), wire_headers, query_pairs),
        "HEAD" => send_without_body(agent.head(full_url), wire_headers, query_pairs),
        "OPTIONS" => send_without_body(agent.options(full_url), wire_headers, query_pairs),
        "DELETE" => {
            if body_val.is_null() {
                send_without_body(agent.delete(full_url), wire_headers, query_pairs)
            } else {
                send_with_body(
                    agent.delete(full_url).force_send_body(),
                    wire_headers,
                    query_pairs,
                    body_val,
                )
            }
        }
        "POST" => send_with_body(agent.post(full_url), wire_headers, query_pairs, body_val),
        "PUT" => send_with_body(agent.put(full_url), wire_headers, query_pairs, body_val),
        "PATCH" => send_with_body(agent.patch(full_url), wire_headers, query_pairs, body_val),
        other => {
            return Err(AppError::validation(
                "UNSUPPORTED_HTTP_METHOD",
                format!("Unsupported HTTP method '{other}'"),
                "Use GET, POST, PUT, PATCH, DELETE, HEAD, or OPTIONS.",
            )
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    };

    let mut response = response_res.map_err(|e| map_ureq_error(e, op, full_url, schema_cmd))?;
    let status = response.status().as_u16();
    let retry_after_ms = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|secs| secs.saturating_mul(1_000));

    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let raw_body = response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| map_ureq_error(e, op, full_url, schema_cmd))?;

    if status == 401 || status == 403 {
        return Err(AppError::new(
            ExitCode::Auth,
            "HTTP_AUTH_FAILED",
            format!(
                "HTTP {status} authentication/authorization error calling '{}'",
                op.id
            ),
            "Verify credentials provided via --auth-env and endpoint permissions.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
            "status": status,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    if status == 404 {
        return Err(AppError::not_found(
            "HTTP_NOT_FOUND",
            format!("HTTP 404 resource not found calling '{}'", op.id),
            "Verify path parameters and --base-url.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
            "status": status,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    if status == 429 || (500..=599).contains(&status) {
        let mut err = uncertain(
            op,
            "HTTP_TRANSIENT_ERROR",
            format!("HTTP {status} transient error calling '{}'", op.id),
            "Retry the request with backoff.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
            "status": status,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]);
        if op.read_only
            && let Some(ms) = retry_after_ms
        {
            err = err.with_retry_after_ms(ms);
        }
        return Err(err);
    }

    if (300..400).contains(&status) {
        return Err(AppError::operational(
            "HTTP_REDIRECT",
            format!(
                "HTTP {status} redirect was not followed calling '{}'",
                op.id
            ),
            "Pass the final API root with --base-url.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
            "status": status,
            "location": location,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    if status >= 400 {
        let mut scrubbed = raw_body.clone();
        for (_, secret) in wire_headers {
            let val = secret.expose_for_storage();
            if !val.is_empty() && scrubbed.contains(val) {
                scrubbed = scrubbed.replace(val, REDACTED);
            }
            if let Some(bare) = val.strip_prefix("Bearer ")
                && !bare.is_empty()
                && scrubbed.contains(bare)
            {
                scrubbed = scrubbed.replace(bare, REDACTED);
            }
        }
        let snippet = truncate_str(&scrubbed, MAX_ERROR_BODY_SNIPPET);
        return Err(AppError::operational(
            "HTTP_CLIENT_ERROR",
            format!("HTTP {status} error calling '{}'", op.id),
            "Inspect request parameters and server error details.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
            "status": status,
            "body_snippet": snippet,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    let parsed_body = if raw_body.is_empty() {
        Value::String(String::new())
    } else {
        serde_json::from_str::<Value>(&raw_body).unwrap_or(Value::String(raw_body))
    };

    Ok(json!({
        "ok": true,
        "status": status,
        "operation": op.id,
        "method": op.method,
        "url": full_url,
        "body": parsed_body,
    }))
}

/// A failed read can be repeated. A failed write may have happened, so it never is.
fn uncertain(op: &OperationDef, code: &str, message: String, hint: &str) -> AppError {
    if op.read_only {
        AppError::transient(code, message, hint)
    } else {
        AppError::transient(
            code,
            message,
            "The write may have been applied. Check its state before trying again.",
        )
        .without_retry()
    }
}

fn send_without_body(
    mut req: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    wire_headers: &[(String, SecretString)],
    query_pairs: &[(String, String)],
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    for (k, v) in wire_headers {
        req = req.header(k.as_str(), v.expose_for_storage());
    }
    for (k, v) in query_pairs {
        req = req.query(k.as_str(), v.as_str());
    }
    req.call()
}

fn send_with_body(
    mut req: ureq::RequestBuilder<ureq::typestate::WithBody>,
    wire_headers: &[(String, SecretString)],
    query_pairs: &[(String, String)],
    body_val: &Value,
) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    for (k, v) in wire_headers {
        req = req.header(k.as_str(), v.expose_for_storage());
    }
    for (k, v) in query_pairs {
        req = req.query(k.as_str(), v.as_str());
    }
    if body_val.is_null() {
        req.send_empty()
    } else {
        req.send_json(body_val)
    }
}

fn map_ureq_error(
    err: ureq::Error,
    op: &OperationDef,
    full_url: &str,
    schema_cmd: &str,
) -> AppError {
    match err {
        ureq::Error::Timeout(kind) => uncertain(
            op,
            "HTTP_TIMEOUT",
            format!("HTTP request for '{}' timed out ({kind:?})", op.id),
            "Retry the request or increase timeout.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]),
        ureq::Error::BadUri(msg) => AppError::validation(
            "INVALID_REQUEST_URL",
            format!("Invalid request URL for '{}': {msg}", op.id),
            "Verify --base-url and path parameters.",
        )
        .with_details(json!({
            "operation": op.id,
            "url": full_url,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]),
        other => uncertain(
            op,
            "HTTP_TRANSPORT_ERROR",
            format!("HTTP transport error calling '{}': {other}", op.id),
            "Check network connectivity and retry.",
        )
        .with_details(json!({
            "operation": op.id,
            "method": op.method,
            "url": full_url,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]),
    }
}

fn truncate_str(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;
    use crate::core::output::{OutputFormat, OutputOptions, render_paginated_list};

    const PETSTORE_JSON: &str = r#"{
  "openapi": "3.1.0",
  "info": {
    "title": "Petstore API",
    "version": "1.0.0"
  },
  "servers": [
    {
      "url": "https://api.example.com/v1"
    }
  ],
  "paths": {
    "/pets": {
      "get": {
        "operationId": "listPets",
        "summary": "List all pets",
        "tags": ["pets"],
        "parameters": [
          {
            "name": "limit",
            "in": "query",
            "required": false,
            "schema": { "type": "integer" }
          }
        ]
      },
      "post": {
        "operationId": "createPet",
        "summary": "Create a pet",
        "tags": ["pets"]
      }
    },
    "/pets/{id}": {
      "delete": {
        "operationId": "deletePet",
        "summary": "Delete a pet by id",
        "tags": ["pets"],
        "parameters": [
          {
            "name": "id",
            "in": "path",
            "required": true,
            "schema": { "type": "string" }
          }
        ]
      }
    }
  }
}"#;

    #[test]
    fn case_24_openapi_inspect_fields_matches_approved_stdout_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("petstore.json"), PETSTORE_JSON).expect("write spec");

        let items = cmd_inspect("petstore.json", None, None, tmp.path()).expect("inspect ok");
        let opts = OutputOptions {
            format: OutputFormat::Json,
            fields: Some(vec![
                "id".to_string(),
                "method".to_string(),
                "path".to_string(),
                "read_only".to_string(),
                "destructive".to_string(),
            ]),
            limit: 2,
            cursor: None,
            max_bytes: None,
            full: false,
            quiet: false,
            verbose: false,
        };
        let rendered = render_paginated_list(
            &items,
            OPENAPI_INSPECT_ALLOWED_FIELDS,
            "cli-craft schema openapi.inspect --json",
            &opts,
        )
        .expect("render ok");

        let expected = r#"{"items":[{"id":"listPets","method":"GET","path":"/pets","read_only":true,"destructive":false},{"id":"createPet","method":"POST","path":"/pets","read_only":false,"destructive":false}],"total":3,"has_more":true,"next_cursor":"offset:2"}"#;
        assert_eq!(rendered, expected);
    }

    #[test]
    fn case_25_openapi_call_dry_run_matches_approved_stdout_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("petstore.json"), PETSTORE_JSON).expect("write spec");

        let req = OpenApiCallRequest {
            spec_path: "petstore.json".to_string(),
            operation: "deletePet".to_string(),
            params: json!({ "id": "pet-42" }),
            base_url: None,
            auth_env: Some("PET_API_TOKEN".to_string()),
            dry_run: true,
            confirmed: true,
            allow_insecure_http: false,
            timeout_ms: 5_000,
        };

        let result = call_with_env(&req, tmp.path(), |name| {
            (name == "PET_API_TOKEN").then(|| "secret-xyz-999".to_string())
        })
        .expect("dry-run ok");

        let rendered = serde_json::to_string(&result).expect("serialize");
        let expected = r#"{"dry_run":true,"operation":"deletePet","method":"DELETE","url":"https://api.example.com/v1/pets/pet-42","headers":{"Authorization":"Bearer [REDACTED]"},"query":{},"body":null,"destructive":true,"planned_actions":[{"op":"http.request","method":"DELETE","url":"https://api.example.com/v1/pets/pet-42"}]}"#;
        assert_eq!(rendered, expected);
        assert!(!rendered.contains("secret-xyz-999"));
    }

    #[test]
    fn case_26_openapi_path_injection_matches_approved_stderr_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("petstore.json"), PETSTORE_JSON).expect("write spec");

        let req = OpenApiCallRequest {
            spec_path: "petstore.json".to_string(),
            operation: "deletePet".to_string(),
            params: json!({ "id": "../admin?drop=1" }),
            base_url: None,
            auth_env: None,
            dry_run: true,
            confirmed: true,
            allow_insecure_http: false,
            timeout_ms: 5_000,
        };

        let err = cmd_call(&req, tmp.path()).expect_err("must reject traversal");
        assert_eq!(err.exit_code, ExitCode::Validation);
        let expected = r#"{"ok":false,"error":{"type":"urn:cli-craft:error:validation","code":"PATH_TRAVERSAL","category":"validation","message":"Traversal sequence '..' is forbidden in path parameter 'id'","retryable":false,"retry_after_ms":null,"details":{"kind":"path parameter 'id'"},"recovery_hint":"Provide a clean path parameter 'id' without '..'.","next_actions":["cli-craft schema openapi.call --json"]}}"#;
        assert_eq!(err.render_json(), expected);
    }

    #[test]
    fn inspect_supports_search_tag_and_fallback_operation_id() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let spec = r#"{
            "openapi": "3.0.3",
            "paths": {
                "/v1/orders/{order_id}": {
                    "get": { "summary": "Fetch order", "tags": ["orders"] },
                    "delete": { "summary": "Cancel order", "tags": ["orders", "admin"] }
                }
            }
        }"#;
        fs::write(tmp.path().join("orders.json"), spec).expect("write spec");

        let all = cmd_inspect("orders.json", None, None, tmp.path()).expect("inspect");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["id"], "get_v1_orders_order_id");
        assert_eq!(all[0]["read_only"], true);
        assert_eq!(all[1]["id"], "delete_v1_orders_order_id");
        assert_eq!(all[1]["destructive"], true);

        let by_tag = cmd_inspect("orders.json", None, Some("admin"), tmp.path()).expect("tag");
        assert_eq!(by_tag.len(), 1);
        assert_eq!(by_tag[0]["method"], "DELETE");

        let by_search =
            cmd_inspect("orders.json", Some("FETCH"), None, tmp.path()).expect("search");
        assert_eq!(by_search.len(), 1);
        assert_eq!(by_search[0]["method"], "GET");
    }

    #[test]
    fn missing_spec_and_malformed_spec_return_semantic_exit_codes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = cmd_inspect("missing.json", None, None, tmp.path()).expect_err("missing");
        assert_eq!(missing.exit_code, ExitCode::NotFound);
        assert_eq!(missing.code, "SPEC_NOT_FOUND");

        fs::write(tmp.path().join("bad.json"), "{broken").expect("write");
        let malformed = cmd_inspect("bad.json", None, None, tmp.path()).expect_err("malformed");
        assert_eq!(malformed.exit_code, ExitCode::Validation);
        assert_eq!(malformed.code, "INVALID_OPENAPI_SPEC");

        fs::write(tmp.path().join("no_paths.json"), r#"{"openapi":"3.1.0"}"#).expect("write");
        let no_paths = cmd_inspect("no_paths.json", None, None, tmp.path()).expect_err("no paths");
        assert_eq!(no_paths.exit_code, ExitCode::Validation);
        assert_eq!(no_paths.code, "INVALID_OPENAPI_SPEC");
    }

    #[test]
    fn missing_auth_env_and_missing_operation_return_expected_exit_codes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("petstore.json"), PETSTORE_JSON).expect("write spec");

        let unknown_op = OpenApiCallRequest {
            spec_path: "petstore.json".to_string(),
            operation: "nonexistentOp".to_string(),
            params: json!({}),
            base_url: None,
            auth_env: None,
            dry_run: true,
            confirmed: true,
            allow_insecure_http: false,
            timeout_ms: 5_000,
        };
        let err = cmd_call(&unknown_op, tmp.path()).expect_err("unknown op");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        assert_eq!(err.code, "OPERATION_NOT_FOUND");

        let missing_auth = OpenApiCallRequest {
            spec_path: "petstore.json".to_string(),
            operation: "listPets".to_string(),
            params: json!({}),
            base_url: None,
            auth_env: Some("CLI_CRAFT_MISSING_ENV_FOR_TEST".to_string()),
            dry_run: true,
            confirmed: true,
            allow_insecure_http: false,
            timeout_ms: 5_000,
        };
        let err = call_with_env(&missing_auth, tmp.path(), |_| None).expect_err("missing auth");
        assert_eq!(err.exit_code, ExitCode::Auth);
        assert_eq!(err.code, "MISSING_AUTH_ENV");

        // Missing base_url when spec defines no servers
        fs::write(
            tmp.path().join("no_servers.json"),
            r#"{"openapi":"3.1.0","paths":{"/ping":{"get":{"operationId":"ping"}}}}"#,
        )
        .expect("write");
        let no_base = cmd_call(
            &OpenApiCallRequest {
                spec_path: "no_servers.json".to_string(),
                operation: "ping".to_string(),
                params: json!({}),
                base_url: None,
                auth_env: None,
                dry_run: true,
                confirmed: true,
                allow_insecure_http: false,
                timeout_ms: 5_000,
            },
            tmp.path(),
        )
        .expect_err("missing base url");
        assert_eq!(no_base.exit_code, ExitCode::Validation);
        assert_eq!(no_base.code, "MISSING_BASE_URL");

        // Additional path parameter injection vectors
        for (bad_id, expected_code) in [
            ("pet?admin=1", "QUERY_SMUGGLING"),
            ("%2e%2e", "DOUBLE_ENCODING_DETECTED"),
            ("pet/evil", "PATH_SEGMENT_INJECTION"),
            ("bad\x07id", "CONTROL_CHAR_REJECTED"),
        ] {
            let err = cmd_call(
                &OpenApiCallRequest {
                    spec_path: "petstore.json".to_string(),
                    operation: "deletePet".to_string(),
                    params: json!({ "id": bad_id }),
                    base_url: None,
                    auth_env: None,
                    dry_run: true,
                    confirmed: true,
                    allow_insecure_http: false,
                    timeout_ms: 5_000,
                },
                tmp.path(),
            )
            .expect_err("must reject injection");
            assert_eq!(err.exit_code, ExitCode::Validation);
            assert_eq!(err.code, expected_code);
        }
    }

    fn spawn_single_http_server(
        status_line: &'static str,
        extra_headers: &'static str,
        response_body: &'static str,
    ) -> (String, thread::JoinHandle<(String, Vec<String>, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader.read_line(&mut request_line).expect("read req line");

            let mut headers = Vec::new();
            let mut content_len: usize = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("read header");
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
                headers.push(trimmed.to_string());
            }

            let mut body_buf = vec![0u8; content_len];
            if content_len > 0 {
                reader.read_exact(&mut body_buf).expect("read body");
            }
            let req_body = String::from_utf8_lossy(&body_buf).into_owned();

            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            stream.write_all(resp.as_bytes()).expect("write response");
            stream.flush().expect("flush");
            (request_line.trim().to_string(), headers, req_body)
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn live_local_tcp_http_call_sends_auth_query_and_json_body() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("petstore.json"), PETSTORE_JSON).expect("write spec");

        // 1. Live POST with JSON body + real Authorization header (redacted from output).
        let (base_url, server) =
            spawn_single_http_server("201 Created", "", r#"{"id":"pet-99","name":"Milo"}"#);
        let req = OpenApiCallRequest {
            spec_path: "petstore.json".to_string(),
            operation: "createPet".to_string(),
            params: json!({ "body": { "name": "Milo" } }),
            base_url: Some(base_url.clone()),
            auth_env: Some("PET_API_TOKEN".to_string()),
            dry_run: false,
            confirmed: true,
            allow_insecure_http: false,
            timeout_ms: 5_000,
        };
        let res = call_with_env(&req, tmp.path(), |name| {
            (name == "PET_API_TOKEN").then(|| "live-secret-token-777".to_string())
        })
        .expect("live post ok");

        let (req_line, headers, req_body) = server.join().expect("server join");
        assert_eq!(req_line, "POST /pets HTTP/1.1");
        assert!(
            headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case("authorization: Bearer live-secret-token-777"))
        );
        let parsed_sent: Value = serde_json::from_str(&req_body).expect("json body sent");
        assert_eq!(parsed_sent["name"], "Milo");

        assert_eq!(res["ok"], true);
        assert_eq!(res["status"], 201);
        assert_eq!(res["operation"], "createPet");
        assert_eq!(res["method"], "POST");
        assert_eq!(res["url"], format!("{base_url}/pets"));
        assert_eq!(res["body"]["id"], "pet-99");
        assert!(!res.to_string().contains("live-secret-token-777"));

        // 2. Live GET with query parameter.
        let (base_url_get, server_get) =
            spawn_single_http_server("200 OK", "", r#"[{"id":"pet-1"}]"#);
        let req_get = OpenApiCallRequest {
            spec_path: "petstore.json".to_string(),
            operation: "listPets".to_string(),
            params: json!({ "limit": 5 }),
            base_url: Some(base_url_get),
            auth_env: None,
            dry_run: false,
            confirmed: true,
            allow_insecure_http: false,
            timeout_ms: 5_000,
        };
        let res_get = cmd_call(&req_get, tmp.path()).expect("live get ok");
        let (req_line_get, _, _) = server_get.join().expect("server get join");
        assert_eq!(req_line_get, "GET /pets?limit=5 HTTP/1.1");
        assert_eq!(res_get["status"], 200);
        assert_eq!(res_get["body"][0]["id"], "pet-1");
    }

    #[test]
    fn live_http_error_statuses_map_to_semantic_exit_codes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("petstore.json"), PETSTORE_JSON).expect("write spec");

        // 401 -> ExitCode::Auth (4)
        let (url_401, s401) =
            spawn_single_http_server("401 Unauthorized", "", r#"{"error":"denied"}"#);
        let err_401 = cmd_call(
            &OpenApiCallRequest {
                spec_path: "petstore.json".to_string(),
                operation: "listPets".to_string(),
                params: json!({}),
                base_url: Some(url_401),
                auth_env: None,
                dry_run: false,
                confirmed: true,
                allow_insecure_http: false,
                timeout_ms: 5_000,
            },
            tmp.path(),
        )
        .expect_err("401 error");
        let _ = s401.join();
        assert_eq!(err_401.exit_code, ExitCode::Auth);
        assert_eq!(err_401.code, "HTTP_AUTH_FAILED");

        // 404 -> ExitCode::NotFound (6)
        let (url_404, s404) =
            spawn_single_http_server("404 Not Found", "", r#"{"error":"missing"}"#);
        let err_404 = cmd_call(
            &OpenApiCallRequest {
                spec_path: "petstore.json".to_string(),
                operation: "deletePet".to_string(),
                params: json!({ "id": "pet-999" }),
                base_url: Some(url_404),
                auth_env: None,
                dry_run: false,
                confirmed: true,
                allow_insecure_http: false,
                timeout_ms: 5_000,
            },
            tmp.path(),
        )
        .expect_err("404 error");
        let _ = s404.join();
        assert_eq!(err_404.exit_code, ExitCode::NotFound);
        assert_eq!(err_404.code, "HTTP_NOT_FOUND");

        // 429 with Retry-After -> ExitCode::Transient (5), retryable: true, retry_after_ms: 2000
        let (url_429, s429) = spawn_single_http_server(
            "429 Too Many Requests",
            "Retry-After: 2\r\n",
            r#"{"error":"rate_limited"}"#,
        );
        let err_429 = cmd_call(
            &OpenApiCallRequest {
                spec_path: "petstore.json".to_string(),
                operation: "listPets".to_string(),
                params: json!({}),
                base_url: Some(url_429),
                auth_env: None,
                dry_run: false,
                confirmed: true,
                allow_insecure_http: false,
                timeout_ms: 5_000,
            },
            tmp.path(),
        )
        .expect_err("429 error");
        let _ = s429.join();
        assert_eq!(err_429.exit_code, ExitCode::Transient);
        assert!(err_429.retryable);
        assert_eq!(err_429.retry_after_ms, Some(2_000));
    }
}
