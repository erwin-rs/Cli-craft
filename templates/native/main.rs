#![forbid(unsafe_code)]
mod backend;
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, io::Read};

const NAME: &str = env!("CARGO_PKG_NAME");

#[derive(Debug)]
struct CliError {
    exit: i32,
    code: String,
    category: &'static str,
    message: String,
    hint: String,
    next_actions: Vec<String>,
    details: Option<Value>,
}

impl CliError {
    fn new(exit: i32, code: &str, category: &'static str, message: &str) -> Self {
        Self {
            exit,
            code: code.to_owned(),
            category,
            message: message.to_owned(),
            hint: format!("Run '{NAME} schema' or '{NAME} --help' to inspect valid usage."),
            next_actions: vec![format!("{NAME} schema")],
            details: None,
        }
    }

    #[allow(dead_code)]
    fn with_hint(mut self, hint: &str) -> Self {
        self.hint = hint.to_owned();
        self
    }

    #[allow(dead_code)]
    fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
}

type Result<T> = std::result::Result<T, CliError>;

fn usage(code: &str, msg: &str) -> CliError {
    CliError::new(2, code, "usage", msg)
}
fn invalid(s: &str) -> CliError {
    CliError::new(3, "INVALID_INPUT", "validation", s)
}
#[allow(dead_code)]
fn invalid_code(code: &str, msg: &str) -> CliError {
    CliError::new(3, code, "validation", msg)
}
#[allow(dead_code)]
fn auth_err(code: &str, msg: &str) -> CliError {
    CliError::new(4, code, "auth", msg)
}
#[allow(dead_code)]
fn transient_err(code: &str, msg: &str) -> CliError {
    CliError::new(5, code, "transient", msg)
}
#[allow(dead_code)]
fn not_found_err(code: &str, msg: &str) -> CliError {
    CliError::new(6, code, "not_found", msg)
}
fn failure(s: &str) -> CliError {
    CliError::new(1, "OPERATIONAL_ERROR", "operational", s)
}
#[allow(dead_code)]
fn failure_code(code: &str, msg: &str) -> CliError {
    CliError::new(1, code, "operational", msg)
}

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
#[allow(dead_code)]
fn text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        s.to_owned()
    } else {
        v.to_string()
    }
}
fn catalog() -> Result<Value> {
    serde_json::from_str(include_str!("../commands.json"))
        .map_err(|_| failure("invalid embedded catalog"))
}
fn redact(v: &mut Value) {
    match v {
        Value::Object(obj) => {
            for (k, x) in obj {
                let key = k.to_ascii_lowercase();
                if [
                    "secret",
                    "token",
                    "password",
                    "authorization",
                    "api_key",
                    "api-key",
                    "apikey",
                    "credential",
                    "cookie",
                ]
                .iter()
                .any(|s| key.contains(s))
                    || key == "key"
                {
                    *x = json!("[REDACTED]");
                } else {
                    redact(x);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(redact),
        _ => {}
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    #[default]
    Json,
    Ndjson,
}

#[derive(Default)]
struct Options {
    flags: BTreeMap<String, String>,
    rest: Vec<String>,
    dry: bool,
    yes: bool,
    help: bool,
    version: bool,
    describe: bool,
    verbose: bool,
    quiet: bool,
    full: bool,
    allow_insecure_http: bool,
    format: OutputFormat,
    base: Option<String>,
    auth: Option<String>,
    fields: Option<String>,
    bytes: Option<usize>,
    page: Option<usize>,
    offset: usize,
    params: Option<String>,
    stdin: bool,
}

fn parse(args: Vec<String>) -> Result<(String, Options)> {
    let mut opts = Options::default();
    let mut cmd = vec![];
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        let mut value = || {
            inline
                .map(String::from)
                .or_else(|| iter.next().filter(|v| !v.starts_with("--")))
                .ok_or_else(|| {
                    usage(
                        "MISSING_VALUE",
                        &format!("missing value for {key} (use = for values starting with --)"),
                    )
                })
        };
        if inline.is_some()
            && matches!(
                key,
                "--json"
                    | "--dry-run"
                    | "--yes"
                    | "--describe"
                    | "--stdin"
                    | "--no-input"
                    | "--help"
                    | "--version"
                    | "--verbose"
                    | "--quiet"
                    | "--full"
                    | "--allow-insecure-http"
            )
        {
            return Err(usage("UNEXPECTED_VALUE", &format!("unexpected value for {key}")));
        }
        match key {
            "--" => {
                opts.rest = iter.collect();
                break;
            }
            "--json" => opts.format = OutputFormat::Json,
            "--no-input" => {}
            "--format" => {
                let raw = value()?;
                opts.format = match raw.to_ascii_lowercase().as_str() {
                    "json" => OutputFormat::Json,
                    "ndjson" => OutputFormat::Ndjson,
                    _ => {
                        return Err(invalid_code(
                            "UNSUPPORTED_FORMAT",
                            &format!("unsupported --format '{raw}' (expected json or ndjson)"),
                        ));
                    }
                };
            }
            "--dry-run" => opts.dry = true,
            "--yes" => opts.yes = true,
            "--help" | "-h" => opts.help = true,
            "--version" | "-V" => opts.version = true,
            "--describe" => opts.describe = true,
            "--verbose" | "-v" => opts.verbose = true,
            "--quiet" | "-q" => opts.quiet = true,
            "--full" => opts.full = true,
            "--allow-insecure-http" => opts.allow_insecure_http = true,
            "--base-url" => opts.base = Some(value()?),
            "--auth-env" => opts.auth = Some(value()?),
            "--fields" => opts.fields = Some(value()?),
            "--max-bytes" => {
                opts.bytes = Some(
                    value()?
                        .parse()
                        .map_err(|_| invalid_code("INVALID_MAX_BYTES", "invalid byte limit"))?,
                )
            }
            "--page-size" => {
                opts.page = Some(
                    value()?
                        .parse()
                        .map_err(|_| invalid_code("INVALID_PAGE_SIZE", "invalid page size"))?,
                )
            }
            "--offset" => {
                opts.offset = value()?
                    .parse()
                    .map_err(|_| invalid_code("INVALID_OFFSET", "invalid offset"))?
            }
            "--params" => opts.params = Some(value()?),
            "--stdin" => opts.stdin = true,
            _ if key.starts_with("--") => {
                if opts.flags.insert(key[2..].to_string(), value()?).is_some() {
                    return Err(invalid_code("DUPLICATE_OPTION", "duplicate option"));
                }
            }
            _ if key.starts_with('-') => {
                return Err(usage("UNKNOWN_OPTION", &format!("unknown option {key}")));
            }
            _ => cmd.push(arg),
        }
    }
    Ok((cmd.join(" "), opts))
}

fn reject_extra_flags(flags: &BTreeMap<String, String>) -> Result<()> {
    if let Some(first) = flags.keys().next() {
        return Err(usage("UNKNOWN_OPTION", &format!("unknown option --{first}")));
    }
    Ok(())
}

fn input(op: &Value, opts: &Options) -> Result<Value> {
    if op["passthrough"] != true && !opts.rest.is_empty() {
        return Err(invalid("unexpected trailing arguments"));
    }
    if (opts.stdin as usize + opts.params.is_some() as usize + (!opts.flags.is_empty()) as usize)
        > 1
    {
        return Err(invalid_code(
            "INPUT_CONFLICT",
            "choose flags, --params or --stdin",
        ));
    }
    let mut params = if opts.stdin {
        let mut data = Vec::new();
        std::io::stdin()
            .take(16777217)
            .read_to_end(&mut data)
            .map_err(|_| failure("stdin read failed"))?;
        if data.len() > 16777216 {
            return Err(invalid("stdin exceeds 16 MiB"));
        }
        serde_json::from_slice(&data).map_err(|_| invalid("expected JSON on stdin"))?
    } else if let Some(s) = &opts.params {
        serde_json::from_str(s).map_err(|_| invalid("expected JSON parameters"))?
    } else {
        json!({})
    };
    if !params.is_object() {
        return Err(invalid("expected a JSON object"));
    }
    for (flag, raw) in &opts.flags {
        let key = op["flags"]
            .get(flag)
            .and_then(Value::as_str)
            .ok_or_else(|| usage("UNKNOWN_OPTION", &format!("unknown option --{flag}")))?;
        let ty = &op["input_schema"]["properties"][key]["type"];
        params[key] =
            if ty == "string" || ty.as_array().is_some_and(|a| a.contains(&json!("string"))) {
                json!(raw)
            } else if ty.is_null() {
                serde_json::from_str(raw).unwrap_or_else(|_| json!(raw))
            } else {
                serde_json::from_str(raw)
                    .map_err(|_| invalid(&format!("--{flag} expects {ty}")))?
            };
    }
    if let Some(defaults) = op["defaults"].as_object() {
        for (k, v) in defaults {
            if params.get(k).is_none() {
                params[k] = v.clone();
            }
        }
    }
    let validator = jsonschema::validator_for(&op["input_schema"])
        .map_err(|_| failure("invalid embedded parameter schema"))?;
    if let Err(e) = validator.validate(&params) {
        return Err(
            invalid(&format!(
                "invalid input at '{}' ({}) — run {NAME} schema {}",
                e.instance_path,
                e.schema_path,
                string(&op["command"])
            ))
            .with_hint(&format!(
                "Inspect the command contract with '{NAME} schema {}'.",
                string(&op["command"])
            )),
        );
    }
    Ok(params)
}

fn descriptor(op: &Value, data: &Value) -> Value {
    let cmd = string(&op["command"]);
    let destructive = op["destructive"] == true;
    let read_only = op["annotations"]["readOnlyHint"]
        .as_bool()
        .unwrap_or(matches!(op["method"].as_str(), Some("GET" | "HEAD")));
    let idempotent = op["annotations"]["idempotentHint"]
        .as_bool()
        .unwrap_or(matches!(
            op["method"].as_str(),
            Some("GET" | "HEAD" | "PUT" | "DELETE")
        ));
    let open_world = op["annotations"]["openWorldHint"]
        .as_bool()
        .unwrap_or(matches!(
            data["backend"].as_str(),
            Some("openapi" | "mcp")
        ));
    let example = if op["input_schema"]["required"]
        .as_array()
        .is_some_and(|r| !r.is_empty())
    {
        format!("{NAME} {cmd} --params '{{...}}' --dry-run --json")
    } else {
        format!("{NAME} {cmd} --dry-run --json")
    };
    let mut out = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "command": op["command"],
        "summary": op["summary"],
        "annotations": {
            "read_only": read_only,
            "destructive": destructive,
            "idempotent": idempotent,
            "open_world": open_world,
            "requires_confirmation": destructive,
        },
        "input_schema": op["input_schema"],
        "output_schema": {
            "type": ["object", "array", "string", "number", "boolean", "null"],
            "description": "JSON result returned by the backend with secret keys redacted."
        },
        "exit_codes": {
            "0": "Success",
            "1": "Operational or backend error",
            "2": "Usage error (unknown option, missing value, unknown command)",
            "3": "Validation error (schema mismatch, invalid field mask, missing --yes)",
            "4": "Authentication or permission error",
            "5": "Transient transport or timeout error (retryable)",
            "6": "Command or resource not found"
        },
        "input_examples": [example],
        "next_actions": [
            format!("{NAME} schema"),
            format!("{NAME} {cmd} --help")
        ],
        "flags": op["flags"],
        "destructive": destructive,
        "passthrough": op["passthrough"] == true,
    });
    if data["backend"] == "openapi" {
        out["auth_env_supported"] = json!(true);
    }
    out
}

fn print_help(data: &Value, list: &[&Value], path: &str) {
    println!(
        "{NAME} <command> [options]\n  schema [command]    Inspect commands and typed flags (--search, --limit, --fields)\n  version             Show version and schema metadata"
    );
    for op in list {
        println!(
            "  {:20} {}",
            string(&op["command"]),
            string(&op["summary"])
        );
        if path == string(&op["command"]) {
            if let Some(flags) = op["flags"].as_object() {
                for (f, key) in flags {
                    let k = string(key);
                    let required = op["input_schema"]["required"]
                        .as_array()
                        .is_some_and(|r| r.contains(key));
                    println!(
                        "    --{f} <{}> {}",
                        text(&op["input_schema"]["properties"][k]["type"]),
                        if required { "required" } else { "" }
                    );
                }
            }
            if op["passthrough"] == true {
                println!("    -- <backend arguments>");
            }
        }
    }
    println!(
        "Options: --json --format json|ndjson --describe --params JSON --stdin --dry-run --yes --fields a,b --page-size N --offset N --max-bytes N --verbose --quiet"
    );
    if data["backend"] == "openapi" {
        println!("HTTP: --base-url URL --auth-env BEARER_VARIABLE [--allow-insecure-http]");
    }
    println!("Exit codes: 0=ok 1=error 2=usage 3=validation 4=auth 5=transient 6=not-found");
}

fn execute(cmd: &str, opts: &mut Options) -> Result<Option<Value>> {
    let data = catalog()?;
    let ops = data["commands"]
        .as_array()
        .ok_or_else(|| failure("missing commands"))?;

    if opts.version || cmd == "version" {
        reject_extra_flags(&opts.flags)?;
        return Ok(Some(json!({
            "name": NAME,
            "version": env!("CARGO_PKG_VERSION"),
            "schema_version": "1",
            "standard": "agent-first-cli-2026"
        })));
    }

    let is_schema_cmd = cmd == "schema" || cmd.starts_with("schema ");
    let schema = is_schema_cmd || opts.describe;
    let path = cmd
        .strip_prefix("schema ")
        .unwrap_or(if cmd == "schema" { "" } else { cmd });

    if is_schema_cmd && path.is_empty() && !opts.help {
        let mut search: Option<String> = None;
        for (k, v) in &opts.flags {
            match k.as_str() {
                "limit" => {
                    opts.page = Some(
                        v.parse()
                            .map_err(|_| invalid_code("INVALID_LIMIT", "invalid --limit"))?,
                    );
                }
                "search" => {
                    search = Some(v.to_ascii_lowercase());
                }
                _ => return Err(usage("UNKNOWN_OPTION", &format!("unknown option --{k}"))),
            }
        }
        let items: Vec<_> = ops
            .iter()
            .filter(|op| match &search {
                None => true,
                Some(q) => {
                    string(&op["command"]).to_ascii_lowercase().contains(q)
                        || string(&op["summary"]).to_ascii_lowercase().contains(q)
                }
            })
            .map(|op| {
                json!({
                    "command": op["command"],
                    "summary": op["summary"],
                    "destructive": op["destructive"] == true
                })
            })
            .collect();
        return Ok(Some(json!(items)));
    }

    if path.is_empty() || opts.help {
        if !opts.help {
            reject_extra_flags(&opts.flags)?;
        }
        let list: Vec<_> = ops
            .iter()
            .filter(|op| {
                let name = string(&op["command"]);
                path.is_empty() || name == path || name.starts_with(&format!("{path} "))
            })
            .collect();
        if list.is_empty() {
            return Err(usage("UNKNOWN_COMMAND", "unknown command"));
        }
        print_help(&data, &list, path);
        return Ok(None);
    }

    let op = ops.iter().find(|o| o["command"] == path).ok_or_else(|| {
        if schema {
            not_found_err(
                "COMMAND_NOT_FOUND",
                &format!("unknown command '{path}', run {NAME} schema"),
            )
        } else {
            usage(
                "UNKNOWN_COMMAND",
                &format!("unknown command '{path}', run {NAME} schema"),
            )
        }
    })?;

    if schema {
        if is_schema_cmd {
            reject_extra_flags(&opts.flags)?;
        }
        return Ok(Some(descriptor(op, &data)));
    }

    if data["backend"] != "openapi"
        && (opts.auth.is_some() || opts.base.is_some() || opts.allow_insecure_http)
    {
        return Err(invalid("HTTP overrides only apply to OpenAPI"));
    }
    let params = input(op, opts)?;
    if op["destructive"] == true && !opts.dry && !opts.yes {
        return Err(invalid_code(
            "CONFIRMATION_REQUIRED",
            "destructive command requires --yes",
        ));
    }
    if opts.dry {
        let mut action = json!({
            "op": data["backend"],
            "command": path,
        });
        let mut plan = json!({
            "dry_run": true,
            "command": path,
            "backend": data["backend"],
            "params": params,
        });
        if data["backend"] == "openapi" {
            plan["method"] = op["method"].clone();
            plan["path"] = op["path"].clone();
            action["method"] = op["method"].clone();
            action["path"] = op["path"].clone();
        }
        plan["planned_actions"] = json!([action]);
        redact(&mut plan);
        return Ok(Some(plan));
    }
    if opts.verbose && !opts.quiet {
        eprintln!("[{NAME}] executing '{path}'");
    }
    let mut result = backend::run(&data, op, &params, opts)?;
    redact(&mut result);
    Ok(Some(result))
}

fn format_truncated_array(items: &[Value], max_bytes: usize, full_bytes: usize) -> String {
    let total = items.len();
    let hint = "Narrow --fields, reduce --page-size, or raise --max-bytes.";
    let mut kept = Vec::new();
    for item in items {
        kept.push(item.clone());
        let candidate = json!({
            "items": kept,
            "shown_items": kept.len(),
            "total": total,
            "truncated": true,
            "size_hint": { "max_bytes": max_bytes, "full_bytes": full_bytes },
            "recovery_hint": hint
        })
        .to_string();
        if candidate.len() > max_bytes {
            kept.pop();
            break;
        }
    }
    json!({
        "items": kept,
        "shown_items": kept.len(),
        "total": total,
        "truncated": true,
        "size_hint": { "max_bytes": max_bytes, "full_bytes": full_bytes },
        "recovery_hint": hint
    })
    .to_string()
}

fn output(mut v: Value, opts: &Options) -> Result<String> {
    if let Some(a) = v.as_array_mut() {
        let size = opts.page.unwrap_or(a.len());
        *a = std::mem::take(a)
            .into_iter()
            .skip(opts.offset)
            .take(size)
            .collect();
    }
    if let Some(fields) = &opts.fields {
        let wanted: Vec<&str> = fields
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .collect();
        if wanted.is_empty() {
            return Err(invalid_code(
                "INVALID_FIELD_MASK",
                "empty --fields selector",
            ));
        }
        if let Some(a) = v.as_array_mut() {
            if !a.is_empty() {
                for item in a.iter() {
                    if !item.is_object() {
                        return Err(invalid_code(
                            "INVALID_FIELD_MASK",
                            "field selection needs an object",
                        ));
                    }
                }
                for f in &wanted {
                    if !a
                        .iter()
                        .any(|item| item.as_object().is_some_and(|m| m.contains_key(*f)))
                    {
                        return Err(invalid_code(
                            "INVALID_FIELD_MASK",
                            &format!("unknown field '{f}'"),
                        ));
                    }
                }
                for item in a.iter_mut() {
                    if let Some(obj) = item.as_object_mut() {
                        obj.retain(|k, _| wanted.iter().any(|f| f == k));
                    }
                }
            }
        } else {
            let obj = v
                .as_object_mut()
                .ok_or_else(|| invalid_code("INVALID_FIELD_MASK", "field selection needs an object"))?;
            for f in &wanted {
                if !obj.contains_key(*f) {
                    return Err(invalid_code(
                        "INVALID_FIELD_MASK",
                        &format!("unknown field '{f}'"),
                    ));
                }
            }
            obj.retain(|k, _| wanted.iter().any(|f| f == k));
        }
    }

    if opts.format == OutputFormat::Ndjson {
        if let Some(items) = v.as_array() {
            if items.is_empty() {
                return Ok(json!({"items": [], "total": 0}).to_string());
            }
            let all_lines: Vec<String> = items.iter().map(Value::to_string).collect();
            let full = all_lines.join("\n");
            if let Some(max_bytes) = opts.bytes
                && !opts.full
                && full.len() > max_bytes
            {
                let mut lines = Vec::new();
                let mut used = 0usize;
                for line in &all_lines {
                    let next_len = if lines.is_empty() {
                        line.len()
                    } else {
                        used + 1 + line.len()
                    };
                    if next_len > max_bytes {
                        break;
                    }
                    used = next_len;
                    lines.push(line.clone());
                }
                let meta = json!({
                    "truncated": true,
                    "shown_items": lines.len(),
                    "total": items.len(),
                    "size_hint": { "max_bytes": max_bytes, "full_bytes": full.len() },
                    "recovery_hint": "Narrow --fields, reduce --page-size, or raise --max-bytes."
                })
                .to_string();
                lines.push(meta);
                return Ok(lines.join("\n"));
            }
            return Ok(full);
        }
    }

    let out = v.to_string();
    if let Some(max_bytes) = opts.bytes
        && !opts.full
        && out.len() > max_bytes
    {
        if let Some(items) = v.as_array() {
            return Ok(format_truncated_array(items, max_bytes, out.len()));
        }
        return Ok(json!({
            "truncated": true,
            "size_hint": { "max_bytes": max_bytes, "full_bytes": out.len() },
            "recovery_hint": "Narrow --fields or raise --max-bytes."
        })
        .to_string());
    }
    Ok(out)
}

fn start() -> Result<()> {
    let (cmd, mut opts) = parse(env::args().skip(1).collect())?;
    if let Some(v) = execute(&cmd, &mut opts)? {
        use std::io::Write;
        let _ = writeln!(std::io::stdout().lock(), "{}", output(v, &opts)?);
    }
    Ok(())
}

fn main() {
    if let Err(e) = start() {
        let mut err = json!({
            "type": format!("urn:{NAME}:error:{}", e.category),
            "code": e.code,
            "category": e.category,
            "message": e.message,
            "retryable": e.exit == 5,
            "retry_after_ms": if e.exit == 5 { Value::from(1000) } else { Value::Null },
            "recovery_hint": e.hint,
            "next_actions": e.next_actions,
        });
        if let Some(details) = e.details {
            err["details"] = details;
        }
        eprintln!("{}", json!({ "ok": false, "error": err }));
        std::process::exit(e.exit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_a_valid_contract() {
        let data = catalog().unwrap();
        let ops = data["commands"].as_array().unwrap();
        assert!(!ops.is_empty());
        for op in ops {
            jsonschema::validator_for(&op["input_schema"]).unwrap();
            let cmd = string(&op["command"]);
            let desc = execute(&format!("schema {cmd}"), &mut Options::default())
                .unwrap()
                .unwrap();
            assert_eq!(desc["command"], cmd);
            assert!(desc["annotations"].is_object());
            assert!(desc["exit_codes"].is_object());
            assert!(desc["output_schema"].is_object());
            let mut opts = Options::default();
            opts.flags.insert("unknown!flag".into(), "x".into());
            assert!(input(op, &opts).is_err());
        }
    }

    #[test]
    fn fields_and_secrets() {
        let mut v = json!([{"token":"secret","id":1}]);
        redact(&mut v);
        assert_eq!(v[0]["token"], "[REDACTED]");
        assert_eq!(
            output(
                v,
                &Options {
                    fields: Some(" id ".into()),
                    ..Default::default()
                }
            )
            .unwrap(),
            r#"[{"id":1}]"#
        );
    }

    #[test]
    fn ndjson_and_progressive_truncation() {
        let data = json!([
            {"command": "a", "summary": "first item"},
            {"command": "b", "summary": "second item"},
            {"command": "c", "summary": "third item"}
        ]);
        let ndjson = output(
            data.clone(),
            &Options {
                format: OutputFormat::Ndjson,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ndjson.lines().count(), 3);
        let trunc: Value = serde_json::from_str(
            &output(
                data,
                &Options {
                    bytes: Some(80),
                    ..Default::default()
                },
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(trunc["truncated"], true);
        assert_eq!(trunc["size_hint"]["max_bytes"], 80);
        assert!(trunc["recovery_hint"].is_string());
    }

    #[test]
    fn unknown_flags_and_missing_schema_fail_loud() {
        let (cmd, mut opts) = parse(vec!["--unknown=1".into()]).unwrap();
        let err = execute(&cmd, &mut opts).unwrap_err();
        assert_eq!(err.exit, 2);
        assert_eq!(err.code, "UNKNOWN_OPTION");

        let (cmd, mut opts) = parse(vec!["schema".into(), "nonexistent-probe-999".into()]).unwrap();
        let err = execute(&cmd, &mut opts).unwrap_err();
        assert_eq!(err.exit, 6);
        assert_eq!(err.code, "COMMAND_NOT_FOUND");
    }

    #[test]
    fn version_flag_and_schema_search() {
        let (cmd, mut opts) = parse(vec!["--version".into()]).unwrap();
        let v = execute(&cmd, &mut opts).unwrap().unwrap();
        assert_eq!(v["schema_version"], "1");
        assert_eq!(v["standard"], "agent-first-cli-2026");

        let (cmd, mut opts) = parse(vec![
            "schema".into(),
            "--search".into(),
            "zzzz_no_match_99999".into(),
        ])
        .unwrap();
        let empty = execute(&cmd, &mut opts).unwrap().unwrap();
        assert_eq!(empty, json!([]));
    }
}
