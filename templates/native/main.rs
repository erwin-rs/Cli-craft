#![forbid(unsafe_code)]
mod backend;
mod secrets;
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
    retry_after_ms: Option<u64>,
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
            retry_after_ms: None,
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
const REDACTED: &str = "[REDACTED]";

/// Split `nextPageToken`, `next_page_token` and `Next-Page-Token` into the same words.
fn words(key: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut previous_lower = false;
    for c in key.chars() {
        if !c.is_alphanumeric() {
            previous_lower = false;
            out.push(String::new());
            continue;
        }
        if out.is_empty() || (c.is_uppercase() && previous_lower) {
            out.push(String::new());
        }
        previous_lower = c.is_lowercase() || c.is_numeric();
        if let Some(word) = out.last_mut() {
            word.extend(c.to_lowercase());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

/// Field names that hold credentials. A pagination token, an issue `key` or a token
/// counter is data that the caller needs, so those never match.
fn is_secret_name(key: &str) -> bool {
    let words = words(key);
    let Some(last) = words.last().map(String::as_str) else {
        return false;
    };
    let previous = words.len().checked_sub(2).map_or("", |i| words[i].as_str());
    match last {
        "token" => !words.iter().any(|w| {
            matches!(
                w.as_str(),
                "page" | "next" | "prev" | "previous" | "sync" | "continuation" | "cursor"
                    | "pagination" | "resume" | "start" | "end" | "stop" | "position" | "change"
            )
        }),
        "secret" | "secrets" | "password" | "passwords" | "passwd" | "passphrase"
        | "authorization" | "credential" | "credentials" | "cookie" | "cookies" | "apikey"
        | "secretkey" | "privatekey" | "accesstoken" | "refreshtoken" | "idtoken"
        | "clientsecret" | "authtoken" | "bearer" => true,
        "key" => [
            "api", "secret", "private", "access", "signing", "encryption", "master", "service",
            "subscription", "auth",
        ]
        .iter()
        .any(|kind| previous.ends_with(kind)),
        _ => false,
    }
}


/// Hide credentials inside a text: JSON, `NAME=value` and `Label: value` lines, URLs with a
/// password and tokens with a well-known prefix. None when there is nothing to hide.
fn redact_text(s: &str) -> Option<String> {
    if s.starts_with(['{', '[']) && let Ok(mut inner) = serde_json::from_str::<Value>(s) {
        let before = inner.clone();
        redact(&mut inner);
        return (inner != before).then(|| {
            if s.contains('\n') {
                serde_json::to_string_pretty(&inner).unwrap_or_default()
            } else {
                inner.to_string()
            }
        });
    }
    let hidden = hide_query(s);
    let mut changed = hidden.is_some();
    let lines: Vec<String> = hidden
        .as_deref()
        .unwrap_or(s)
        .split('\n')
        .map(|line| {
            let clean = redact_line(line);
            changed |= clean.is_some();
            clean.unwrap_or_else(|| line.to_owned())
        })
        .collect();
    let text = lines.join("\n");
    match hide_known(&text) {
        Some(clean) => Some(clean),
        None => changed.then_some(text),
    }
}

fn redact_line(s: &str) -> Option<String> {
    if s.len() > 4096 {
        return None;
    }
    if let Some((name, value)) = s.split_once('=')
        && !value.trim().is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && (is_secret_name(name)
            || words(name).last().is_some_and(|w| matches!(w.as_str(), "pass" | "pwd")))
    {
        // Keep the quotes, so that code stays valid.
        let quote = value.chars().next().filter(|q| "\"'".contains(*q) && value.len() > 1 && value.ends_with(*q));
        let quote = quote.map(String::from).unwrap_or_default();
        return Some(format!("{name}={quote}{REDACTED}{quote}"));
    }
    if let Some((scheme, rest)) = s.split_once("://")
        && let Some(host) = rest.split(['/', '?', '#']).next()
        && let Some((login, _)) = host.rsplit_once('@')
        && let Some((user, password)) = login.split_once(':')
        && !password.is_empty()
    {
        return Some(format!("{scheme}://{user}:{REDACTED}{}", &rest[login.len()..]));
    }
    // `**Client Secret:** abc123`, `- api_key: abc123` or `| Access token | abc123 |`.
    let markup = |c: char| c.is_whitespace() || "*_`|#>-\"'".contains(c);
    let start = s.len() - s.trim_start_matches(markup).len();
    let end = start + s[start..].find([':', '=', '|'])?;
    let label = s[start..end].trim_matches(markup);
    if label.split_whitespace().count() > 4 || !is_secret_name(label) {
        return None;
    }
    let tail = &s[end + 1..];
    let mut from = end + 1 + tail.len() - tail.trim_start_matches(markup).len();
    for scheme in ["Bearer ", "Basic "] {
        if s[from..].starts_with(scheme) {
            from += scheme.len();
        }
    }
    let value = s[from..]
        .split(|c: char| c.is_whitespace() || "`|\"',;*".contains(c))
        .next()?;
    let credential = value.len() >= 8
        && (value.bytes().any(|b| b.is_ascii_digit()) || value.len() >= 20)
        && !value.starts_with(['/', '~', '['])
        && !value.contains("://")
        && !value.contains(['(', ')', '{', '}', '<', '>', '$'])
        && !value.contains("env.");
    credential.then(|| format!("{}{REDACTED}{}", &s[..from], &s[from + value.len()..]))
}

/// Hide credentials in the query of a URL: `https://host/?access_token=...`.
fn hide_query(text: &str) -> Option<String> {
    if !text.contains("://") {
        return None;
    }
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(at) = rest.find(['?', '&']) {
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        let end = rest
            .find(|c: char| c.is_whitespace() || "&#\"'`<>)".contains(c))
            .unwrap_or(rest.len());
        if let Some((name, value)) = rest[..end].split_once('=')
            && value.len() >= 6
            && is_secret_name(name)
        {
            out.push_str(&format!("{name}={REDACTED}"));
            rest = &rest[end..];
            changed = true;
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// Hide tokens that announce themselves, such as `ghp_...`, anywhere in a text.
fn hide_known(text: &str) -> Option<String> {
    let part = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
    let known = |t: &str| {
        let digit = t.bytes().any(|b| b.is_ascii_digit());
        let upper = t.bytes().any(|b| b.is_ascii_uppercase());
        let one_of = |list: &[&str]| list.iter().any(|p| t.starts_with(p));
        t.len() >= 20
            && digit
            && (one_of(&["ghp_", "gho_", "ghu_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-"])
                || upper && one_of(&["sk-", "AIza", "APP_USR-"])
                || t.starts_with("eyJ") && t.matches('.').count() == 2
                || t.len() == 20 && t.starts_with("AKIA") && !t.contains(['-', '_', '.'])
                || t.strip_prefix("TEST-").is_some_and(|r| {
                    r.bytes().take_while(u8::is_ascii_digit).count() >= 10
                }))
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut at = 0;
    while let Some(skip) = text[at..].find(part) {
        let start = at + skip;
        let len = text[start..].find(|c| !part(c)).unwrap_or(text.len() - start);
        at = start + len;
        if known(text[start..at].trim_end_matches('.')) {
            out.push_str(&text[copied..start]);
            out.push_str(REDACTED);
            copied = at;
        }
    }
    (copied > 0).then(|| out + &text[copied..])
}

/// Replace credential strings. Numbers, booleans, identifiers and the shape stay intact.
fn redact(v: &mut Value) {
    fn walk(v: &mut Value, inside_secret: bool) {
        match v {
            Value::Object(map) => {
                // `{"name": "Authorization", "value": "..."}`
                let names_secret = ["name", "key", "header"]
                    .iter()
                    .any(|k| map.get(*k).and_then(Value::as_str).is_some_and(is_secret_name));
                if names_secret
                    && let Some(Value::String(value)) = map.get_mut("value")
                    && !value.is_empty()
                {
                    *value = REDACTED.to_owned();
                }
                for (key, item) in map {
                    let name = key.to_ascii_lowercase();
                    let holder = inside_secret && matches!(name.as_str(), "value" | "data" | "raw");
                    if (is_secret_name(key) || holder) && item.is_string() {
                        if item.as_str().is_some_and(|s| !s.is_empty()) {
                            *item = json!(REDACTED);
                        }
                    } else {
                        walk(item, inside_secret || is_secret_name(key));
                    }
                }
            }

            Value::Array(items) => {
                for item in items {
                    if inside_secret && item.is_string() {
                        *item = json!(REDACTED);
                    } else {
                        walk(item, inside_secret);
                    }
                }
            }
            Value::String(s) => {
                if let Some(clean) = redact_text(s) {
                    *s = clean;
                }
            }
            _ => {}
        }
    }
    walk(v, false);
}

/// Remove the exact credentials used by this call wherever the backend echoes them.
#[allow(dead_code)]
fn scrub(text: &str, secrets: &[String]) -> String {
    secrets.iter().fold(text.to_owned(), |out, secret| {
        if secret.len() >= 6 {
            out.replace(secret.as_str(), REDACTED)
        } else if out == *secret {
            REDACTED.to_owned()
        } else {
            out
        }
    })
}
#[allow(dead_code)]
fn scrub_value(v: &mut Value, secrets: &[String]) {
    match v {
        Value::String(s) => *s = scrub(s, secrets),
        Value::Array(items) => items.iter_mut().for_each(|x| scrub_value(x, secrets)),
        Value::Object(map) => map.values_mut().for_each(|x| scrub_value(x, secrets)),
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
    flags: BTreeMap<String, Vec<Option<String>>>,
    headers: Vec<(String, String)>,
    rest: Vec<String>,
    words: Vec<String>,
    dry: bool,
    yes: bool,
    help: bool,
    version: bool,
    describe: bool,
    verbose: bool,
    quiet: bool,
    full: bool,
    allow_insecure_http: bool,
    trust_base_url: bool,
    show_secrets: bool,
    unwrap: bool,
    session: Option<String>,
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
    let mut iter = args.into_iter().peekable();
    while let Some(arg) = iter.next() {
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        let mut value = || {
            inline
                .map(String::from)
                
                // Leave the next option in place: `--archived --dry-run` must stay a preview.
                .or_else(|| iter.next_if(|v| !v.starts_with("--")))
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
                    | "--trust-base-url"
                    | "--show-secrets"
                    | "--unwrap"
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
                        )
                        .with_hint("Use json or ndjson. To pass --format to a wrapped program, write it after --."));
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
            "--trust-base-url" => opts.trust_base_url = true,
            "--show-secrets" => opts.show_secrets = true,
            "--unwrap" => opts.unwrap = true,
            "--keep-session" => opts.session = Some(value()?),
            "--http-header" => {
                let raw = value()?;
                let (name, text) = raw
                    .split_once([':', '='])
                    .map(|(n, t)| (n.trim(), t.trim()))
                    .filter(|(n, _)| !n.is_empty())
                    .ok_or_else(|| invalid("expected --http-header 'Name: value'"))?;
                opts.headers.push((name.to_owned(), text.to_owned()));
            }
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
                let given = value().ok();
                opts.flags
                    .entry(key[2..].to_string())
                    .or_default()
                    .push(given);
            }
            _ if key.starts_with('-') => {
                return Err(usage("UNKNOWN_OPTION", &format!("unknown option {key}")));
            }
            _ => cmd.push(arg),
        }
    }
    let name = cmd.join(" ");
    opts.words = cmd;
    Ok((name, opts))
}

fn reject_extra_flags(flags: &BTreeMap<String, Vec<Option<String>>>) -> Result<()> {
    if let Some(first) = flags.keys().next() {
        return Err(usage(
            "UNKNOWN_OPTION",
            &format!("unknown option --{first}"),
        ));
    }
    Ok(())
}

/// Read `@file` for structured input. Plain strings keep a literal leading `@`.
fn structured(raw: &str, what: &str) -> Result<Value> {
    let text = match raw.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|_| invalid(&format!("cannot read {what} from file '{path}'")))?,
        None => raw.to_owned(),
    };
    serde_json::from_str(&text).map_err(|_| invalid(&format!("expected JSON for {what}")))
}

fn accepts(schema: &Value, kind: &str) -> bool {
    schema["type"] == kind
        || schema["type"]
            .as_array()
            .is_some_and(|a| a.contains(&json!(kind)))
}

/// The options of `anyOf` or `oneOf`.
fn alternatives(schema: &Value) -> Vec<&Value> {
    ["anyOf", "oneOf"]
        .iter()
        .flat_map(|key| schema[*key].as_array().into_iter().flatten())
        .collect()
}

fn typed(raw: &str, schema: &Value, flag: &str) -> Result<Value> {
    if accepts(schema, "string") {
        return Ok(json!(raw));
    }
    if schema["type"].is_null() {
        if raw.starts_with('@') && raw.len() > 1 {
            return structured(raw, &format!("--{flag}"));
        }
        let parsed = serde_json::from_str(raw).unwrap_or_else(|_| json!(raw));
        // `123` is a text when the alternatives are text or null.
        let kinds = alternatives(schema);
        let fits = kinds.is_empty()
            || kinds.iter().any(|part| match &parsed {
                Value::Null => accepts(part, "null"),
                Value::Bool(_) => accepts(part, "boolean"),
                Value::Number(_) => accepts(part, "number") || accepts(part, "integer"),
                Value::String(_) => accepts(part, "string"),
                Value::Array(_) => accepts(part, "array"),
                Value::Object(_) => accepts(part, "object"),
            } || part["type"].is_null());
        let text = kinds.iter().any(|part| accepts(part, "string"));
        return Ok(if !fits && text { json!(raw) } else { parsed });
    }
    if accepts(schema, "object") || accepts(schema, "array") {
        return structured(raw, &format!("--{flag}"));
    }
    serde_json::from_str(raw)
        .map_err(|_| invalid(&format!("--{flag} expects {}", schema["type"])))
}

/// Schemas that describe the JSON body: itself, shared types and `allOf` parts.
fn body_parts(op: &Value) -> Vec<&Value> {
    fn walk<'a>(root: &'a Value, node: &'a Value, depth: u8, out: &mut Vec<&'a Value>) {
        if depth > 6 {
            return;
        }
        out.push(node);
        if let Some(name) = string(&node["$ref"]).strip_prefix("#/$defs/") {
            walk(root, &root["$defs"][name], depth + 1, out);
        }
        for part in node["allOf"].as_array().into_iter().flatten() {
            walk(root, part, depth + 1, out);
        }
    }
    let mut out = vec![];
    let root = &op["input_schema"];
    walk(root, &root["properties"]["body"], 0, &mut out);
    out
}

/// A flag points to a parameter, or to `/body/FIELD` inside a JSON body.
fn flag_schema<'a>(op: &'a Value, key: &str) -> &'a Value {
    let Some(field) = key.strip_prefix("/body/") else {
        return &op["input_schema"]["properties"][key];
    };
    let field = field.replace("~1", "/").replace("~0", "~");
    body_parts(op)
        .into_iter()
        .find_map(|part| part["properties"].get(&field))
        .unwrap_or(&Value::Null)
}

