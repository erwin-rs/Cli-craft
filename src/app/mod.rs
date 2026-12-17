use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::core::error::AppError;
use crate::core::security::{validate_identifier, validate_safe_path};

const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_CAPTURE_BYTES: usize = 1024 * 1024;
const MAX_STDERR_SNIPPET_BYTES: usize = 512;
const POLL_INTERVAL_MS: u64 = 10;

const SUPPORTED_PARAM_TYPES: &[&str] = &[
    "path", "enum", "string", "integer", "number", "boolean", "array", "object",
];
const SUPPORTED_MAGIC_FORMATS: &[&str] = &[
    "png", "pdf", "zip", "jpeg", "jpg", "gif", "webp", "svg", "blend",
];

#[derive(Debug, Clone, Deserialize)]
struct AppManifest {
    #[serde(default)]
    #[allow(dead_code)]
    schema_version: Option<String>,
    name: String,
    binary: String,
    #[serde(default)]
    shell: Option<bool>,
    #[serde(default)]
    no_shell: Option<bool>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    commands: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct CommandSpec {
    #[serde(default)]
    #[allow(dead_code)]
    summary: Option<String>,
    argv: Vec<String>,
    #[serde(default)]
    params: Map<String, Value>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    verify_output: Option<VerifyOutputSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct ParamSpec {
    #[serde(rename = "type")]
    param_type: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    allowed: Vec<String>,
    #[serde(default)]
    default: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct VerifyOutputSpec {
    param: String,
    expected_magic: String,
}

struct ParsedCommand {
    argv: Vec<String>,
    params: Vec<(String, ParamSpec)>,
    timeout_ms: Option<u64>,
    verify_output: Option<VerifyOutputSpec>,
}

struct ValidatedManifest {
    normalized_path: String,
    name: String,
    binary: String,
    timeout_ms: u64,
    commands: HashMap<String, ParsedCommand>,
}

/// Validate a declarative local App Manifest against Gate G7 (`no_shell`),
/// binary identifier safety, command `argv[]` templates, parameter allowlists,
/// and output verification contracts.
pub fn cmd_validate(manifest_path: &str, root: &Path) -> Result<Value, AppError> {
    let parsed =
        load_and_validate_manifest(manifest_path, root, "cli-craft schema app.validate --json")?;
    Ok(json!({
        "valid": true,
        "manifest": parsed.normalized_path,
        "app": parsed.name,
        "binary": parsed.binary,
        "command_count": parsed.commands.len(),
        "no_shell": true,
    }))
}

/// Validate manifest and parameters, render direct `argv[]`, and either return a `--dry-run`
/// plan or spawn the target binary directly (zero `sh -c`) with hard timeout enforcement
/// and magic-byte artifact verification.
pub fn cmd_run(
    manifest_path: &str,
    command_name: &str,
    params: Value,
    dry_run: bool,
    root: &Path,
) -> Result<Value, AppError> {
    let schema_cmd = "cli-craft schema app.run --json";
    let manifest = load_and_validate_manifest(manifest_path, root, schema_cmd)?;

    let Some(cmd) = manifest.commands.get(command_name) else {
        return Err(AppError::not_found(
            "COMMAND_NOT_FOUND",
            format!(
                "Command '{command_name}' not found in app manifest '{}'",
                manifest.name
            ),
            "Inspect the manifest's 'commands' map for valid command names.",
        )
        .with_details(json!({
            "manifest": manifest.normalized_path,
            "app": manifest.name,
            "command": command_name,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    };

    let params_obj = match &params {
        Value::Object(map) => map,
        Value::Null => {
            static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
            EMPTY.get_or_init(Map::new)
        }
        _ => {
            return Err(AppError::validation(
                "INVALID_PARAMS",
                "App command parameters must be a JSON object",
                "Pass --params as a valid JSON object.",
            )
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    };

    // Enforce strict parameter allowlist: reject undeclared keys.
    for key in params_obj.keys() {
        if !cmd.params.iter().any(|(declared, _)| declared == key) {
            return Err(AppError::validation(
                "UNKNOWN_PARAM",
                format!(
                    "Unknown parameter '{key}' for command '{command_name}' in app '{}'",
                    manifest.name
                ),
                "Pass only parameters declared in the app manifest.",
            )
            .with_details(json!({
                "app": manifest.name,
                "command": command_name,
                "param": key,
            }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    }

    let mut rendered_params: HashMap<String, String> = HashMap::new();
    let mut resolved_paths: HashMap<String, (String, PathBuf)> = HashMap::new();

    for (pname, pspec) in &cmd.params {
        let raw_val = match params_obj.get(pname) {
            Some(v) if !v.is_null() => Some(param_value_to_string(
                v,
                &pspec.param_type,
                pname,
                schema_cmd,
            )?),
            _ => {
                if pspec.required {
                    return Err(AppError::validation(
                        "MISSING_REQUIRED_PARAM",
                        format!(
                            "Missing required parameter '{pname}' for command '{command_name}'"
                        ),
                        format!("Supply '{pname}' inside --params JSON."),
                    )
                    .with_details(json!({
                        "app": manifest.name,
                        "command": command_name,
                        "param": pname,
                    }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                match &pspec.default {
                    Some(v) if !v.is_null() => Some(param_value_to_string(
                        v,
                        &pspec.param_type,
                        pname,
                        schema_cmd,
                    )?),
                    _ => None,
                }
            }
        };

        let Some(val_str) = raw_val else {
            continue;
        };

        match pspec.param_type.as_str() {
            "path" => {
                let validated = validate_safe_path(&val_str, root)?;
                rendered_params.insert(pname.clone(), validated.normalized.clone());
                resolved_paths.insert(pname.clone(), (validated.normalized, validated.resolved));
            }
            "enum" => {
                if !pspec.allowed.iter().any(|allowed| allowed == &val_str) {
                    return Err(AppError::validation(
                        "PARAM_NOT_IN_ALLOWLIST",
                        format!("Parameter '{pname}' value '{val_str}' is not in allowed values"),
                        format!(
                            "Provide one of the allowed values for '{pname}': {}",
                            pspec.allowed.join(", ")
                        ),
                    )
                    .with_details(json!({
                        "app": manifest.name,
                        "command": command_name,
                        "param": pname,
                        "value": val_str,
                        "allowed": pspec.allowed,
                    }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                rendered_params.insert(pname.clone(), val_str);
            }
            "string" => {
                if val_str.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
                    return Err(AppError::validation(
                        "CONTROL_CHAR_REJECTED",
                        format!("Control character (< 0x20) is forbidden in parameter '{pname}'"),
                        format!("Remove control characters from parameter '{pname}'."),
                    )
                    .with_details(json!({
                        "app": manifest.name,
                        "command": command_name,
                        "param": pname,
                    }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                rendered_params.insert(pname.clone(), val_str);
            }
            "integer" => {
                if val_str.parse::<i64>().is_err() {
                    return Err(AppError::validation(
                        "INVALID_PARAM_VALUE",
                        format!("Parameter '{pname}' must be a valid integer"),
                        format!("Pass an integer value for '{pname}'."),
                    )
                    .with_details(json!({ "param": pname, "value": val_str }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                rendered_params.insert(pname.clone(), val_str);
            }
            "number" => {
                if !val_str.parse::<f64>().is_ok_and(f64::is_finite) {
                    return Err(AppError::validation(
                        "INVALID_PARAM_VALUE",
                        format!("Parameter '{pname}' must be a finite number"),
                        format!("Pass a numeric value for '{pname}'."),
                    )
                    .with_details(json!({ "param": pname, "value": val_str }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                rendered_params.insert(pname.clone(), val_str);
            }
            "boolean" => {
                if !matches!(val_str.as_str(), "true" | "false") {
                    return Err(AppError::validation(
                        "INVALID_PARAM_VALUE",
                        format!("Parameter '{pname}' must be true or false"),
                        format!("Pass a boolean value for '{pname}'."),
                    )
                    .with_details(json!({ "param": pname, "value": val_str }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                rendered_params.insert(pname.clone(), val_str);
            }
            "array" | "object" => {
                rendered_params.insert(pname.clone(), val_str);
            }
            other => {
                return Err(AppError::validation(
                    "INVALID_APP_MANIFEST",
                    format!("Unsupported parameter type '{other}' for '{pname}'"),
                    "Use a supported parameter type (path, enum, string, integer, number, boolean, array, object).",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
        }
    }

    let mut rendered_argv = Vec::with_capacity(cmd.argv.len());
    for tpl in &cmd.argv {
        let arg = render_argv_template(tpl, &rendered_params, command_name, schema_cmd)?;
        rendered_argv.push(arg);
    }

    let timeout_ms = cmd.timeout_ms.unwrap_or(manifest.timeout_ms);
    let verify_output_json = match &cmd.verify_output {
        Some(vo) => json!({
            "param": vo.param,
            "expected_magic": vo.expected_magic,
        }),
        None => Value::Null,
    };

    if dry_run {
        return Ok(json!({
            "dry_run": true,
            "app": manifest.name,
            "command": command_name,
            "binary": manifest.binary,
            "argv": rendered_argv,
            "no_shell": true,
            "timeout_ms": timeout_ms,
            "verify_output": verify_output_json,
            "planned_actions": [
                {
                    "op": "process.exec_direct",
                    "binary": manifest.binary,
                    "argv": rendered_argv,
                }
            ],
        }));
    }

    execute_direct_command(
        &manifest,
        command_name,
        &rendered_argv,
        timeout_ms,
        cmd.verify_output.as_ref(),
        &resolved_paths,
        &rendered_params,
        root,
        schema_cmd,
    )
}

fn load_and_validate_manifest(
    manifest_path: &str,
    root: &Path,
    schema_cmd: &str,
) -> Result<ValidatedManifest, AppError> {
    let validated = validate_safe_path(manifest_path, root)?;

    let raw = match fs::read_to_string(&validated.resolved) {
        Ok(content) => content,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(AppError::not_found(
                "MANIFEST_NOT_FOUND",
                format!("App manifest '{}' not found", validated.normalized),
                "Verify the --manifest file exists inside the workspace root.",
            )
            .with_details(json!({ "manifest": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
        Err(e) => {
            return Err(AppError::operational(
                "MANIFEST_READ_FAILED",
                format!(
                    "Failed to read app manifest '{}': {e}",
                    validated.normalized
                ),
                "Check file permissions and retry.",
            )
            .with_details(json!({ "manifest": validated.normalized }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    };

    let manifest: AppManifest = serde_json::from_str(&raw).map_err(|e| {
        AppError::validation(
            "INVALID_APP_MANIFEST",
            format!(
                "Failed to parse app manifest '{}': {e}",
                validated.normalized
            ),
            "Provide a valid JSON app manifest with 'name', 'binary', and 'commands'.",
        )
        .with_details(json!({ "manifest": validated.normalized }))
        .with_next_actions(vec![schema_cmd.to_string()])
    })?;

    // Gate G7: shell execution is strictly forbidden. Check BEFORE command/binary checks
    // so shell-enabled manifests always report SHELL_EXECUTION_FORBIDDEN deterministically.
    if manifest.shell == Some(true) || manifest.no_shell == Some(false) {
        return Err(AppError::validation(
            "SHELL_EXECUTION_FORBIDDEN",
            format!(
                "App manifest '{}' sets shell=true, which is forbidden by Gate G7",
                manifest.name
            ),
            "Remove 'shell: true' and use direct argv[] templates with explicit parameter allowlists.",
        )
        .with_details(json!({
            "manifest": validated.normalized,
            "app": manifest.name,
        }))
        .with_next_actions(vec!["cli-craft schema app.validate --json".to_string()]));
    }

    validate_identifier(&manifest.name, "app manifest name")
        .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;

    validate_binary_name(&manifest.binary, schema_cmd)?;

    let timeout_ms = manifest.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if timeout_ms == 0 {
        return Err(AppError::validation(
            "INVALID_APP_MANIFEST",
            "App manifest timeout_ms must be greater than 0",
            "Set timeout_ms to a positive number of milliseconds.",
        )
        .with_details(json!({ "manifest": validated.normalized, "app": manifest.name }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    if manifest.commands.is_empty() {
        return Err(AppError::validation(
            "EMPTY_MANIFEST_COMMANDS",
            format!("App manifest '{}' defines no commands", manifest.name),
            "Add at least one command entry with a non-empty 'argv' template array.",
        )
        .with_details(json!({ "manifest": validated.normalized, "app": manifest.name }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    let mut parsed_commands = HashMap::with_capacity(manifest.commands.len());
    for (cmd_name, cmd_val) in manifest.commands {
        validate_identifier(&cmd_name, "app command name")
            .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;

        let cmd_spec: CommandSpec = serde_json::from_value(cmd_val).map_err(|e| {
            AppError::validation(
                "INVALID_APP_MANIFEST",
                format!("Invalid command definition '{cmd_name}': {e}"),
                "Ensure each command specifies a valid 'argv' array and 'params' object.",
            )
            .with_details(json!({
                "manifest": validated.normalized,
                "app": manifest.name,
                "command": cmd_name,
            }))
            .with_next_actions(vec![schema_cmd.to_string()])
        })?;

        if cmd_spec.argv.is_empty() {
            return Err(AppError::validation(
                "EMPTY_COMMAND_ARGV",
                format!(
                    "Command '{cmd_name}' in app manifest '{}' has an empty 'argv' array",
                    manifest.name
                ),
                "Provide a non-empty direct argv[] template list.",
            )
            .with_details(json!({
                "manifest": validated.normalized,
                "app": manifest.name,
                "command": cmd_name,
            }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }

        if let Some(cmd_timeout) = cmd_spec.timeout_ms
            && cmd_timeout == 0
        {
            return Err(AppError::validation(
                "INVALID_APP_MANIFEST",
                format!("Command '{cmd_name}' timeout_ms must be greater than 0"),
                "Set timeout_ms to a positive number of milliseconds.",
            )
            .with_next_actions(vec![schema_cmd.to_string()]));
        }

        let mut parsed_params = Vec::with_capacity(cmd_spec.params.len());
        for (pname, pval) in cmd_spec.params {
            validate_identifier(&pname, "app parameter name")
                .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;
            let pspec: ParamSpec = serde_json::from_value(pval).map_err(|e| {
                AppError::validation(
                    "INVALID_APP_MANIFEST",
                    format!("Invalid parameter '{pname}' in command '{cmd_name}': {e}"),
                    "Ensure each parameter declares 'type' (path, enum, string, integer, number, boolean).",
                )
                .with_next_actions(vec![schema_cmd.to_string()])
            })?;

            if !SUPPORTED_PARAM_TYPES.contains(&pspec.param_type.as_str()) {
                return Err(AppError::validation(
                    "INVALID_APP_MANIFEST",
                    format!(
                        "Unsupported parameter type '{}' for '{pname}' in command '{cmd_name}'",
                        pspec.param_type
                    ),
                    "Use one of: path, enum, string, integer, number, boolean, array, object.",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
            if pspec.param_type == "enum" && pspec.allowed.is_empty() {
                return Err(AppError::validation(
                    "INVALID_APP_MANIFEST",
                    format!(
                        "Enum parameter '{pname}' in command '{cmd_name}' must declare a non-empty 'allowed' list"
                    ),
                    "Add explicit allowed values to the enum parameter definition.",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
            parsed_params.push((pname, pspec));
        }

        for arg_tpl in &cmd_spec.argv {
            if arg_tpl.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
                return Err(AppError::validation(
                    "CONTROL_CHAR_REJECTED",
                    format!(
                        "Control character (< 0x20) is forbidden in argv template of '{cmd_name}'"
                    ),
                    "Remove control characters from argv templates.",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
            for placeholder in extract_placeholders(arg_tpl) {
                if !parsed_params.iter().any(|(p, _)| p == &placeholder) {
                    return Err(AppError::validation(
                        "UNDECLARED_ARGV_PLACEHOLDER",
                        format!(
                            "Command '{cmd_name}' references undeclared placeholder '{{{placeholder}}}' in argv"
                        ),
                        format!("Declare '{placeholder}' inside the command's 'params' allowlist."),
                    )
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
            }
        }

        if let Some(ref vo) = cmd_spec.verify_output {
            if !parsed_params.iter().any(|(p, _)| p == &vo.param) {
                return Err(AppError::validation(
                    "INVALID_APP_MANIFEST",
                    format!(
                        "verify_output.param '{}' in command '{cmd_name}' is not declared in params",
                        vo.param
                    ),
                    "Point verify_output.param to a declared path parameter.",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
            let magic_lower = vo.expected_magic.to_ascii_lowercase();
            if !SUPPORTED_MAGIC_FORMATS.contains(&magic_lower.as_str()) {
                return Err(AppError::validation(
                    "INVALID_APP_MANIFEST",
                    format!(
                        "Unsupported verify_output.expected_magic '{}' in command '{cmd_name}'",
                        vo.expected_magic
                    ),
                    "Use one of: png, pdf, zip, jpeg, gif, webp, svg, blend.",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
        }

        parsed_commands.insert(
            cmd_name,
            ParsedCommand {
                argv: cmd_spec.argv,
                params: parsed_params,
                timeout_ms: cmd_spec.timeout_ms,
                verify_output: cmd_spec.verify_output,
            },
        );
    }

    Ok(ValidatedManifest {
        normalized_path: validated.normalized,
        name: manifest.name,
        binary: manifest.binary,
        timeout_ms,
        commands: parsed_commands,
    })
}

fn validate_binary_name(binary: &str, schema_cmd: &str) -> Result<(), AppError> {
    validate_identifier(binary, "app manifest binary")
        .map_err(|e| e.with_next_actions(vec![schema_cmd.to_string()]))?;

    let forbidden = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ';' | '|' | '&' | '$' | '`' | '>' | '<' | '(' | ')' | '\'' | '"' | '*' | '!'
            )
    };
    if binary.chars().any(forbidden) {
        return Err(AppError::validation(
            "INVALID_BINARY_NAME",
            format!("App manifest binary '{binary}' contains whitespace or shell metacharacters"),
            "Provide a single executable name or path without arguments or shell syntax.",
        )
        .with_details(json!({ "binary": binary }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }
    Ok(())
}

fn param_value_to_string(
    val: &Value,
    param_type: &str,
    pname: &str,
    schema_cmd: &str,
) -> Result<String, AppError> {
    match param_type {
        "array" => match val {
            Value::Array(_) => Ok(val.to_string()),
            _ => Err(AppError::validation(
                "INVALID_PARAM_VALUE",
                format!("Parameter '{pname}' must be a JSON array"),
                format!("Pass a JSON array for '{pname}'."),
            )
            .with_details(json!({ "param": pname }))
            .with_next_actions(vec![schema_cmd.to_string()])),
        },
        "object" => match val {
            Value::Object(_) => Ok(val.to_string()),
            _ => Err(AppError::validation(
                "INVALID_PARAM_VALUE",
                format!("Parameter '{pname}' must be a JSON object"),
                format!("Pass a JSON object for '{pname}'."),
            )
            .with_details(json!({ "param": pname }))
            .with_next_actions(vec![schema_cmd.to_string()])),
        },
        _ => match val {
            Value::String(s) => Ok(s.clone()),
            Value::Number(n) => Ok(n.to_string()),
            Value::Bool(b) => Ok(b.to_string()),
            _ => Err(AppError::validation(
                "INVALID_PARAM_VALUE",
                format!("Parameter '{pname}' must be a scalar JSON value"),
                format!("Pass a string, number, or boolean for '{pname}'."),
            )
            .with_details(json!({ "param": pname }))
            .with_next_actions(vec![schema_cmd.to_string()])),
        },
    }
}

fn extract_placeholders(template: &str) -> Vec<String> {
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

/// Single-pass placeholder substitution prevents second-order template expansion.
fn render_argv_template(
    template: &str,
    values: &HashMap<String, String>,
    command_name: &str,
    schema_cmd: &str,
) -> Result<String, AppError> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push('{');
            out.push_str(after_open);
            return Ok(out);
        };
        let key = after_open[..close].trim();
        let Some(val) = values.get(key) else {
            return Err(AppError::validation(
                "MISSING_REQUIRED_PARAM",
                format!("Missing parameter '{key}' referenced by argv of command '{command_name}'"),
                format!("Supply '{key}' inside --params JSON."),
            )
            .with_details(json!({ "command": command_name, "param": key }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        };
        out.push_str(val);
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn execute_direct_command(
    manifest: &ValidatedManifest,
    command_name: &str,
    rendered_argv: &[String],
    timeout_ms: u64,
    verify_output: Option<&VerifyOutputSpec>,
    resolved_paths: &HashMap<String, (String, PathBuf)>,
    rendered_params: &HashMap<String, String>,
    root: &Path,
    schema_cmd: &str,
) -> Result<Value, AppError> {
    let exec_program: PathBuf = {
        let p = Path::new(&manifest.binary);
        if !p.is_absolute() && (manifest.binary.contains('/') || manifest.binary.contains('\\')) {
            root.join(p)
        } else {
            p.to_path_buf()
        }
    };

    let start = Instant::now();
    let mut child = Command::new(&exec_program)
        .args(rendered_argv)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                AppError::not_found(
                    "BINARY_NOT_FOUND",
                    format!("Binary '{}' not found on PATH", manifest.binary),
                    format!(
                        "Install '{}' or verify it is available on PATH.",
                        manifest.binary
                    ),
                )
                .with_details(json!({
                    "app": manifest.name,
                    "command": command_name,
                    "binary": manifest.binary,
                }))
                .with_next_actions(vec![schema_cmd.to_string()])
            } else {
                AppError::operational(
                    "PROCESS_SPAWN_FAILED",
                    format!("Failed to execute '{}': {e}", manifest.binary),
                    "Check binary permissions and system limits.",
                )
                .with_details(json!({
                    "app": manifest.name,
                    "command": command_name,
                    "binary": manifest.binary,
                }))
                .with_next_actions(vec![schema_cmd.to_string()])
            }
        })?;

    let stdout_handle = child.stdout.take().map(spawn_bounded_reader);
    let stderr_handle = child.stderr.take().map(spawn_bounded_reader);

    let deadline = Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = join_reader(stdout_handle);
                    let _ = join_reader(stderr_handle);
                    return Err(AppError::transient(
                        "APP_COMMAND_TIMEOUT",
                        format!("App command '{command_name}' timed out after {timeout_ms}ms"),
                        "Increase timeout_ms in the manifest or inspect the target executable.",
                    )
                    .with_details(json!({
                        "app": manifest.name,
                        "command": command_name,
                        "binary": manifest.binary,
                        "timeout_ms": timeout_ms,
                    }))
                    .with_next_actions(vec![schema_cmd.to_string()]));
                }
                thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = join_reader(stdout_handle);
                let _ = join_reader(stderr_handle);
                return Err(AppError::operational(
                    "PROCESS_WAIT_FAILED",
                    format!("Failed while waiting for '{}': {e}", manifest.binary),
                    "Retry the command.",
                )
                .with_next_actions(vec![schema_cmd.to_string()]));
            }
        }
    };

    let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let stdout_bytes = join_reader(stdout_handle);
    let stderr_bytes = join_reader(stderr_handle);
    let stdout_str = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr_str = String::from_utf8_lossy(&stderr_bytes).into_owned();

    if !status.success() {
        let exit_code = status.code().unwrap_or(-1);
        let snippet = truncate_str(stderr_str.trim(), MAX_STDERR_SNIPPET_BYTES);
        return Err(AppError::operational(
            "APP_COMMAND_FAILED",
            format!("App command '{command_name}' exited with non-zero status {exit_code}"),
            "Inspect stderr details and fix inputs or target binary state.",
        )
        .with_details(json!({
            "app": manifest.name,
            "command": command_name,
            "binary": manifest.binary,
            "exit_code": exit_code,
            "stderr": snippet,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    let verification_json = if let Some(vo) = verify_output {
        verify_artifact_output(vo, resolved_paths, rendered_params, root, schema_cmd)?
    } else {
        Value::Null
    };

    Ok(json!({
        "ok": true,
        "app": manifest.name,
        "command": command_name,
        "binary": manifest.binary,
        "argv": rendered_argv,
        "no_shell": true,
        "exit_code": 0,
        "duration_ms": elapsed_ms,
        "stdout": stdout_str,
        "stderr": stderr_str,
        "output_verification": verification_json,
    }))
}

fn spawn_bounded_reader<R: Read + Send + 'static>(reader: R) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let mut limited = reader.take(MAX_CAPTURE_BYTES as u64);
        let _ = limited.read_to_end(&mut buf);
        buf
    })
}

fn join_reader(handle: Option<thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    handle.and_then(|h| h.join().ok()).unwrap_or_default()
}

fn verify_artifact_output(
    vo: &VerifyOutputSpec,
    resolved_paths: &HashMap<String, (String, PathBuf)>,
    rendered_params: &HashMap<String, String>,
    root: &Path,
    schema_cmd: &str,
) -> Result<Value, AppError> {
    let (display_path, target_path) = if let Some((norm, res)) = resolved_paths.get(&vo.param) {
        (norm.clone(), res.clone())
    } else if let Some(raw) = rendered_params.get(&vo.param) {
        let validated = validate_safe_path(raw, root)?;
        (validated.normalized, validated.resolved)
    } else {
        return Err(AppError::operational(
            "ARTIFACT_VERIFICATION_FAILED",
            format!(
                "Output verification parameter '{}' was not supplied",
                vo.param
            ),
            "Supply the output file parameter so the generated artifact can be verified.",
        )
        .with_details(json!({
            "param": vo.param,
            "expected_magic": vo.expected_magic,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    };

    let bytes = fs::read(&target_path).map_err(|e| {
        AppError::operational(
            "ARTIFACT_VERIFICATION_FAILED",
            format!("Expected output artifact '{display_path}' is missing or unreadable: {e}"),
            "Ensure the executed binary actually writes the expected output file.",
        )
        .with_details(json!({
            "param": vo.param,
            "path": display_path,
            "expected_magic": vo.expected_magic,
        }))
        .with_next_actions(vec![schema_cmd.to_string()])
    })?;

    if bytes.is_empty() {
        return Err(AppError::operational(
            "ARTIFACT_VERIFICATION_FAILED",
            format!("Output artifact '{display_path}' is empty (0 bytes)"),
            "Inspect the executed binary and input file; empty artifacts are rejected.",
        )
        .with_details(json!({
            "param": vo.param,
            "path": display_path,
            "expected_magic": vo.expected_magic,
            "size_bytes": 0,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    if !matches_magic_bytes(&bytes, &vo.expected_magic) {
        return Err(AppError::operational(
            "ARTIFACT_VERIFICATION_FAILED",
            format!(
                "Output artifact '{display_path}' failed magic-byte verification (expected '{}')",
                vo.expected_magic
            ),
            "Verify the executed binary produced a genuine file matching expected_magic.",
        )
        .with_details(json!({
            "param": vo.param,
            "path": display_path,
            "expected_magic": vo.expected_magic,
            "size_bytes": bytes.len(),
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    Ok(json!({
        "verified": true,
        "param": vo.param,
        "path": display_path,
        "expected_magic": vo.expected_magic,
        "size_bytes": bytes.len(),
    }))
}

fn matches_magic_bytes(bytes: &[u8], expected_magic: &str) -> bool {
    match expected_magic.to_ascii_lowercase().as_str() {
        "png" => bytes.starts_with(b"\x89PNG"),
        "pdf" => bytes.starts_with(b"%PDF-"),
        "zip" => bytes.starts_with(b"PK\x03\x04"),
        "jpeg" | "jpg" => bytes.starts_with(b"\xff\xd8\xff"),
        "gif" => bytes.starts_with(b"GIF8"),
        "webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        "blend" => bytes.starts_with(b"BLENDER"),
        "svg" => {
            let head_len = bytes.len().min(512);
            let head = String::from_utf8_lossy(&bytes[..head_len]);
            let trimmed = head.trim_start_matches('\u{feff}').trim_start();
            trimmed.to_ascii_lowercase().contains("<svg")
        }
        _ => false,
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
    use super::*;
    use crate::core::error::ExitCode;

    const BAD_MANIFEST_JSON: &str = r#"{
  "schema_version": "1.0",
  "name": "unsafe-tool",
  "binary": "sh",
  "shell": true,
  "commands": {}
}"#;

    const CONVERT_MANIFEST_JSON: &str = r#"{
  "schema_version": "1.0",
  "name": "svg-exporter",
  "binary": "inkscape",
  "timeout_ms": 15000,
  "commands": {
    "export": {
      "summary": "Export SVG to PNG or PDF",
      "argv": [
        "{input}",
        "--export-type={format}",
        "--export-filename={output}"
      ],
      "params": {
        "input": {
          "type": "path",
          "required": true
        },
        "format": {
          "type": "enum",
          "required": true,
          "allowed": ["png", "pdf"]
        },
        "output": {
          "type": "path",
          "required": true
        }
      },
      "verify_output": {
        "param": "output",
        "expected_magic": "png"
      }
    }
  }
}"#;

    #[test]
    fn case_27_app_validate_reject_shell_matches_approved_stderr_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("bad_manifest.json"), BAD_MANIFEST_JSON).expect("write");

        let err = cmd_validate("bad_manifest.json", tmp.path()).expect_err("must reject shell");
        assert_eq!(err.exit_code, ExitCode::Validation);
        let expected = r#"{"ok":false,"error":{"type":"urn:cli-craft:error:validation","code":"SHELL_EXECUTION_FORBIDDEN","category":"validation","message":"App manifest 'unsafe-tool' sets shell=true, which is forbidden by Gate G7","retryable":false,"retry_after_ms":null,"details":{"manifest":"bad_manifest.json","app":"unsafe-tool"},"recovery_hint":"Remove 'shell: true' and use direct argv[] templates with explicit parameter allowlists.","next_actions":["cli-craft schema app.validate --json"]}}"#;
        assert_eq!(err.render_json(), expected);
    }

    #[test]
    fn case_28_app_run_dry_run_matches_approved_stdout_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(
            tmp.path().join("convert_manifest.json"),
            CONVERT_MANIFEST_JSON,
        )
        .expect("write");

        let res = cmd_run(
            "convert_manifest.json",
            "export",
            json!({
                "input": "doc.svg",
                "format": "png",
                "output": "out.png",
            }),
            true,
            tmp.path(),
        )
        .expect("dry-run ok");

        let rendered = serde_json::to_string(&res).expect("serialize");
        let expected = r#"{"dry_run":true,"app":"svg-exporter","command":"export","binary":"inkscape","argv":["doc.svg","--export-type=png","--export-filename=out.png"],"no_shell":true,"timeout_ms":15000,"verify_output":{"param":"output","expected_magic":"png"},"planned_actions":[{"op":"process.exec_direct","binary":"inkscape","argv":["doc.svg","--export-type=png","--export-filename=out.png"]}]}"#;
        assert_eq!(rendered, expected);
    }

    #[test]
    fn validate_accepts_good_manifest_and_rejects_enum_and_path_violations() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(
            tmp.path().join("convert_manifest.json"),
            CONVERT_MANIFEST_JSON,
        )
        .expect("write");

        let valid = cmd_validate("convert_manifest.json", tmp.path()).expect("valid manifest");
        assert_eq!(
            serde_json::to_string(&valid).expect("json"),
            r#"{"valid":true,"manifest":"convert_manifest.json","app":"svg-exporter","binary":"inkscape","command_count":1,"no_shell":true}"#
        );

        let bad_enum = cmd_run(
            "convert_manifest.json",
            "export",
            json!({ "input": "doc.svg", "format": "exe", "output": "out.png" }),
            true,
            tmp.path(),
        )
        .expect_err("enum violation");
        assert_eq!(bad_enum.exit_code, ExitCode::Validation);
        assert_eq!(bad_enum.code, "PARAM_NOT_IN_ALLOWLIST");

        let bad_path = cmd_run(
            "convert_manifest.json",
            "export",
            json!({ "input": "../../etc/passwd", "format": "png", "output": "out.png" }),
            true,
            tmp.path(),
        )
        .expect_err("path traversal");
        assert_eq!(bad_path.exit_code, ExitCode::Validation);
        assert_eq!(bad_path.code, "PATH_TRAVERSAL");

        let missing_cmd = cmd_run(
            "convert_manifest.json",
            "unknown",
            json!({}),
            true,
            tmp.path(),
        )
        .expect_err("unknown cmd");
        assert_eq!(missing_cmd.exit_code, ExitCode::NotFound);
        assert_eq!(missing_cmd.code, "COMMAND_NOT_FOUND");
    }

    #[test]
    fn live_direct_subprocess_execution_and_png_magic_byte_verification() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // Write a real valid PNG header via python3 using direct argv[] (zero shell).
        let manifest = json!({
            "schema_version": "1.0",
            "name": "png-maker",
            "binary": "python3",
            "timeout_ms": 5000,
            "commands": {
                "write-png": {
                    "summary": "Write PNG bytes to output file",
                    "argv": [
                        "-c",
                        "import pathlib, sys; pathlib.Path(sys.argv[1]).write_bytes(b'\\x89PNG\\r\\n\\x1a\\nTESTDATA')",
                        "{output}"
                    ],
                    "params": {
                        "output": { "type": "path", "required": true }
                    },
                    "verify_output": {
                        "param": "output",
                        "expected_magic": "png"
                    }
                },
                "write-corrupt": {
                    "summary": "Write non-PNG bytes to trigger verification failure",
                    "argv": [
                        "-c",
                        "import pathlib, sys; pathlib.Path(sys.argv[1]).write_bytes(b'NOT_A_PNG_FILE')",
                        "{output}"
                    ],
                    "params": {
                        "output": { "type": "path", "required": true }
                    },
                    "verify_output": {
                        "param": "output",
                        "expected_magic": "png"
                    }
                },
                "write-empty": {
                    "summary": "Write 0 bytes to trigger empty-artifact failure",
                    "argv": [
                        "-c",
                        "import pathlib, sys; pathlib.Path(sys.argv[1]).write_bytes(b'')",
                        "{output}"
                    ],
                    "params": {
                        "output": { "type": "path", "required": true }
                    },
                    "verify_output": {
                        "param": "output",
                        "expected_magic": "png"
                    }
                },
                "write-nothing": {
                    "summary": "Exit 0 without creating declared output artifact",
                    "argv": [
                        "-c",
                        "import sys; _ = sys.argv[1]"
                    ,
                        "{output}"
                    ],
                    "params": {
                        "output": { "type": "path", "required": true }
                    },
                    "verify_output": {
                        "param": "output",
                        "expected_magic": "png"
                    }
                },
                "fail-exit": {
                    "summary": "Exit non-zero truthfully",
                    "argv": [
                        "-c",
                        "import sys; sys.stderr.write('boom failure\\n'); sys.exit(7)"
                    ],
                    "params": {}
                }
            }
        });
        fs::write(
            tmp.path().join("png_manifest.json"),
            serde_json::to_string_pretty(&manifest).expect("json"),
        )
        .expect("write manifest");

        // 1. Genuine PNG output passes verification.
        let ok = cmd_run(
            "png_manifest.json",
            "write-png",
            json!({ "output": "rendered.png" }),
            false,
            tmp.path(),
        )
        .expect("png creation and magic verification ok");
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["no_shell"], true);
        assert_eq!(ok["exit_code"], 0);
        assert_eq!(ok["output_verification"]["verified"], true);
        assert_eq!(ok["output_verification"]["expected_magic"], "png");
        assert_eq!(ok["output_verification"]["size_bytes"], 16);

        // 2. Corrupt magic bytes fail loudly with ARTIFACT_VERIFICATION_FAILED (exit 1).
        let corrupt = cmd_run(
            "png_manifest.json",
            "write-corrupt",
            json!({ "output": "fake.png" }),
            false,
            tmp.path(),
        )
        .expect_err("corrupt magic must fail");
        assert_eq!(corrupt.exit_code, ExitCode::Operational);
        assert_eq!(corrupt.code, "ARTIFACT_VERIFICATION_FAILED");

        // 2b. Empty 0-byte output fails loudly with ARTIFACT_VERIFICATION_FAILED (exit 1).
        let empty = cmd_run(
            "png_manifest.json",
            "write-empty",
            json!({ "output": "empty.png" }),
            false,
            tmp.path(),
        )
        .expect_err("empty file must fail");
        assert_eq!(empty.exit_code, ExitCode::Operational);
        assert_eq!(empty.code, "ARTIFACT_VERIFICATION_FAILED");

        // 2c. Missing output file fails loudly with ARTIFACT_VERIFICATION_FAILED (exit 1).
        let missing = cmd_run(
            "png_manifest.json",
            "write-nothing",
            json!({ "output": "never_written.png" }),
            false,
            tmp.path(),
        )
        .expect_err("missing output must fail");
        assert_eq!(missing.exit_code, ExitCode::Operational);
        assert_eq!(missing.code, "ARTIFACT_VERIFICATION_FAILED");

        // 3. Non-zero child exit fails loudly with APP_COMMAND_FAILED (exit 1), zero silent fallback.
        let failed = cmd_run(
            "png_manifest.json",
            "fail-exit",
            json!({}),
            false,
            tmp.path(),
        )
        .expect_err("non-zero exit must fail");
        assert_eq!(failed.exit_code, ExitCode::Operational);
        assert_eq!(failed.code, "APP_COMMAND_FAILED");
        assert_eq!(failed.details["exit_code"], 7);
        assert!(
            failed.details["stderr"]
                .as_str()
                .unwrap_or("")
                .contains("boom failure")
        );
    }

    #[test]
    fn missing_binary_and_timeout_fail_truthfully() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing_bin_manifest = json!({
            "schema_version": "1.0",
            "name": "missing-app",
            "binary": "cli-craft-definitely-missing-binary-xyz",
            "commands": {
                "ping": {
                    "argv": ["--version"],
                    "params": {}
                }
            }
        });
        fs::write(
            tmp.path().join("missing_bin.json"),
            serde_json::to_string(&missing_bin_manifest).expect("json"),
        )
        .expect("write");

        let err = cmd_run("missing_bin.json", "ping", json!({}), false, tmp.path())
            .expect_err("missing binary");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        assert_eq!(err.code, "BINARY_NOT_FOUND");

        let slow_manifest = json!({
            "schema_version": "1.0",
            "name": "slow-app",
            "binary": "python3",
            "timeout_ms": 100,
            "commands": {
                "sleep": {
                    "argv": ["-c", "import time; time.sleep(5)"],
                    "params": {}
                }
            }
        });
        fs::write(
            tmp.path().join("slow.json"),
            serde_json::to_string(&slow_manifest).expect("json"),
        )
        .expect("write");

        let timeout_err =
            cmd_run("slow.json", "sleep", json!({}), false, tmp.path()).expect_err("timeout");
        assert_eq!(timeout_err.exit_code, ExitCode::Transient);
        assert_eq!(timeout_err.code, "APP_COMMAND_TIMEOUT");
        assert!(timeout_err.retryable);
    }

    #[test]
    fn magic_byte_matchers_cover_all_supported_formats() {
        assert!(matches_magic_bytes(b"\x89PNG\r\n\x1a\n", "png"));
        assert!(matches_magic_bytes(b"%PDF-1.7", "pdf"));
        assert!(matches_magic_bytes(b"PK\x03\x04rest", "zip"));
        assert!(matches_magic_bytes(b"\xff\xd8\xff\xe0", "jpeg"));
        assert!(matches_magic_bytes(b"GIF89a", "gif"));
        assert!(matches_magic_bytes(b"RIFF\x00\x00\x00\x00WEBP", "webp"));
        assert!(matches_magic_bytes(
            b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            "svg"
        ));
        assert!(!matches_magic_bytes(b"plain text", "png"));
        assert!(!matches_magic_bytes(b"plain text", "pdf"));
    }
}
