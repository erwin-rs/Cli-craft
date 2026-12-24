//! Evidence first. Observe real responses and/or reverse-engineer local apps,
//! websites, and binaries via REA (https://github.com/morluto/rea), then compare
//! documentation afterwards. Discrepancies never overwrite observed facts.
use super::*;
use crate::env::{REA_REPO_URL, ReaInvocation};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, process::Command, time::Duration};

const MAX_OBSERVE_DEPTH: u8 = 48;

#[derive(Args, Debug)]
pub struct Research {
    /// API root, URL, local artifact, installation or other research subject
    target: String,
    /// New private investigation workspace
    #[arg(long)]
    output: PathBuf,
    /// Reviewed JSON array of observed API requests and responses
    #[arg(long)]
    observations: Option<PathBuf>,
    /// Fetch exactly this authorized GET path on the supplied API root. Repeatable.
    #[arg(long)]
    get: Vec<String>,
    /// Environment variable containing a bearer token for explicit GETs
    #[arg(long, requires = "get")]
    auth_env: Option<String>,
    /// Compare the observed surface against a local OpenAPI description afterwards
    #[arg(long)]
    docs: Option<PathBuf>,
    /// Run local REA (https://github.com/morluto/rea) reverse-engineering preset on a local artifact
    #[arg(long, value_enum, conflicts_with = "rea_cmd")]
    rea: Option<Provider>,
    /// Run any REA subcommand directly (e.g. inspect-artifact, analyze-javascript-application, inspect-dotnet)
    #[arg(long, conflicts_with = "rea")]
    rea_cmd: Option<String>,
    /// Extra arguments forwarded to REA (repeatable; use with --rea or --rea-cmd)
    #[arg(long)]
    rea_arg: Vec<String>,
    /// Local artifact path for REA when target is an API URL (defaults to target)
    #[arg(long)]
    rea_target: Option<PathBuf>,
    /// Import pre-collected REA JSON evidence captured via REA MCP or `npx -y rea-agents ... --json`
    #[arg(long)]
    rea_evidence: Option<PathBuf>,
}

#[derive(ValueEnum, Clone, Debug)]
enum Provider {
    /// General artifact, archive, PE/ELF/Mach-O, JAR, APK, or package inspection
    Artifact,
    /// JavaScript, TypeScript, web bundle, or Electron app analysis
    Javascript,
    /// Desktop application, IPC, and executable inspection
    Desktop,
    /// Local OpenAPI or API contract inspection
    Contract,
    /// Managed .NET assembly inspection
    Dotnet,
    /// JVM class / JAR member inspection
    Jvm,
    /// Android APK / DEX analysis
    Apk,
    /// Local SQLite database snapshot inspection
    Sqlite,
}

impl Provider {
    const fn subcommand(&self) -> &'static str {
        match self {
            Self::Artifact => "inspect-artifact",
            Self::Javascript => "analyze-javascript-application",
            Self::Desktop => "inspect-desktop-application",
            Self::Contract => "inspect-api-contract",
            Self::Dotnet => "inspect-dotnet",
            Self::Jvm => "inspect-jvm-members",
            Self::Apk => "analyze-apk",
            Self::Sqlite => "inspect-sqlite",
        }
    }

    const fn uses_detail_complete(&self) -> bool {
        matches!(self, Self::Javascript | Self::Desktop | Self::Contract)
    }
}

pub fn research(req: Research, dry: bool) -> Result<Value, AppError> {
    investigate(req, dry).map_err(|e| {
        map_error(
            e,
            "RESEARCH_FAILED",
            "Review inputs, REA availability (`cli-craft env check --for rea`) and the destination. Run `cli-craft research --help`.",
        )
    })
}

