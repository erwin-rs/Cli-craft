//! Evidence first. Only successful observed operations enter the HTTP draft.
//! Documentation is compared afterwards. A discrepancy never changes the draft.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
    time::Duration,
};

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
    /// Run local REA analysis on the supplied artifact
    #[arg(long, value_enum)]
    rea: Option<Provider>,
}
#[derive(ValueEnum, Clone, Debug)]
enum Provider {
    Javascript,
    Desktop,
    Contract,
}

pub fn research(req: Research, dry: bool) -> Result<Value, AppError> {
    investigate(req, dry).map_err(|e| {
        AppError::validation(
            "RESEARCH_FAILED",
            format!("{e:#}"),
            "Review inputs, REA availability and the destination. Run cli-craft research --help.",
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
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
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
                    .context("missing auth environment variable")?;
                call = call.header("Authorization", format!("Bearer {value}"));
            }
            let mut reply = call
                .call()
                .map_err(|_| anyhow::anyhow!("GET failed, check connectivity and URL"))?;
            let status = reply.status().as_u16();
            let body = reply
                .body_mut()
                .with_config()
                .limit(8 * 1024 * 1024)
                .read_to_vec()
                .context("response read failed")?;
            let value: Value = if body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&body).context("expected JSON response")?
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
fn observe(v: &Value, path: &str, s: &mut Shapes) {
    s.entry(path.into()).or_default().insert(kind(v).into());
    match v {
        Value::Object(o) => {
            for (k, item) in o {
                observe(item, &format!("{path}/{}", pointer(k)), s)
            }
        }
        Value::Array(a) => {
            for item in a {
                observe(item, &format!("{path}/*"), s)
            }
        }
        _ => {}
    }
}
fn declared(v: &Value, path: &str, s: &mut Shapes) {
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
            declared(item, &format!("{path}/{}", pointer(k)), s)
        }
    }
    if let Some(item) = v.get("items") {
        declared(item, &format!("{path}/*"), s);
    }
}
fn api(req: &Research, rows: Vec<Value>) -> Result<(Value, Value)> {
    let mut draft = json!({"openapi":"3.1.0","info":{"title":"Observed API","version":"1"},"servers":[{"url":req.target}],"paths":{}});
    let mut shapes: BTreeMap<(String, String, String), Shapes> = BTreeMap::new();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut inputs: BTreeMap<(String, String, String, String), BTreeSet<String>> = BTreeMap::new();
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
            inputs
                .entry((path.into(), method.clone(), "body".into(), "".into()))
                .or_default()
                .insert(kind(v).into());
        }
    }
    for ((path, method, loc, key), types) in inputs {
        let op = &mut draft["paths"][path][method.as_str()];
        let ty = if types.len() == 1 {
            json!(types.first())
        } else {
            json!(types)
        };
        if loc == "body" {
            op["requestBody"] = json!({"content":{"application/json":{"schema":{"type":ty}}}});
        } else {
            if op["parameters"].is_null() {
                op["parameters"] = json!([]);
            }
            let is_path = loc == "path_params";
            op["parameters"].as_array_mut().context("parameter map")?.push(json!({"name":key,"in":if is_path{"path"}else{"query"},"required":is_path,"schema":{"type":ty}}));
        }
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
            let resolved = openapi::resolve(doc, resp, 0, &mut 50000)?;
            let schema = &resolved["content"]["application/json"]["schema"];
            declared(schema, "", &mut expected);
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

fn investigate(req: Research, dry: bool) -> Result<Value> {
    ensure!(
        !req.output.try_exists()? && !req.output.is_symlink(),
        "research directory already exists"
    );
    ensure!(
        !req.target.contains(['?', '#', '@']) && !req.target.chars().any(char::is_control),
        "supply a target without credentials, queries or fragments"
    );
    if dry {
        return Ok(
            json!({"dry_run":true,"output":req.output,"planned_actions":[{"op":"observe","get_count":req.get.len(),"rea":req.rea.is_some()},{"op":"compare","docs":req.docs.is_some()},{"op":"write_workspace"}]}),
        );
    }
    let mut files = vec![
        (
            "AGENT.md".into(),
            include_str!("../../guides/agent-workflow.md").into(),
        ),
        (".gitignore".into(), "*\n".into()),
    ];
    let mut report = json!({"target":req.target,"status":"needs_review"});
    let mut inventory = vec![];
    if req.observations.is_some() || !req.get.is_empty() || req.docs.is_some() {
        let (draft, analysis) = api(&req, collect(&req)?)?;
        report["api"] = analysis;
        if let Some(commands) = openapi::compile(&draft)?["commands"].as_array() {
            for op in commands {
                inventory.push(json!({"id":format!("{} {}",op["method"].as_str().unwrap_or(""),op["path"].as_str().unwrap_or("")),"command":op["command"],"source":"observed"}));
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
                    inventory.push(json!({"id":id,"command":null,"source":"error_only"}));
                }
            }
        }
        if let Some(gaps) = report["api"]["documented_without_success"].as_array() {
            for item in gaps {
                if !inventory.iter().any(|r| &r["id"] == item) {
                    inventory.push(json!({"id":item,"command":null,"source":"docs_only"}));
                }
            }
        }
        files.push(("openapi.json".into(), serde_json::to_string_pretty(&draft)?));
    }
    if let Some(provider) = req.rea {
        ensure!(
            req.get.is_empty() && req.observations.is_none() && req.docs.is_none(),
            "run REA on a local artifact in a separate workspace"
        );
        let sub = match provider {
            Provider::Javascript => "analyze-javascript-application",
            Provider::Contract => "inspect-api-contract",
            Provider::Desktop => "inspect-desktop-application",
        };
        let path = fs::canonicalize(&req.target)?;
        let result = Command::new("timeout")
            .args(["180", "rea", sub])
            .arg(path)
            .args(["--detail", "complete", "--json"])
            .stdin(Stdio::null())
            .output()
            .context("install REA and GNU timeout")?;
        ensure!(
            result.status.success(),
            "REA {sub} failed, check provider availability and target type"
        );
        let evidence: Value =
            serde_json::from_slice(&result.stdout).context("invalid REA response")?;
        ensure!(
            evidence["evidence_id"].is_string(),
            "missing REA evidence record"
        );
        let data = &evidence["normalized_result"];
        let mut exports = BTreeSet::new();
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
                    }
                }
            }
        }
        for id in exports {
            inventory.push(json!({"id":id,"command":null,"source":"rea_export"}));
        }
        if let Some(ops) = data["operations"].as_array() {
            for op in ops {
                inventory.push(json!({"id":format!("{} {}",op["method"].as_str().unwrap_or(""),op["path"].as_str().unwrap_or("")),"source":"rea_contract","command":null}));
            }
        }
        report["rea"] = json!({"tool":sub,"id":evidence["evidence_id"],"sha256":format!("{:x}",Sha256::digest(&result.stdout))});
        files.push(("rea.json".into(), String::from_utf8(result.stdout)?));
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
    Ok(
        json!({"workspace":req.output,"candidates":inventory.len(),"status":"needs_review","next":"Read AGENT.md and reconcile inventory.json before generation"}),
    )
}
