#![forbid(unsafe_code)]
mod backend;
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, io::Read};

const NAME: &str = env!("CARGO_PKG_NAME");

#[derive(Debug)]
struct CliError {
    exit: i32,
    retryable: bool,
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
            retryable: exit==5,
            code: code.to_owned(),
            category,
            message: message.to_owned(),
            hint: match exit {
                4=>"Check credentials, permissions and account scope.".into(),
                5=>"Inspect the backend and retry a safe read with backoff or a longer --deadline-ms.".into(),
                6=>"Check the backend executable, resource identifier and path.".into(),
                _=>format!("Run '{NAME} schema' or '{NAME} --help' to inspect valid usage."),
            },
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
    native: bool,
    deadline: Option<u64>,
    items_path: Option<String>,
    result_file: Option<String>,
    completion: Option<Value>,
    capture: Option<usize>,
}
impl Options {
    #[allow(dead_code)]
    fn timeout(&self, op: &Value) -> std::time::Duration {
        std::time::Duration::from_millis(
            self.deadline
                .or_else(|| op["timeout_ms"].as_u64())
                .unwrap_or(30000),
        )
    }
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
                    | "--native"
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
            return Err(usage(
                "UNEXPECTED_VALUE",
                &format!("unexpected value for {key}"),
            ));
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
            "--native" => opts.native = true,
            "--deadline-ms" => {
                opts.deadline = Some(
                    value()?
                        .parse::<u64>()
                        .ok()
                        .filter(|n| (1..=86400000).contains(n))
                        .ok_or_else(|| invalid("expected --deadline-ms 1..86400000"))?,
                );
            }
            "--result-file" => opts.result_file = Some(value()?),
            "--items-path" => opts.items_path = Some(value()?),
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
            "--capture-bytes" => {
                opts.capture = Some(
                    value()?
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0 && *n < isize::MAX as usize)
                        .ok_or_else(|| invalid("expected a positive capture size"))?,
                );
            }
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
        return Err(usage(
            "UNKNOWN_OPTION",
            &format!("unknown option --{first}"),
        ));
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
                serde_json::from_str(raw).map_err(|_| invalid(&format!("--{flag} expects {ty}")))?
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
        return Err(invalid(&format!(
            "invalid input at '{}' ({}) — run {NAME} schema {}",
            e.instance_path,
            e.schema_path,
            string(&op["command"])
        ))
        .with_hint(&format!(
            "Inspect the command contract with '{NAME} schema {}'.",
            string(&op["command"])
        )));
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
        .unwrap_or(matches!(data["backend"].as_str(), Some("openapi" | "mcp")));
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
    out["native_supported"] = json!(data["backend"] == "cli" && op["passthrough"] == true);
    out["capture_bytes"] = json!(capture_bytes());
    out["deadline_ms"] = json!(op["timeout_ms"].as_u64().unwrap_or(30000));
    if data["backend"] == "openapi" {
        out["auth_env_supported"] = json!(true);
        out["security"] = op["security"].clone();
    }
    out
}