fn collect(req: &Research) -> Result<Vec<Value>> {
    let mut rows = match &req.observations {
        Some(path) => document(path)?
            .as_array()
            .context("observations must be an array")?
            .clone(),
        None => Vec::new(),
    };
    if !req.get.is_empty() {
        let agent = crate::core::http::build_agent(Duration::from_secs(30), 0);
        let base = req.target.trim_end_matches('/');
        let uri = base
            .parse::<ureq::http::Uri>()
            .context("invalid API root")?;
        ensure!(
            uri.host().is_some()
                && (uri.scheme_str() == Some("https")
                    || uri.scheme_str() == Some("http")
                        && matches!(uri.host(), Some("127.0.0.1" | "localhost" | "[::1]"))),
            "use HTTPS or loopback"
        );
        for path in &req.get {
            ensure!(
                path.starts_with('/')
                    && !path.starts_with("//")
                    && !path.contains(['?', '#', '@', '{', '}', '\\'])
                    && !path.contains(".."),
                "use a literal path without query, fragment or credentials"
            );
            let mut call = agent
                .get(format!("{base}{path}"))
                .header("Accept", "application/json");
            if let Some(key) = &req.auth_env {
                let value = std::env::var(key)
                    .ok()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        TypedError(AppError::auth(
                            "MISSING_AUTH_ENV",
                            format!("missing or empty auth environment variable '{key}'"),
                            "Export the bearer token variable before running cli-craft research.",
                        ))
                    })?;
                call = call.header("Authorization", format!("Bearer {value}"));
            }
            let mut reply = call.call().map_err(|_| {
                TypedError(AppError::transient(
                    "HTTP_TRANSPORT_FAILED",
                    format!("GET {path} failed, check connectivity and URL"),
                    "Verify the target URL and network connectivity, then retry.",
                ))
            })?;
            let status = reply.status().as_u16();
            let content_type = reply
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let body = reply
                .body_mut()
                .with_config()
                .limit(8 * 1024 * 1024)
                .read_to_vec()
                .context("response read failed")?;
            let value: Value = if body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap_or_else(|_| {
                    json!({
                        "_non_json": true,
                        "content_type": content_type,
                        "bytes": body.len(),
                    })
                })
            };
            rows.push(json!({"method":"GET","path":path,"status":status,"response":value}));
        }
    }
    Ok(rows)
}