fn flag_value(values: &[Option<String>], schema: &Value, flag: &str) -> Result<Value> {
    let missing = || {
        usage(
            "MISSING_VALUE",
            &format!("missing value for --{flag} (use = for values starting with --)"),
        )
    };
    if let [single] = values {
        return match single {
            None if accepts(schema, "boolean") => Ok(json!(true)),
            None => Err(missing()),
            // One plain word is enough for a list with one entry.
            Some(raw) if accepts(schema, "array") && !raw.trim_start().starts_with(['[', '@']) => {
                Ok(json!([typed(raw, &schema["items"], flag)?]))
            }
            Some(raw) => typed(raw, schema, flag),
        };
    }
    let list = [schema]
        .into_iter()
        .chain(alternatives(schema))
        .find(|part| accepts(part, "array"));
    let Some(list) = list else {
        return Err(invalid_code(
            "DUPLICATE_OPTION",
            &format!("--{flag} accepts one value"),
        ));
    };
    values
        .iter()
        .map(|raw| typed(raw.as_deref().ok_or_else(missing)?, &list["items"], flag))
        .collect::<Result<Vec<_>>>()
        .map(Value::Array)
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
    // A wrapped program receives the original input, not parameters of this client.
    let mut params = if opts.stdin && op["passthrough"] == true {
        json!({})
    } else if opts.stdin {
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
        structured(s, "--params")?
    } else {
        json!({})
    };
    if !params.is_object() {
        return Err(invalid("expected a JSON object"));
    }
    for (flag, values) in &opts.flags {
        let key = op["flags"]
            .get(flag)
            .and_then(Value::as_str)
            .ok_or_else(|| {
                let error = usage("UNKNOWN_OPTION", &format!("unknown option --{flag}"));
                if op["passthrough"] != true {
                    return error;
                }
                let name = string(&op["command"]);
                error.with_hint(&format!(
                    "Options of the original program go after --: {NAME} {name} -- --{flag}"
                ))
            })?;
        let schema = flag_schema(op, key);
        let value = flag_value(values, schema, flag)?;
        match key.strip_prefix("/body/") {
            Some(field) => {
                if params["body"].is_null() {
                    params["body"] = json!({});
                }
                let body = params["body"]
                    .as_object_mut()
                    .ok_or_else(|| invalid("body flags need a JSON object in --body"))?;
                body.insert(field.replace("~1", "/").replace("~0", "~"), value);
            }
            None => params[key] = value,
        }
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
        use jsonschema::error::ValidationErrorKind as Kind;
        // Never quote the value: it may be a credential.
        let reason = match &e.kind {
            Kind::Required { property } => {
                let name = string(property);
                let place = e.instance_path.to_string();
                let key = match place.strip_prefix("/body") {
                    Some(inner) => format!("/body{inner}/{name}"),
                    None if place.is_empty() => name.to_owned(),
                    None => format!("{place}/{name}"),
                };
                let flag = op["flags"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .find(|(_, target)| **target == key)
                    .map_or(String::new(), |(flag, _)| format!(" (--{flag})"));
                format!("missing '{name}'{flag}")
            }
            Kind::AdditionalProperties { unexpected } => {
                format!("unknown parameter '{}'", unexpected.join("', '"))
            }
            Kind::Enum { options } => {
                let list: String = options.to_string().chars().take(300).collect();
                format!("expected one of {list}")
            }
            _ => e.schema_path.to_string(),
        };
        return Err(invalid(&format!(
            "invalid input at '{}': {reason} — run {NAME} schema {}",
            e.instance_path,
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
    let method = op["method"].as_str();
    // An undeclared effect stays null. Claiming "false" would tell an agent that it is safe.
    let read_only = match op["annotations"]["readOnlyHint"].as_bool() {
        Some(hint) => json!(hint),
        None if method.is_some() => json!(matches!(method, Some("GET" | "HEAD" | "OPTIONS"))),
        None if destructive => json!(false),
        None => Value::Null,
    };
    let idempotent = match op["annotations"]["idempotentHint"].as_bool() {
        Some(hint) => json!(hint),
        None if method.is_some() => json!(matches!(
            method,
            Some("GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE")
        )),
        None => Value::Null,
    };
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
            "destructive": op["destructive"],
            "idempotent": idempotent,
            "open_world": open_world,
            "requires_confirmation": destructive,
        },
        "input_schema": op["input_schema"],
        "output_schema": {
            "type": ["object", "array", "string", "number", "boolean", "null"],
            "description": "JSON result returned by the backend. Credential fields read [REDACTED]; use --show-secrets with --result-file to keep them in a private file."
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
        "destructive": op["destructive"],
        "passthrough": op["passthrough"] == true,
    });
    out["native_supported"] = json!(native_allowed(&data["backend"], op));
    out["capture_bytes"] = json!(capture_bytes());
    out["deadline_ms"] = json!(op["timeout_ms"].as_u64().unwrap_or(30000));
    if data["backend"] == "openapi" {
        out["auth_env_supported"] = json!(true);
        out["security"] = op["security"].clone();
        out["base_url"] = op["base"].clone();
    }

    for (key, name) in [
        ("confirm_with", "requires_confirmation_with"),
        ("read_with", "reads_only_with"),
    ] {
        if op[key].is_array() {
            out[name] = op[key].clone();
        }
    }
    if op["description"].is_string() {
        out["description"] = op["description"].clone();
    }
    if op["passthrough"] == true {
        let name = op["backend_command"]
            .as_str()
            .unwrap_or(string(&op["command"]));
        let reviewed: serde_json::Map<String, Value> = data["effects"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(path, _)| {
                op["command"] == "run"
                    || path.starts_with('-')
                    || **path == name
                    || path.starts_with(&format!("{name} "))
            })
            .map(|(path, confirm)| (path.clone(), confirm.clone()))
            .collect();
        if !reviewed.is_empty() {
            out["requires_confirmation_by_subcommand"] = Value::Object(reviewed);
        }
    }
    for key in ["output_fields", "files", "guard"] {
        if !op[key].is_null() {
            out[key] = op[key].clone();
        }
    }
    out
}


/// Direct streams only make sense when the backend is a program and takes free arguments.
fn native_allowed(backend: &Value, op: &Value) -> bool {
    op["passthrough"] == true
        && (backend == "cli" || backend == "app" || op["binary"].is_string())
}

fn print_help(data: &Value, list: &[&Value], path: &str) {
    println!(
        "{NAME} <command> [options]\n  schema [command]    Inspect commands and typed flags (--search, --limit, --fields)\n  version             Show version and schema metadata"
    );
    for op in list {
        println!("  {:20} {}", string(&op["command"]), string(&op["summary"]));
        if path == string(&op["command"]) {
            for line in string(&op["description"]).lines() {
                println!("    {line}");
            }
            if let Some(flags) = op["flags"].as_object() {
                for (f, key) in flags {
                    let k = string(key);
                    let owners = match k.strip_prefix("/body/") {
                        Some(_) => body_parts(op),
                        None => vec![&op["input_schema"]],
                    };
                    let name = json!(k.strip_prefix("/body/").unwrap_or(k));
                    let required = owners.iter().any(|owner| {
                        owner["required"]
                            .as_array()
                            .is_some_and(|r| r.contains(&name))
                    });
                    let schema = flag_schema(op, k);
                    let kind = match &schema["type"] {
                        Value::Null => {
                            let mut kinds: Vec<&str> = alternatives(schema)
                                .iter()
                                .filter_map(|part| part["type"].as_str())
                                .filter(|kind| *kind != "null")
                                .collect();
                            kinds.dedup();
                            if kinds.is_empty() { "json".to_owned() } else { kinds.join("|") }
                        }
                        Value::Array(many) => {
                            many.iter().map(text).collect::<Vec<_>>().join("|")
                        }
                        one => text(one),
                    };
                    let about: String = string(&schema["description"])
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(100)
                        .collect();
                    println!(
                        "    --{f} <{kind}>{} {about}",
                        if required { " required" } else { "" }
                    );
                }
            }
            if op["passthrough"] == true {
                println!("    -- <backend arguments>");
                if data["backend"] == "cli" && op["command"] != "run" {
                    let name = op["backend_command"].as_str().unwrap_or(string(&op["command"]));
                    println!("    Help of the program: {NAME} run -- {name} --help");
                }
            }
        }
    }
    println!(
        "Options: --json --format json|ndjson --describe --params JSON --stdin --dry-run --yes --fields a,b --page-size N --offset N --items-path /items --max-bytes N --capture-bytes N --result-file FILE --show-secrets --deadline-ms MS --native --verbose --quiet"
    );
    if data["backend"] == "openapi" {
        println!("HTTP: --base-url URL --auth-env VARIABLE --http-header 'Name: value' [--trust-base-url] [--allow-insecure-http]");
    }
    if data["backend"] == "mcp" {
        println!("MCP: --unwrap prints the text content as plain JSON");
        if !data["profile"]["command"].is_null() {
            println!("     --keep-session NAME keeps the server open, so the next call finds the same state");
        }
    }
    println!("Exit codes: 0=ok 1=error 2=usage 3=validation 4=auth 5=transient 6=not-found");
}

const SCHEMA_LIST_MAX: usize = 100;
const SCHEMA_PAGE: usize = 50;



/// Collect references such as `taskId`, also inside JSON text. A caller needs them to follow
/// an action that already happened, even when the rest of the answer does not fit.
fn identifiers(v: &Value, depth: u8, out: &mut serde_json::Map<String, Value>) {
    if depth > 6 || out.len() >= 6 {
        return;
    }
    match v {
        Value::Object(map) => {
            for (key, item) in map {
                let short = item.is_number() || item.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128);
                let names_it = words(key)
                    .last()
                    .is_some_and(|w| matches!(w.as_str(), "id" | "uuid" | "sid" | "guid"));
                if short && names_it && !is_secret_name(key) {
                    out.entry(key.clone()).or_insert_with(|| item.clone());
                } else {
                    identifiers(item, depth + 1, out);
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .take(3)
            .for_each(|item| identifiers(item, depth + 1, out)),
        Value::String(text) if text.trim_start().starts_with('{') => {
            if let Ok(inner) = serde_json::from_str(text) {
                identifiers(&inner, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn describes(op: &Value, word: &str) -> bool {
    string(&op["command"]).to_ascii_lowercase().contains(word)
        || ["summary", "description"]
            .iter()
            .any(|key| string(&op[*key]).to_ascii_lowercase().contains(word))
}

/// Accept `issues create`, `issues/create` and `issues_create` for `issues-create`.
fn resolve<'a>(ops: &'a [Value], name: &str) -> Option<&'a Value> {
    let plain = |s: &str| s.to_ascii_lowercase().replace([' ', '_', '/', '.'], "-");
    ops.iter().find(|op| op["command"] == name).or_else(|| {
        let wanted = plain(name);
        let mut same = ops
            .iter()
            .filter(|op| plain(string(&op["command"])) == wanted);
        same.next().filter(|_| same.next().is_none())
    })
}


fn unknown_command(ops: &[Value], path: &str, schema: bool) -> CliError {
    let message = format!("unknown command '{path}', run {NAME} schema");
    let error = if schema {
        not_found_err("COMMAND_NOT_FOUND", &message)
    } else {
        usage("UNKNOWN_COMMAND", &message)
    };
    let options = similar(ops, path);
    if options.is_empty() {
        return error.with_hint(&format!("Search with '{NAME} schema --search TEXT'."));
    }
    error
        .with_hint(&format!(
            "Did you mean {}? Search with '{NAME} schema --search TEXT'.",
            options.join(", ")
        ))
        .with_details(json!({ "similar": options }))
}

/// Commands that share most words with an unknown name, allowing for small typos.
fn similar(ops: &[Value], name: &str) -> Vec<String> {
    let names: Vec<Vec<String>> = ops.iter().map(|op| words(string(&op["command"]))).collect();
    // A word shared by most commands, such as a prefix, says nothing.
    let telling = |w: &String| {
        w.len() > 2 && names.iter().filter(|n| n.contains(w)).count() * 2 <= ops.len().max(4)
    };
    let mut asked = words(name);
    if asked.iter().any(telling) {
        asked.retain(telling);
    }
    let mut found: Vec<(usize, usize, &str)> = ops
        .iter()
        .zip(&names)
        .filter_map(|(op, parts)| {
            let command = string(&op["command"]);
            let score: usize = asked
                .iter()
                .filter(|w| w.len() > 2)
                .map(|w| {
                    if parts.contains(w) {
                        4
                    } else if parts.iter().any(|p| typo(p, w)) {
                        3
                    } else {
                        usize::from(describes(op, w.trim_end_matches('s')))
                    }
                })
                .sum();
            (score > 0).then_some((score, command.len(), command))
        })
        .collect();
    found.sort_by_key(|(score, len, _)| (std::cmp::Reverse(*score), *len));
    found
        .iter()
        .take(5)
        .map(|(_, _, command)| (*command).to_owned())
        .collect()
}

/// At most one edit apart, two in long words, or one is the start of the other.
fn typo(a: &str, b: &str) -> bool {
    if a.len().min(b.len()) > 3 && (a.starts_with(b) || b.starts_with(a)) {
        return true;
    }
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    let longest = a.len().max(b.len());
    longest > 2 && row[b.len()] <= if longest > 5 { 2 } else { 1 }
}

/// Possible subcommands in forwarded text. The word after an option may be its value or the
/// command itself, as in `-s info object delete`, so both readings are returned.
fn readings(rest: &[String]) -> Vec<Vec<&str>> {
    let mut all: Vec<Vec<&str>> = vec![vec![]];
    let mut after_option = false;
    for arg in rest {
        if all.iter().all(|words| words.len() >= 4) {
            break;
        }
        if arg.starts_with('-') {
            after_option = arg != "--" && !arg.contains('=');
            continue;
        }
        let without = after_option.then(|| all.clone());
        for words in all.iter_mut().filter(|words| words.len() < 4) {
            words.push(arg);
        }
        all.extend(without.into_iter().flatten());
        all.sort_unstable();
        all.dedup();
        if all.len() > 2000 {
            return vec![];
        }
        after_option = false;
    }
    all
}

/// Effect of a command: true asks for --yes, false was reviewed as a read, None is unknown.
///
/// Passthrough commands forward free text, so look at the subcommand that the backend will
/// receive. `effects` holds reviewed paths such as "network ls".
fn effect(data: &Value, op: &Value, rest: &[String]) -> Option<bool> {
    let declared = op["destructive"].as_bool();
    if op["passthrough"] != true {
        return declared;
    }
    let forwarder = matches!(string(&op["command"]), "run" | "backend-help");
    let own: Vec<&str> = if forwarder {
        vec![]
    } else {
        let original = op["backend_command"].as_str();
        original
            .unwrap_or(string(&op["command"]))
            .split_whitespace()
            .collect()
    };
    let reviewed = data["effects"].as_object();
    let options = rest.iter().any(|a| a.starts_with('-'));
    // `backend-help network rm` only prints a text.
    if op["command"] == "backend-help" && !options {
        return Some(false);
    }
    let other = reviewed.and_then(|r| r.get("*")).and_then(Value::as_bool);
    // The program alone may open a window or a paid session.
    if op["command"] == "run" && rest.is_empty() {
        return other.or(declared);
    }
    let readings = readings(rest);
    // More interpretations than we can check, or an option that may consume the only command.
    if readings.is_empty()
        || (op["command"] == "run"
            && other.or(declared) == Some(true)
            && readings.iter().any(Vec::is_empty)
            && !rest.iter().any(|s| matches!(s.as_str(), "--help" | "-h" | "--version" | "-V")))
    {
        return Some(true);
    }
    // An option can decide the effect, everywhere (`-p`) or in one subcommand (`api -X`).
    let by_option = |wanted: bool| {
        reviewed.into_iter().flatten().any(|(key, confirm)| {
            let (path, option) = match key.split_once(" -") {
                Some((path, option)) => (path, &key[key.len() - option.len() - 1..]),
                None => ("", key.as_str()),
            };
            option.starts_with('-')
                && confirm == wanted
                && rest.iter().enumerate().any(|(i, arg)| {
                    // To free something, the option must not be the value of the previous one.
                    let value = i > 0 && rest[i - 1].starts_with('-') && !rest[i - 1].contains('=');
                    if wanted { uses(arg, option) } else { arg == option && !value }
                })
                && (path.is_empty()
                    || readings.iter().any(|words| {
                        let full: Vec<&str> = own.iter().chain(words).copied().collect();
                        // A rule of a group does not free a subcommand that needs --yes.
                        let depth = path.split(' ').count();
                        let stricter = (depth + 1..=full.len()).any(|n| {
                            let deeper = full[..n].join(" ");
                            reviewed.and_then(|r| r.get(&deeper)) == Some(&json!(true))
                        });
                        format!("{} ", full.join(" ")).starts_with(&format!("{path} "))
                            && (wanted || !stricter)
                    }))
        })
    };
    if options && by_option(true) {
        return Some(true);
    }
    // `plugin uninstall --help`: a complete command without operands only prints its help.
    if let [words @ .., last] = rest
        && matches!(last.as_str(), "--help" | "-h")
        && words.iter().all(|w| !w.starts_with('-'))
    {
        let mut full = own.clone();
        full.extend(words.iter().map(String::as_str));
        let full = full.join(" ");
        let listed = data["commands"].as_array().into_iter().flatten().any(|c| {
            c["command"] != "run" && (c["command"] == *full || c["backend_command"] == *full)
        });
        if listed || reviewed.is_some_and(|r| r.contains_key(&full)) {
            return Some(false);
        }
    }
    // `exp run --estimate` was reviewed as a read. Only trust it when nothing is ambiguous.
    if options && readings.len() == 1 && by_option(false) {
        return Some(false);
    }
    // Outer None: the first word is not a command of the program.
    let judge = |words: &[&str]| -> Option<Option<bool>> {
        for n in (1..=words.len().min(4)).rev() {
            let known = reviewed.and_then(|r| r.get(&words[..n].join(" ")));
            if let Some(confirm) = known.and_then(Value::as_bool) {
                // What follows a reviewed read is a value: `lib search reset`.
                return Some(Some(confirm));
            }
        }
        if !forwarder && op["annotations"]["readOnlyHint"] == true {
            return Some(Some(false));
        }
        if guarded(op, &words[own.len()..]) {
            return Some(Some(true));
        }
        if !forwarder {
            return Some(declared);
        }
        let first = *words.first()?;
        let commands = data["commands"].as_array().into_iter().flatten();
        let listed = commands
            // A typed command of a manifest only shares its name with a word of the program.
            .filter(|c| c["passthrough"] == true)
            .filter(|c| c["command"] != "run" && c["command"] != "backend-help")
            .find(|c| c["command"] == first || c["backend_command"] == first);
        if let Some(command) = listed {
            return Some(command["destructive"].as_bool());
        }
        let head = format!("{first} ");
        reviewed
            .into_iter()
            .flatten()
            .any(|(path, _)| path.starts_with(&head))
            .then_some(None)
    };
    let mut verdicts = vec![];
    for words in readings {
        let full: Vec<&str> = own.iter().copied().chain(words).collect();
        if !full.is_empty() {
            verdicts.push(judge(&full));
        }
    }
    // The most careful reading wins.
    for verdict in [Some(Some(true)), Some(None), Some(Some(false))] {
        if verdicts.contains(&verdict) {
            return verdict.flatten();
        }
    }
    if verdicts.is_empty() {
        return declared;
    }
    // "*" is the reviewed answer for words that are not a command of the program.
    if other.is_some() {
        return other;
    }
    // In a reviewed client, an unrecognized command behind options is not known to be safe.
    if reviewed.is_some() && rest.first().is_some_and(|a| a.starts_with('-')) {
        return Some(true);
    }
    declared
}

/// True when an argument is this option: `--out=x` for `--out`, `-Xvalue` or `-iX` for `-X`.
fn uses(arg: &str, option: &str) -> bool {
    if option.len() == 2 && !arg.starts_with("--") {
        let letter = &option[1..];
        return arg.strip_prefix('-').is_some_and(|cluster| {
            cluster.split('=').next().is_some_and(|flags| flags.contains(letter))
        });
    }
    arg.strip_prefix(option)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with('='))
}

/// Verbs that discard data, as the first words after the known part of a command.
/// `datapack-remove` counts as `remove`.
fn guarded(op: &Value, words: &[&str]) -> bool {
    op["guard"].as_array().is_some_and(|list| {
        words.iter().take(2).any(|word| {
            list.iter()
                .filter_map(Value::as_str)
                .any(|verb| *word == verb || word.split('-').any(|part| part == verb))
        })
    })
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
            let v = match v.as_slice() {
                [Some(one)] => one,
                _ => return Err(usage("MISSING_VALUE", &format!("--{k} takes one value"))),
            };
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

                Some(q) => q.split_whitespace().all(|word| {
                    let name = op["backend_command"].as_str().unwrap_or(string(&op["command"]));
                    describes(op, word)
                        || data["effects"].as_object().into_iter().flatten().any(|(path, _)| {
                            path.strip_prefix(name)
                                .is_some_and(|sub| sub.starts_with(' ') && sub.contains(word))
                        })
                }),
            })
            .map(|op| {
                json!({
                    "command": op["command"],
                    "summary": op["summary"],
                    "destructive": op["destructive"]
                })
            })
            .collect();
        // A large catalog would flood the caller's context, so page it unless asked otherwise.
        if items.len() > SCHEMA_LIST_MAX
            && opts.page.is_none()
            && !opts.full
            && opts.format == OutputFormat::Json
            && opts.items_path.is_none()
        {
            let start = opts.offset.min(items.len());
            let shown: Vec<_> = items.iter().skip(start).take(SCHEMA_PAGE).collect();
            let next = start + shown.len();
            let page = json!({
                "truncated": next < items.len(),
                "total": items.len(),
                "shown_items": shown.len(),
                "next_offset": if next < items.len() { json!(next) } else { Value::Null },
                "recovery_hint": "Filter with --search TEXT, continue with --offset N, or pass --full.",
                "items": shown,
            });
            opts.offset = 0;
            opts.items_path = Some("/items".into());
            return Ok(Some(page));
        }
        return Ok(Some(json!(items)));
    }



    let mut named = resolve(ops, path);
    // `network ls` means `network -- ls` when the program has its own subcommands.
    if named.is_none() && !schema {
        // The original words: one of them may be a file name with spaces.
        let given = std::mem::take(&mut opts.words);
        for n in (1..given.len()).rev() {
            let owner = resolve(ops, &given[..n].join(" "));
            if let Some(op) = owner.filter(|op| op["passthrough"] == true) {
                let mut rest = given[n..].to_vec();
                rest.append(&mut opts.rest);
                // `memories list --help` is the help of the original program.
                if std::mem::take(&mut opts.help) {
                    rest.push("--help".into());
                }
                opts.rest = rest;
                named = Some(op);
                break;
            }
        }
    }
    let path = named.map_or(path, |op| string(&op["command"]));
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
            return Err(unknown_command(ops, path, false));
        }
        print_help(&data, &list, path);
        return Ok(None);
    }

    let op = named.ok_or_else(|| unknown_command(ops, path, schema))?;

    if schema {
        if is_schema_cmd {
            reject_extra_flags(&opts.flags)?;
        }
        return Ok(Some(descriptor(op, &data)));
    }


    if op["native"] == true && !opts.dry {
        opts.native = true;
    }
    if data["backend"] != "openapi"
        && (opts.auth.is_some()
            || opts.base.is_some()
            || opts.allow_insecure_http
            || opts.trust_base_url
            || !opts.headers.is_empty())
    {
        return Err(invalid("HTTP overrides only apply to OpenAPI"));
    }
    if opts.unwrap && data["backend"] != "mcp" {
        return Err(invalid("--unwrap only applies to MCP results"));
    }
    if opts.session.is_some() && (data["profile"]["command"].is_null() || op["builtin"] == "sessions") {
        return Err(invalid("--keep-session only applies to local MCP servers"));
    }
    if opts.native

        && (!native_allowed(&data["backend"], op)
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

    if let Some(file) = data["secrets_file"].as_str() {
        let declared = op["security"].as_array().into_iter().flatten();
        let mut names: Vec<String> = declared
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(|s| s["env"].as_str().map(str::to_owned))
            .collect();
        let headers = data["profile"]["header_env"].as_object();
        names.extend(headers.into_iter().flatten().map(|(_, v)| text(v)));
        secrets::configure(file, names);
    }
    let params = input(op, opts)?;
    if opts.session.is_some() || op["builtin"] == "sessions" {
        if !cfg!(unix) {
            return Err(invalid("persistent MCP sessions require Linux or macOS"));
        }
        if let Some(name) = opts.session.as_deref().or_else(|| params["stop"].as_str())
            && (!(1..=32).contains(&name.len())
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        {
            return Err(invalid_code("INVALID_SESSION_NAME", "use 1 to 32 letters, digits, '-' or '_'"));
        }
    }
    let known = effect(&data, op, &opts.rest);
    // Reviewed parameters: "confirm_with": ["cancel"], "read_with": [{"param":"action","value":"get"}]
    let rules = |list: &str| op[list].as_array().cloned().unwrap_or_default();
    let param = |rule: &Value| rule["param"].as_str().unwrap_or(string(rule)).to_owned();
    let applies = |rule: &Value| {
        let key = param(rule);
        let value = if key.starts_with('/') { params.pointer(&key) } else { params.get(&key) };
        match (value, rule["value"].as_str()) {
            (Some(value), Some(wanted)) => text(value) == wanted,
            (Some(value), None) => !value.is_null() && *value != json!(false),
            _ => false,
        }
    };
    let freed: Vec<String> = rules("read_with").iter().filter(|r| applies(r)).map(param).collect();
    let harmless = !freed.is_empty();
    // A reviewed value also frees its own parameter: `--method` asks, `--method=GET` does not.
    let by_param = rules("confirm_with")
        .iter()
        .any(|rule| applies(rule) && (rule["value"].is_string() || !freed.contains(&param(rule))));
    let confirm = by_param || known == Some(true) && !harmless;
    if confirm && !opts.dry && !opts.yes {
        return Err(invalid_code(
            "CONFIRMATION_REQUIRED",
            "this command may change or delete data and requires --yes",
        )
        .with_hint("Preview it with --dry-run. Add --yes only when the user authorized this exact action."));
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
        // Resolve the real request, so a plan fails for the same reasons as the call.
        let mut extra = backend::plan(&data, op, &params, opts)?;
        let hidden: Vec<String> = params
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| {
                is_secret_name(key)
                    || *key == "value" && words(string(&op["command"])).iter().any(|w| is_secret_name(w))
            })
            .filter_map(|(_, value)| value.as_str().map(str::to_owned))
            .collect();
        scrub_value(&mut plan["params"], &hidden);
        scrub_value(&mut extra, &hidden);
        for (key, value) in extra.as_object().into_iter().flatten() {
            plan[key] = value.clone();
        }
        plan["requires_confirmation"] = json!(confirm);
        plan["native"] = json!(opts.native);
        plan["planned_actions"] = json!([action]);
        redact(&mut plan);
        // Filters describe the future answer, not this plan.
        opts.page = None;
        opts.offset = 0;
        opts.items_path = None;
        if opts.fields.as_deref().is_some_and(|fields| {
            fields.split(',').any(|f| plan.get(f.trim()).is_none())
        }) {
            opts.fields = None;
        }
        return Ok(Some(plan));
    }
    if opts.verbose && !opts.quiet {
        eprintln!("[{NAME}] executing '{path}'");
    }

    let reviewed_read = harmless || op["passthrough"] == true && known == Some(false);
    let may_write = confirm
        || !(reviewed_read
            || matches!(op["method"].as_str(), Some("GET" | "HEAD" | "OPTIONS"))
            || op["annotations"]["readOnlyHint"] == true);
    if may_write && !opts.full && opts.bytes.is_some_and(|n| n < 64) {
        return Err(invalid_code(
            "OUTPUT_BUDGET_TOO_SMALL",
            "Allow at least 64 bytes for the operation receipt.",
        ));
    }

    let mut result = backend::run(&data, op, &params, opts).map_err(|mut e| {
        if e.exit == 1 && may_write {
            e.hint = "The action may have been applied. Check its state before trying again.".into();
        }
        if e.exit == 5 && may_write {
            e.retryable = false;
            e.retry_after_ms = None;
            e.hint =
                "Outcome uncertain. Check operation status before retrying or changing transport."
                    .into();
        }
        e
    })?;
    if !opts.show_secrets {
        redact(&mut result);
    }
    if may_write {
        let mut receipt = json!({"backend_succeeded":true,"retryable":false});
        if let Some(id) = result
            .get("id")
            .filter(|v| v.is_number() || v.as_str().is_some_and(|s| s.len() <= 128))
        {

            receipt["id"] = id.clone();
        }
        let mut others = serde_json::Map::new();
        identifiers(&result, 0, &mut others);
        if receipt["id"] != Value::Null {
            others.shift_remove("id");
        }
        if !others.is_empty() {
            receipt["ids"] = Value::Object(others);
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
/// Bytes of a non-text response, written unchanged by --result-file.
static RAW: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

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
    let mut more = None;
    if let Some(a) = v.as_array_mut() {
        let size = opts.page.unwrap_or(a.len());
        let next = opts.offset.saturating_add(size);
        if next < a.len() {
            more = Some((a.len(), next));
        }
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
        // Say that the page is not everything, unless the backend already uses these names.
        if let Some((total, next)) = more
            && let Some(map) = v.as_object_mut()
        {
            for (key, value) in [
                ("truncated", json!(true)),
                ("total", json!(total)),
                ("next_offset", json!(next)),
            ] {
                map.entry(key).or_insert(value);
            }
        }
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

        for key in ["ids", "id"] {
            if short.to_string().len() >= limit
                && let Some(map) = short.as_object_mut()
            {
                map.shift_remove(key);
            }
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
    // Keep part of the list that the caller asked for, not only the notice.
    let mut found = None;
    if let Some(items) = path.and_then(|p| v.pointer(p)).filter(|i| i.is_array()) {
        v = items.clone();
    } else if let Some((key, items)) = v
        .as_object()
        .and_then(|map| map.iter().max_by_key(|(_, value)| value.to_string().len()))
        .filter(|(_, value)| value.as_array().is_some_and(|a| a.len() > 1))
    {
        found = Some(format!("/{}", key.replace('~', "~0").replace('/', "~1")));
        v = items.clone();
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
    if let Some(pointer) = found {
        meta["recovery_hint"] = json!(format!("Continue with --items-path {pointer} --offset N."));
    }
    // Plain text: keep the beginning.
    if let Some((key, text)) = ["stdout", "text", "result"]
        .iter()
        .find_map(|key| Some((*key, v.get(*key)?.as_str()?)))
    {
        let mut size = text.len().min(limit);
        while size > 0 {
            while !text.is_char_boundary(size) {
                size -= 1;
            }
            let mut candidate = meta.clone();
            candidate[key] = json!(text[..size]);
            if candidate.to_string().len() < limit {
                return Ok(candidate.to_string());
            }
            size = size * 9 / 10;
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
            if text.contains("\"shown_items\":0") && !items.is_empty() {
                let need = items[0].to_string().len() + 400;
                meta["shown_items"] = json!(0);
                meta["next_offset"] = json!(opts.offset);
                meta["recovery_hint"] = json!(format!("The next item does not fit. Use --max-bytes {need} or --result-file."));
                if let Some(map) = meta.as_object_mut() {
                    map.shift_remove("items");
                }
                if meta.to_string().len() < limit {
                    return Ok(meta.to_string());
                }
            }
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
    if opts.show_secrets && opts.result_file.is_none() {
        return Err(invalid_code(
            "SECRETS_NEED_A_FILE",
            "--show-secrets only writes to a private file, never to the terminal",
        )
        .with_hint("Add --result-file NEW_FILE."));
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
            let rendered = if let (Some(f), Some(raw)) = (file.as_mut(), RAW.get()) {
                f.write_all(raw)
                    .and_then(|_| f.sync_all())
                    .map_err(|_| failure("cannot save result"))?;
                json!({"saved":true,"bytes":raw.len(),"content_type":v["content_type"]}).to_string()
            } else if let Some(f) = file.as_mut() {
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
            "retry_after_ms": if e.retryable { json!(e.retry_after_ms.unwrap_or(1000)) } else { Value::Null },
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
            opts.flags.insert("unknown!flag".into(), vec![Some("x".into())]);
            assert!(input(op, &opts).is_err());
        }
    }

    #[test]
    fn fields_and_secrets() {
        let mut v = json!([{"token":"secret","id":1}]);
        redact(&mut v);
        assert_eq!(v[0]["token"], "[REDACTED]");
        let data = json!({
            "nextPageToken": "PAGE2", "next_page_token": "x", "key": "PROJ-1", "total_tokens": 30,
            "max_tokens": 5, "tokenizer": "bpe", "public_key": "ssh-rsa", "secrets": [{"name": "CI"}],
            "access_key_id": "AK", "cookie_policy": "strict", "accessToken": null
        });
        let mut same = data.clone();
        redact(&mut same);
        assert_eq!(same, data);

        let mut env = json!({"Env": ["DB_PASSWORD=x1", "DB_PASS=x2", "PATH=/bin", "URL=postgres://u:x3@h/db?a=b", "KEY=1"],
            "next": "https://h/x?token=1", "mail": "a@b.c"});
        redact(&mut env);
        assert_eq!(env, json!({"Env": ["DB_PASSWORD=[REDACTED]", "DB_PASS=[REDACTED]", "PATH=/bin", "URL=postgres://u:[REDACTED]@h/db?a=b", "KEY=1"],
            "next": "https://h/x?token=1", "mail": "a@b.c"}));
        let mut hidden = json!({
            "accessToken": "a", "client_secret": "b", "x-api-key": "c", "credentials": {"user": "u", "password": "d"},
            "cookies": [{"name": "sid", "value": "e"}], "Authorization": "f", "secret_access_key": "g"
        });
        redact(&mut hidden);
        assert_eq!(hidden["cookies"][0]["name"], "sid");
        assert_eq!(hidden["credentials"]["user"], "u");
        for secret in ["a", "b", "c", "d", "e", "f", "g"] {
            assert!(!hidden.to_string().contains(&format!("\"{secret}\"")));
        }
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
    fn credentials_hide_inside_text() {
        let fake = "Zz9".repeat(9);
        for (text, seen) in [
            (format!("## App\n**Client Secret:** `{fake}`\nName: demo"), "Name: demo"),
            (format!("| Access Token | {fake} |"), "Access Token"),
            (format!("MP_CLIENT_SECRET={fake}\nMODE=test"), "MODE=test"),
            (format!("  - api_key: \"{fake}\""), "api_key"),
            (format!("Authorization: Bearer {fake}"), "Bearer"),
            (format!("login with ghp_{fake} now"), "now"),
            (format!("eyJ{fake}.eyJ{fake}.{fake}, ok"), ", ok"),
            (format!("{{\"token\":\"{fake}\",\"n\":1}}"), "\"n\":1"),
            (format!("key APP_USR-{fake}."), "key"),
            (format!("see https://a.b/c?x=1&access_token={fake}#d"), "?x=1&access_token="),
            (format!("[{{\"name\":\"Authorization\",\"value\":\"{fake}\"}}]"), "Authorization"),
        ] {
            let clean = redact_text(&text).unwrap_or_else(|| panic!("nothing hidden in {text}"));
            assert!(!clean.contains(&fake) && clean.contains(seen) && clean.contains(REDACTED), "{clean}");
        }
        for text in [
            "Token: none", "next_page_token: abc12345678", "Password: required", "The API key: see /docs/keys2",
            "token = getToken(user1)", "total_tokens: 12345678", "a\nb: c", "task-12345678901234567890", "{\"a\":1}",
            "sk-learn-is-a-python-library-2", "secret: https://example.com/a1", "https://a.b/?page_token=abcdef123&q=token", "Password: ${DB_PASS1}",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    #[test]
    fn typos_find_the_command() {
        let ops: Vec<Value> = ["browser-navigate", "browser-click", "browser-fill", "browser-pdf", "browser-type"]
            .iter()
            .map(|c| json!({"command": c, "summary": "browser action"}))
            .collect();
        assert_eq!(similar(&ops, "browser-navegate"), ["browser-navigate"]);
        assert_eq!(similar(&ops, "clik"), ["browser-click"]);
        assert!(similar(&ops, "zzz").is_empty());
    }

    #[test]
    fn effects_survive_options_in_any_place() {
        let guard = json!(["rm", "delete"]);
        let data = json!({
            "effects": {"object -f": true, "object create --plan": false, "object --dry": false, "-X": true, "info": false, "object delete": true, "object list": false, "search": false, "net": true, "net ls": false},
            "commands": [
                {"command": "run", "passthrough": true, "guard": guard},
                {"command": "object", "passthrough": true, "guard": guard},
                {"command": "volume", "passthrough": true, "guard": guard},
                {"command": "net", "passthrough": true, "destructive": true, "guard": guard},
                {"command": "rm", "passthrough": true, "destructive": true, "guard": guard}
            ]
        });
        let ask = |n: usize, line: &str| {
            let rest: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            effect(&data, &data["commands"][n], &rest)
        };
        for line in [
            "-s info object delete X", "object delete X", "--a 1 --b 2 object delete X", "-v rm x",
            "-c default volume rm x",             "--timeout 5 net attach", "-q unknown thing", "object list -fvalue", "info -iXPOST", "-XPUT info", "volume old-rm x", "--json net", "volume --driver d rm x",
        ] {
            assert_eq!(ask(0, line), Some(true), "{line}");
        }
        let many = "object list --a 1 --b 2 --c 3 --d 4 --e 5 --f 6 --g 7 --h 8 --i 9";
        assert_eq!(ask(0, many), Some(false));
        for line in ["-s info object list", "info", "--json object list", "-c prod net ls", "search delete", "info --deep", "info -f a", "--fast info", "object create x --plan", "object create x --dry"] {
            assert_eq!(ask(0, line), Some(false), "{line}");
        }
        for line in ["object delete --help", "net -h"] {
            assert_eq!(ask(0, line), Some(false), "{line}");
        }
        for line in ["object delete X --help", "net --a --help", "object create x -d --plan", "object delete X --dry"] {
            assert_ne!(ask(0, line), Some(false), "{line}");
        }
        for line in ["-s X object create Y", "-s info object create Y", "object create Y", "other", "--version", "", "volume ls"] {
            assert_eq!(ask(0, line), None, "{line}");
        }
        assert_eq!(ask(1, "--mode fast delete X"), Some(true));
        assert_eq!(ask(1, "--mode fast list"), None, "`fast` could be the subcommand");
        assert_eq!(ask(1, "--mode=fast list"), Some(false));
        assert_eq!(ask(2, "--driver d rm x"), Some(true));
        assert_eq!(ask(3, "--format json ls"), Some(true), "`json` could be the subcommand");
        assert_eq!(ask(3, "--format=json ls"), Some(false));
    }

    #[test]
    fn receipts_keep_references_inside_text() {
        let mut found = serde_json::Map::new();
        let reply = json!({"content": [{"type": "text", "text": "{\"code\":200,\"data\":{\"taskId\":\"t-9\",\"idle\":true}}"}], "order": {"order_id": 5}});
        identifiers(&reply, 0, &mut found);
        assert_eq!(Value::Object(found), json!({"taskId": "t-9", "order_id": 5}));
    }

    #[test]
    fn flags_follow_the_declared_type() {
        let word = |s: &str| vec![Some(s.to_owned())];
        let list = json!({"type":"array","items":{"type":"integer"}});
        assert_eq!(flag_value(&[Some("1".into()), Some("2".into())], &list, "n").unwrap(), json!([1, 2]));
        assert_eq!(flag_value(&word("7"), &list, "n").unwrap(), json!([7]));
        assert_eq!(flag_value(&word("[3]"), &list, "n").unwrap(), json!([3]));
        assert_eq!(flag_value(&[None], &json!({"type":"boolean"}), "b").unwrap(), json!(true));
        assert_eq!(flag_value(&word("@me"), &json!({"type":"string"}), "s").unwrap(), json!("@me"));
        assert!(flag_value(&[None], &json!({"type":"string"}), "s").is_err());
        assert!(flag_value(&[Some("1".into()), Some("2".into())], &json!({"type":"integer"}), "n").is_err());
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
    fn an_option_without_value_never_hides_the_next_one() {
        let line = |s: &str| parse(s.split(' ').map(str::to_owned).collect()).unwrap();
        let (cmd, opts) = line("make --loud --dry-run --yes --name x --quick");
        assert!(cmd == "make" && opts.dry && opts.yes);
        assert_eq!(opts.flags["loud"], vec![None]);
        assert_eq!(opts.flags["quick"], vec![None]);
        assert_eq!(opts.flags["name"], vec![Some("x".to_owned())]);
        assert!(parse(vec!["--fields".into(), "--dry-run".into()]).is_err());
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