fn print_help(data: &Value, list: &[&Value], path: &str) {
    println!(
        "{NAME} <command> [options]\n  schema [command]    Inspect commands and typed flags (--search, --limit, --fields)\n  version             Show version and schema metadata"
    );
    for op in list {
        println!("  {:20} {}", string(&op["command"]), string(&op["summary"]));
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
        "Options: --json --format json|ndjson --describe --params JSON --stdin --dry-run --yes --fields a,b --page-size N --offset N --items-path /items --max-bytes N --capture-bytes N --result-file FILE --deadline-ms MS --native --verbose --quiet"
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
            "generator_version": data["generator_version"],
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
    if opts.native
        && (data["backend"] != "cli"
            || op["passthrough"] != true
            || opts.stdin
            || opts.deadline.is_some()
            || opts.bytes.is_some()
            || opts.result_file.is_some()
            || opts.items_path.is_some()
            || opts.fields.is_some()
            || opts.page.is_some()
            || opts.offset != 0
            || opts.format != OutputFormat::Json)
    {
        return Err(invalid(
            "--native requires a passthrough command without capture, deadline or output filters",
        ));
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
        plan["requires_confirmation"] = json!(op["destructive"] == true);
        plan["native"] = json!(opts.native);
        plan["planned_actions"] = json!([action]);
        redact(&mut plan);
        return Ok(Some(plan));
    }
    if opts.verbose && !opts.quiet {
        eprintln!("[{NAME}] executing '{path}'");
    }
    let may_write = op["destructive"] == true
        || !(matches!(op["method"].as_str(), Some("GET" | "HEAD" | "OPTIONS"))
            || op["annotations"]["readOnlyHint"] == true);
    if may_write && !opts.full && opts.bytes.is_some_and(|n| n < 64) {
        return Err(invalid_code(
            "OUTPUT_BUDGET_TOO_SMALL",
            "Allow at least 64 bytes for the operation receipt.",
        ));
    }
    let mut result = backend::run(&data, op, &params, opts).map_err(|mut e| {
        if e.exit == 5 && may_write {
            e.retryable = false;
            e.hint =
                "Outcome uncertain. Check operation status before retrying or changing transport."
                    .into();
        }
        e
    })?;
    redact(&mut result);
    if may_write {
        let mut receipt = json!({"backend_succeeded":true,"retryable":false});
        if let Some(id) = result
            .get("id")
            .filter(|v| v.is_number() || v.as_str().is_some_and(|s| s.len() <= 128))
        {
            receipt["id"] = id.clone();
        }
        opts.completion = Some(receipt);
    }
    Ok(Some(result))
}

// A standalone process performs one call. The MCP reader thread shares this limit.
static CAPTURE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
fn capture_bytes() -> usize {
    CAPTURE.get().copied().unwrap_or(16 * 1024 * 1024)
}

fn budget_error() -> CliError {
    invalid_code(
        "OUTPUT_BUDGET_TOO_SMALL",
        "cannot fit continuation metadata within --max-bytes",
    )
    .with_hint("Raise --max-bytes or use --result-file FILE.")
}
fn output(mut v: Value, opts: &Options) -> Result<String> {
    let path = opts.items_path.as_deref().or_else(|| {
        if (opts.page.is_some() || opts.offset != 0) && v["items"].is_array() {
            Some("/items")
        } else {
            None
        }
    });
    let mut envelope = None;
    if let Some(pointer) = path {
        if !pointer.starts_with('/') || !v.pointer(pointer).is_some_and(Value::is_array) {
            return Err(invalid("expected JSON pointer to a list for --items-path"));
        }
        let items = v.pointer_mut(pointer).unwrap().take();
        envelope = Some(std::mem::replace(&mut v, items));
    }
    if let Some(a) = v.as_array_mut() {
        let size = opts.page.unwrap_or(a.len());
        *a = std::mem::take(a)
            .into_iter()
            .skip(opts.offset)
            .take(size)
            .collect();
    } else if opts.page.is_some() || opts.offset != 0 {
        return Err(invalid(
            "pagination needs a list or --items-path /path/to/list",
        ));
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
            let obj = v.as_object_mut().ok_or_else(|| {
                invalid_code("INVALID_FIELD_MASK", "field selection needs an object")
            })?;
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

    if let Some(mut outer) = envelope {
        *outer.pointer_mut(path.unwrap()).unwrap() = v;
        v = outer;
    }
    let nd = opts.format == OutputFormat::Ndjson && v.is_array();
    let render = |value: &Value| {
        if nd && let Some(a) = value.as_array() {
            if a.is_empty() {
                return json!({"items":[],"total":0}).to_string();
            }
            return a
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
        }
        value.to_string()
    };
    let out = render(&v);
    let Some(limit) = opts.bytes.filter(|_| !opts.full) else {
        return Ok(out);
    };
    if out.len() < limit {
        return Ok(out);
    }
    if let Some(receipt) = &opts.completion {
        let mut short = receipt.clone();
        short["truncated"] = json!(true);
        if short.to_string().len() >= limit
            && let Some(map) = short.as_object_mut()
        {
            map.remove("id");
        }
        for key in [
            "cursor",
            "nextCursor",
            "next_cursor",
            "next",
            "nextPageToken",
        ] {
            if let Some(cursor) = v.get(key) {
                let mut candidate = short.clone();
                candidate[key] = cursor.clone();
                if candidate.to_string().len() < limit {
                    short = candidate;
                }
            }
        }
        return Ok(short.to_string());
    }
    let total = v.as_array().map(Vec::len);
    let mut meta = json!({"truncated":true,"size_hint":{"max_bytes":limit,"full_bytes":out.len()+1},"recovery_hint":"Raise --max-bytes or use --result-file."});
    if let Some(n) = total {
        meta["total"] = json!(n);
    }
    if let Some(obj) = v.as_object() {
        for k in [
            "cursor",
            "nextCursor",
            "next_cursor",
            "next",
            "nextPageToken",
            "pagination",
        ] {
            if let Some(value) = obj.get(k) {
                meta[k] = value.clone();
            }
        }
    }
    if let Some(items) = v.as_array() {
        let mut lo = 0;
        let mut hi = items.len();
        let mut best = None;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            meta["shown_items"] = json!(mid);
            meta["next_offset"] = json!(opts.offset.saturating_add(mid));
            let candidate = if nd {
                let mut lines = items[..mid]
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>();
                lines.push(meta.to_string());
                lines.join("\n")
            } else {
                meta["items"] = json!(items[..mid]);
                meta.to_string()
            };
            if candidate.len() < limit {
                best = Some(candidate);
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }
        if let Some(text) = best {
            return Ok(text);
        }
    }
    let map = meta.as_object_mut().unwrap();
    for k in ["items", "next_offset", "shown_items", "total"] {
        map.remove(k);
    }
    meta["recovery_hint"] = json!("Raise limit");
    meta["size_hint"] = json!({"max_bytes":limit});
    for key in ["recovery_hint", "size_hint"] {
        let text = meta.to_string();
        if text.len() < limit {
            return Ok(text);
        }
        meta.as_object_mut().unwrap().remove(key);
    }
    if meta.to_string().len() < limit {
        Ok(meta.to_string())
    } else {
        Err(budget_error())
    }
}

fn start() -> Result<()> {
    use std::io::Write;
    let (cmd, mut opts) = parse(env::args().skip(1).collect())?;
    if let Some(size) = opts.capture {
        if opts.native {
            return Err(invalid(
                "--native streams directly without a capture budget",
            ));
        }
        let _ = CAPTURE.set(size);
    }
    if !opts.full && opts.bytes.is_some_and(|n| n < 19) {
        return Err(budget_error());
    }
    if opts
        .fields
        .as_deref()
        .is_some_and(|s| s.split(',').all(|part| part.trim().is_empty()))
    {
        return Err(invalid_code(
            "INVALID_FIELD_MASK",
            "empty --fields selector",
        ));
    }
    if opts
        .items_path
        .as_deref()
        .is_some_and(|p| !p.starts_with('/'))
    {
        return Err(invalid("expected a JSON pointer starting with /"));
    }
    let mut file = None;
    if !opts.dry
        && !cmd.is_empty()
        && !opts.help
        && let Some(path) = &opts.result_file
    {
        if !opts.full && opts.bytes.is_some_and(|b| b < 64) {
            return Err(budget_error());
        }
        let mut open = std::fs::OpenOptions::new();
        open.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        file = Some(open.open(path).map_err(|_| {
            invalid_code("OUTPUT_PATH_EXISTS", "choose a new writable result path")
        })?);
    }
    let result: Result<()> = (|| {
        if let Some(v) = execute(&cmd, &mut opts)? {
            let rendered = if let Some(f) = file.as_mut() {
                let limit = opts.bytes.take();
                let data = output(v, &opts)?;
                writeln!(f, "{data}")
                    .and_then(|_| f.sync_all())
                    .map_err(|_| failure("cannot save result"))?;
                opts.bytes = limit;
                json!({"saved":true,"bytes":data.len()+1}).to_string()
            } else {
                output(v, &opts)?
            };
            file.take();
            writeln!(std::io::stdout().lock(), "{rendered}")
                .map_err(|_| failure("stdout write failed"))?;
        }
        Ok(())
    })();
    if result.is_err() && file.is_some() {
        drop(file);
        let _ = std::fs::remove_file(opts.result_file.unwrap());
    }
    result.map_err(|error| {
        let Some(mut receipt) = opts.completion else {
            return error;
        };
        receipt["cause"] = json!(error.code);
        let mut report = failure_code(
            "OUTPUT_AFTER_SUCCESS",
            "Backend succeeded but output processing failed.",
        )
        .with_hint("Do not repeat the operation. Reconcile its result using a read-only lookup.")
        .with_details(receipt);
        report.next_actions.clear();
        report
    })
}

fn main() {
    if let Err(e) = start() {
        let mut err = json!({
            "type": format!("urn:{NAME}:error:{}", e.category),
            "code": e.code,
            "category": e.category,
            "message": e.message,
            "retryable": e.retryable,
            "retry_after_ms": if e.retryable { Value::from(1000) } else { Value::Null },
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
        assert!(trunc.to_string().len() < 80);
        for format in [OutputFormat::Json, OutputFormat::Ndjson] {
            let big = json!(vec![json!({"id":123}); 1000]);
            let text = output(
                big,
                &Options {
                    bytes: Some(512),
                    format,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(text.len() < 512 && text.contains("truncated"));
        }
        assert!(
            output(
                json!([1, 2, 3]),
                &Options {
                    bytes: Some(1),
                    ..Default::default()
                }
            )
            .is_err()
        );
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