type Shapes = BTreeMap<String, BTreeSet<String>>;
fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::String(_) => "string",
    }
}
fn pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}
fn observe(v: &Value, path: &str, s: &mut Shapes, depth: u8) {
    s.entry(path.into()).or_default().insert(kind(v).into());
    if depth >= MAX_OBSERVE_DEPTH {
        return;
    }
    match v {
        Value::Object(o) => {
            for (k, item) in o {
                observe(item, &format!("{path}/{}", pointer(k)), s, depth + 1)
            }
        }
        Value::Array(a) => {
            for item in a {
                observe(item, &format!("{path}/*"), s, depth + 1)
            }
        }
        _ => {}
    }
}
fn declared(v: &Value, path: &str, s: &mut Shapes, depth: u8) {
    if depth >= MAX_OBSERVE_DEPTH {
        return;
    }
    if let Some(ty) = v.get("type") {
        let types = ty
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(ty));
        for t in types.iter().filter_map(Value::as_str) {
            s.entry(path.into()).or_default().insert(t.into());
        }
    }
    if let Some(obj) = v["properties"].as_object() {
        for (k, item) in obj {
            declared(item, &format!("{path}/{}", pointer(k)), s, depth + 1)
        }
    }
    if let Some(item) = v.get("items") {
        declared(item, &format!("{path}/*"), s, depth + 1);
    }
}
fn merge_types(existing: Option<&Value>, new_ty: &str) -> Value {
    let mut set = BTreeSet::new();
    if let Some(val) = existing {
        if let Some(s) = val.as_str() {
            set.insert(s.to_string());
        } else if let Some(arr) = val.as_array() {
            for t in arr.iter().filter_map(Value::as_str) {
                set.insert(t.to_string());
            }
        }
    }
    set.insert(new_ty.to_string());
    if set.len() == 1 {
        json!(set.into_iter().next())
    } else {
        json!(set)
    }
}
fn merge_body_schema(existing: Option<Value>, sample: &Value, depth: u8) -> Value {
    let mut node = existing
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let sample_ty = kind(sample);
    let merged_ty = merge_types(node.get("type"), sample_ty);
    node.insert("type".to_string(), merged_ty);
    if depth >= 24 {
        return Value::Object(node);
    }
    match sample {
        Value::Object(map) => {
            let mut props = node
                .remove("properties")
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            for (k, v) in map {
                let prev = props.remove(k);
                props.insert(k.clone(), merge_body_schema(prev, v, depth + 1));
            }
            if !props.is_empty() {
                node.insert("properties".to_string(), Value::Object(props));
            }
        }
        Value::Array(items) => {
            let mut item_schema = node.remove("items");
            for item in items {
                item_schema = Some(merge_body_schema(item_schema, item, depth + 1));
            }
            if let Some(schema) = item_schema {
                node.insert("items".to_string(), schema);
            }
        }
        _ => {}
    }
    Value::Object(node)
}
fn api(req: &Research, rows: Vec<Value>) -> Result<(Value, Value)> {
    let mut draft = json!({"openapi":"3.1.0","info":{"title":"Observed API","version":"1"},"servers":[{"url":req.target}],"paths":{}});
    let mut shapes: BTreeMap<(String, String, String), Shapes> = BTreeMap::new();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut inputs: BTreeMap<(String, String, String, String), BTreeSet<String>> = BTreeMap::new();
    let mut body_schemas: BTreeMap<(String, String), Value> = BTreeMap::new();
    for row in rows {
        let path = row["path"].as_str().context("missing path")?;
        ensure!(
            path.starts_with('/') && !path.contains(['?', '#', '@']) && !path.contains(".."),
            "use sanitized route templates"
        );
        let method = row["method"]
            .as_str()
            .context("missing method")?
            .to_ascii_lowercase();
        ensure!(
            matches!(
                method.as_str(),
                "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
            ),
            "invalid HTTP method"
        );
        let status = row["status"]
            .as_u64()
            .filter(|s| (100..600).contains(s))
            .context("invalid status")?;
        let key = format!("{} {path}", method.to_ascii_uppercase());
        *counts.entry(format!("{key} {status}")).or_default() += 1;
        observe(
            row.get("response").context("missing response")?,
            "",
            shapes
                .entry((path.to_owned(), method.clone(), status.to_string()))
                .or_default(),
            0,
        );
        if !(200..300).contains(&status) {
            continue;
        }
        let op = &mut draft["paths"][path][&method];
        op["responses"][status.to_string()] = json!({"description":"Observed success"});
        if let Some(id) = row["operationId"].as_str() {
            ensure!(
                op.get("operationId").is_none_or(|v| v == id),
                "conflicting operationId"
            );
            op["operationId"] = json!(id);
        }
        for loc in ["query", "path_params"] {
            if let Some(obj) = row.get(loc) {
                for (k, v) in obj.as_object().context("invalid parameters")? {
                    ensure!(
                        !crate::core::security::is_secret_key(k),
                        "remove credentials from observations"
                    );
                    inputs
                        .entry((path.into(), method.clone(), loc.into(), k.clone()))
                        .or_default()
                        .insert(kind(v).into());
                }
            }
        }
        if let Some(v) = row.get("body") {
            let entry_key = (path.to_owned(), method.clone());
            let prev = body_schemas.remove(&entry_key);
            body_schemas.insert(entry_key, merge_body_schema(prev, v, 0));
        }
    }
    for ((path, method), body_schema) in body_schemas {
        let op = &mut draft["paths"][path][method.as_str()];
        op["requestBody"] = json!({"content":{"application/json":{"schema":body_schema}}});
    }
    for ((path, method, loc, key), types) in inputs {
        let op = &mut draft["paths"][path][method.as_str()];
        let ty = if types.len() == 1 {
            json!(types.first())
        } else {
            json!(types)
        };
        if op["parameters"].is_null() {
            op["parameters"] = json!([]);
        }
        let is_path = loc == "path_params";
        op["parameters"].as_array_mut().context("parameter map")?.push(json!({"name":key,"in":if is_path{"path"}else{"query"},"required":is_path,"schema":{"type":ty}}));
    }
    // Load docs only once the evidence-derived draft is complete.
    let docs = req.docs.as_deref().map(document).transpose()?;
    let mut records = vec![];
    let mut gaps = vec![];
    for ((path, method, status), observed) in shapes {
        let mut diff = vec![];
        if let Some(doc) = &docs {
            let op = &doc["paths"][&path][&method];
            let mut expected = Shapes::new();
            let resp = &op["responses"][&status];
            let reply = openapi::reference(doc, resp)?;
            let schema = &reply["content"]["application/json"]["schema"];
            if !schema.is_null() {
                let schema = openapi::Schemas::new(doc).copy(schema, 0)?;
                declared(&schema, "", &mut expected, 0);
            }
            if op.is_null() {
                diff.push(json!({"issue":"operation_absent_from_docs"}));
            } else if resp.is_null() {
                diff.push(json!({"issue":"status_absent_from_docs"}));
            }
            for (k, types) in &observed {
                if let Some(want) = expected.get(k) {
                    if types
                        .iter()
                        .any(|t| !want.contains(t) && !(t == "integer" && want.contains("number")))
                    {
                        diff.push(json!({"field":k,"issue":"type_mismatch","declared":want}));
                    }
                } else {
                    diff.push(json!({"field":k,"issue":"undocumented_shape"}));
                }
            }
            for k in expected.keys() {
                if !observed.contains_key(k) {
                    diff.push(json!({"field":k,"issue":"not_observed"}));
                }
            }
        }
        records.push(json!({"method":method,"path":path,"status":status,"shapes":observed,"differences":diff}));
    }
    if let Some(doc) = docs {
        for (p, item) in doc["paths"]
            .as_object()
            .context("missing documentation paths")?
        {
            for m in [
                "get", "post", "put", "patch", "delete", "head", "options", "trace",
            ] {
                if item.get(m).is_some() && draft["paths"][p][m].is_null() {
                    gaps.push(format!("{} {p}", m.to_uppercase()));
                }
            }
        }
    }
    Ok((
        draft,
        json!({"samples":counts,"records":records,"compared":req.docs.is_some(),"documented_without_success":gaps}),
    ))
}

fn validate_rea_subcommand(sub: &str) -> Result<()> {
    ensure!(
        !sub.is_empty()
            && sub.len() <= 80
            && sub.starts_with(|c: char| c.is_ascii_lowercase())
            && sub
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "invalid REA subcommand '{sub}': use lowercase kebab-case (e.g. inspect-artifact)"
    );
    Ok(())
}

fn push_unique_candidate(inventory: &mut Vec<Value>, id: String, source: &str) {
    if !id.is_empty() && !inventory.iter().any(|r| r["id"] == id) {
        inventory.push(json!({"id": id, "command": null, "source": source}));
    }
}

/// Extract callable exports, endpoints, routes, operations, symbols, and limitations
/// from any REA JSON evidence payload (`normalized_result` or direct structure).
fn extract_rea_candidates(evidence: &Value, inventory: &mut Vec<Value>) -> Value {
    let data = if evidence
        .get("normalized_result")
        .is_some_and(Value::is_object)
    {
        &evidence["normalized_result"]
    } else {
        evidence
    };

    let mut exports = BTreeSet::new();
    let mut endpoints = BTreeSet::new();
    let mut symbols = BTreeSet::new();

    if let Some(nodes) = data["graph"]["nodes"].as_array() {
        for node in nodes {
            if let Some(obs) = node["observations"].as_array() {
                for item in obs {
                    let p = &item["properties"];
                    if let (Some(module), Some(name), Some(_)) = (
                        p["module_path"].as_str(),
                        p["exported_name"].as_str(),
                        p.get("callable_id"),
                    ) {
                        exports.insert(format!("{module}#{name}"));
                    }
                    if let Some(url) = p["url"]
                        .as_str()
                        .or_else(|| p["endpoint"].as_str())
                        .or_else(|| p["route"].as_str())
                    {
                        let method = p["method"]
                            .as_str()
                            .map(str::to_ascii_uppercase)
                            .unwrap_or_else(|| "ENDPOINT".to_string());
                        endpoints.insert(format!("{method} {url}"));
                    }
                }
            }
        }
    }

    for id in exports {
        push_unique_candidate(inventory, id, "rea_export");
    }

    if let Some(ops) = data["operations"].as_array() {
        for op in ops {
            let method = op["method"].as_str().unwrap_or("OP").to_ascii_uppercase();
            let path = op["path"]
                .as_str()
                .or_else(|| op["url"].as_str())
                .unwrap_or("");
            if !path.is_empty() {
                push_unique_candidate(inventory, format!("{method} {path}"), "rea_contract");
            }
        }
    }

    for key in ["endpoints", "routes"] {
        if let Some(arr) = data[key].as_array() {
            for item in arr {
                if let Some(s) = item.as_str() {
                    endpoints.insert(s.to_string());
                } else if let Some(obj) = item.as_object() {
                    let path = obj
                        .get("path")
                        .or_else(|| obj.get("url"))
                        .or_else(|| obj.get("route"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !path.is_empty() {
                        let method = obj
                            .get("method")
                            .and_then(Value::as_str)
                            .map(str::to_ascii_uppercase)
                            .unwrap_or_else(|| "ENDPOINT".to_string());
                        endpoints.insert(format!("{method} {path}"));
                    }
                }
            }
        }
    }
    for ep in endpoints {
        push_unique_candidate(inventory, ep, "rea_endpoint");
    }

    for key in ["exports", "methods", "commands", "symbols"] {
        if let Some(arr) = data[key].as_array() {
            for item in arr.iter().take(256) {
                if let Some(s) = item.as_str() {
                    symbols.insert(s.to_string());
                } else if let Some(name) = item["name"]
                    .as_str()
                    .or_else(|| item["full_name"].as_str())
                    .or_else(|| item["signature"].as_str())
                {
                    symbols.insert(name.to_string());
                }
            }
        }
    }
    for sym in symbols {
        push_unique_candidate(inventory, sym, "rea_symbol");
    }

    let limitations = data
        .get("limitations")
        .or_else(|| evidence.get("limitations"))
        .cloned()
        .unwrap_or(Value::Null);
    let unknowns = data
        .get("unknowns")
        .or_else(|| evidence.get("unknowns"))
        .cloned()
        .unwrap_or(Value::Null);

    json!({
        "evidence_id": evidence["evidence_id"],
        "artifact_format": data.get("artifact_format").cloned().unwrap_or(Value::Null),
        "limitations": limitations,
        "unknowns": unknowns,
    })
}

fn run_rea_command(
    sub: &str,
    detail_complete: bool,
    target_path: &Path,
    extra_args: &[String],
) -> Result<(Vec<u8>, &'static str)> {
    let invocation = crate::env::find_rea_invocation().ok_or_else(|| {
        TypedError(crate::env::missing_dependency_error(
            "rea",
            "REA_NOT_FOUND",
            &format!("running REA reverse-engineering command '{sub}' ({REA_REPO_URL})"),
        ))
    })?;
    let mode = invocation.display_mode();
    let mut rea_cmd = match &invocation {
        ReaInvocation::Binary(bin) => {
            let mut c = Command::new(bin);
            c.arg(sub);
            c
        }
        ReaInvocation::Npx(npx) => {
            let mut c = Command::new(npx);
            c.args(["-y", &crate::env::rea_package(), sub]);
            c
        }
    };
    rea_cmd.arg(target_path);
    if detail_complete {
        rea_cmd.args(["--detail", "complete"]);
    }
    for arg in extra_args {
        ensure!(
            !arg.chars().any(char::is_control),
            "control characters are forbidden in --rea-arg"
        );
        rea_cmd.arg(arg);
    }
    rea_cmd.arg("--json");

    let result = run_with_timeout(
        &mut rea_cmd,
        Duration::from_secs(180),
        16 * 1024 * 1024,
        256 * 1024,
    )?;
    if result.timed_out {
        return Err(TypedError(AppError::transient(
            "REA_TIMEOUT",
            format!("REA '{sub}' timed out after 180s"),
            "Retry on a smaller artifact or inspect REA provider readiness with `npx -y rea-agents doctor`.",
        ))
        .into());
    }
    ensure!(
        result.status.success(),
        "REA '{sub}' failed (via {mode}): {}",
        String::from_utf8_lossy(&result.stderr)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(240)
            .collect::<String>()
    );
    ensure!(
        result.stdout.len() <= 16 * 1024 * 1024,
        "incomplete REA evidence exceeds 16 MiB, split the artifact"
    );
    Ok((result.stdout, mode))
}

fn investigate(req: Research, dry: bool) -> Result<Value> {
    ensure!(
        !req.output.try_exists()? && !req.output.is_symlink(),
        "research directory already exists"
    );
    ensure!(
        !req.target.contains(['?', '#', '@']) && !req.target.chars().any(char::is_control),
        "supply a target without credentials, queries or fragments"
    );
    if let Some(ref sub) = req.rea_cmd {
        validate_rea_subcommand(sub)?;
    }
    let has_rea_run = req.rea.is_some() || req.rea_cmd.is_some();
    if dry {
        return Ok(json!({
            "dry_run": true,
            "output": req.output,
            "rea_repo": REA_REPO_URL,
            "planned_actions": [
                {
                    "op": "observe",
                    "get_count": req.get.len(),
                    "rea": has_rea_run || req.rea_evidence.is_some(),
                    "rea_command": req.rea.as_ref().map(Provider::subcommand).or(req.rea_cmd.as_deref()),
                    "rea_evidence": req.rea_evidence.is_some()
                },
                {"op": "compare", "docs": req.docs.is_some()},
                {"op": "write_workspace"}
            ]
        }));
    }
    let mut files = vec![
        (
            "AGENT.md".into(),
            include_str!("../../guides/agent-workflow.md").into(),
        ),
        (".gitignore".into(), "*\n".into()),
    ];
    let mut report = json!({
        "target": req.target,
        "status": "needs_review",
        "rea_repo": REA_REPO_URL
    });
    let mut inventory = vec![];

    if req.observations.is_some() || !req.get.is_empty() || req.docs.is_some() {
        let (draft, analysis) = api(&req, collect(&req)?)?;
        report["api"] = analysis;
        if let Some(commands) =
            openapi::compile(&draft, &openapi::Origin::default())?["commands"].as_array()
        {
            for op in commands {
                inventory.push(json!({
                    "id": format!("{} {}", op["method"].as_str().unwrap_or(""), op["path"].as_str().unwrap_or("")),
                    "command": op["command"],
                    "source": "observed"
                }));
            }
        }
        if let Some(records) = report["api"]["records"].as_array() {
            for record in records {
                let id = format!(
                    "{} {}",
                    record["method"].as_str().unwrap_or_default().to_uppercase(),
                    record["path"].as_str().unwrap_or_default()
                );
                if !inventory.iter().any(|r| r["id"] == id) {
                    inventory.push(json!({"id": id, "command": null, "source": "error_only"}));
                }
            }
        }
        if let Some(gaps) = report["api"]["documented_without_success"].as_array() {
            for item in gaps {
                if !inventory.iter().any(|r| &r["id"] == item) {
                    inventory.push(json!({"id": item, "command": null, "source": "docs_only"}));
                }
            }
        }
        files.push(("openapi.json".into(), serde_json::to_string_pretty(&draft)?));
    }

    if let Some(ref evidence_path) = req.rea_evidence {
        let raw = read(evidence_path)?;
        let evidence: Value =
            serde_json::from_slice(&raw).context("invalid imported REA evidence JSON")?;
        let summary_meta = extract_rea_candidates(&evidence, &mut inventory);
        report["rea"] = json!({
            "source": "imported_evidence",
            "repo": REA_REPO_URL,
            "sha256": format!("{:x}", Sha256::digest(&raw)),
            "summary": summary_meta,
        });
        files.push(("rea.json".into(), String::from_utf8(raw)?));
    } else if has_rea_run {
        let (sub, detail_complete) = if let Some(ref provider) = req.rea {
            (provider.subcommand(), provider.uses_detail_complete())
        } else {
            (req.rea_cmd.as_deref().unwrap_or("inspect-artifact"), false)
        };
        let target_input = req
            .rea_target
            .clone()
            .unwrap_or_else(|| PathBuf::from(&req.target));
        let path = fs::canonicalize(&target_input)
            .with_context(|| format!("local REA target not found: {}", target_input.display()))?;
        let (raw, mode) = run_rea_command(sub, detail_complete, &path, &req.rea_arg)?;
        let evidence: Value = serde_json::from_slice(&raw).context("invalid REA JSON response")?;
        let summary_meta = extract_rea_candidates(&evidence, &mut inventory);
        report["rea"] = json!({
            "tool": sub,
            "invocation": mode,
            "repo": REA_REPO_URL,
            "id": evidence["evidence_id"],
            "sha256": format!("{:x}", Sha256::digest(&raw)),
            "summary": summary_meta,
        });
        files.push(("rea.json".into(), String::from_utf8(raw)?));
    }

    files.push((
        "research.json".into(),
        serde_json::to_string_pretty(&report)?,
    ));
    files.push((
        "inventory.json".into(),
        serde_json::to_string_pretty(&inventory)?,
    ));
    emit::write_files(&req.output, files)?;
    Ok(json!({
        "workspace": req.output,
        "candidates": inventory.len(),
        "status": "needs_review",
        "rea_repo": REA_REPO_URL,
        "next": "Read AGENT.md and reconcile inventory.json before building the standalone CLI"
    }))
}
