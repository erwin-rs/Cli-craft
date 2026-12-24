//! Compile an OpenAPI description into typed commands. One unusual operation becomes a
//! recorded gap. It never discards the rest of the API.
use super::*;
use std::collections::BTreeMap;

pub(super) const METHODS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "trace",
];
const MAX_DEPTH: u8 = 40;
/// Schema nodes copied into one command. Beyond this, the remaining detail accepts any value.
const MAX_NODES: usize = 12_000;
/// Nested types above this size are stored once per command and referenced.
const SHARED_NODES: usize = 25;
const TYPES: &[&str] = &[
    "string", "number", "integer", "boolean", "array", "object", "null",
];

/// Follow a local pointer. References are URI fragments, so percent escapes apply.
fn pointer<'a>(root: &'a Value, target: &str) -> Result<&'a Value> {
    let fragment = target
        .strip_prefix('#')
        .context("external references must be bundled first")?;
    let mut bytes = vec![];
    let mut rest = fragment.bytes();
    while let Some(b) = rest.next() {
        let hex = (b == b'%')
            .then(|| rest.clone().take(2).collect::<Vec<_>>())
            .and_then(|h| String::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(&h, 16).ok());
        if let Some(decoded) = hex {
            rest.nth(1);
            bytes.push(decoded);
        } else {
            bytes.push(b);
        }
    }
    let path = String::from_utf8(bytes).context("invalid reference")?;
    root.pointer(&path)
        .with_context(|| format!("unresolved local reference {target}"))
}

pub(super) fn reference<'a>(root: &'a Value, node: &'a Value) -> Result<&'a Value> {
    let mut node = node;
    for _ in 0..16 {
        match node["$ref"].as_str() {
            None => return Ok(node),
            Some(target) => node = pointer(root, target)?,
        }
    }
    bail!("reference loop")
}

/// Copies schemas with local references resolved. Recursive types move to `$defs`.
pub(super) struct Schemas<'a> {
    root: &'a Value,
    active: Vec<String>,
    names: BTreeMap<String, String>,
    recursive: BTreeSet<String>,
    pub(super) defs: serde_json::Map<String, Value>,
    left: usize,
    pub(super) simplified: bool,
}

impl<'a> Schemas<'a> {
    pub(super) fn new(root: &'a Value) -> Self {
        Self {
            root,
            active: vec![],
            names: BTreeMap::new(),
            recursive: BTreeSet::new(),
            defs: serde_json::Map::new(),
            left: MAX_NODES,
            simplified: false,
        }
    }

    fn name(&mut self, target: &str) -> String {
        if let Some(name) = self.names.get(target) {
            return name.clone();
        }
        let base: String = target
            .rsplit('/')
            .next()
            .unwrap_or("")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let base = if base.trim_matches('_').is_empty() {
            "Root".to_owned()
        } else {
            base
        };
        let mut name = base.clone();
        let mut n = 2;
        while self.names.values().any(|used| *used == name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        self.names.insert(target.to_owned(), name.clone());
        name
    }

    pub(super) fn copy(&mut self, node: &Value, depth: u8) -> Result<Value> {
        let Some(map) = node.as_object() else {
            // Booleans are valid schemas. Anything else is malformed and accepts any value.
            return Ok(if node.is_boolean() {
                node.clone()
            } else {
                json!({})
            });
        };
        if depth > MAX_DEPTH || self.left == 0 {
            self.simplified = true;
            return Ok(json!({}));
        }
        self.left -= 1;
        if let Some(target) = map.get("$ref").and_then(Value::as_str) {
            let name = self.name(target);
            let mut out = if self.active.iter().any(|a| a == target) {
                self.recursive.insert(name.clone());
                json!({"$ref": format!("#/$defs/{name}")})
            } else if self.defs.contains_key(&name) {
                json!({"$ref": format!("#/$defs/{name}")})
            } else {
                let found = pointer(self.root, target)?;
                let before = self.left;
                self.active.push(target.to_owned());
                let copied = self.copy(found, depth + 1);
                self.active.pop();
                let copied = copied?;
                let large = depth > 1 && before - self.left > SHARED_NODES;
                if large || self.recursive.contains(&name) {
                    self.defs.insert(name.clone(), copied);
                    json!({"$ref": format!("#/$defs/{name}")})
                } else {
                    copied
                }
            };
            let mut siblings = map.clone();
            siblings.shift_remove("$ref");
            let rest = self.keywords(&siblings, depth)?;
            let nullable = map.get("nullable") == Some(&json!(true));
            let (notes, rules): (Vec<_>, Vec<_>) = rest
                .into_iter()
                .partition(|(k, _)| matches!(k.as_str(), "title" | "description" | "default"));
            if !rules.is_empty() {
                let mut combined: serde_json::Map<String, Value> = rules.into_iter().collect();
                combined.insert("allOf".into(), json!([out]));
                out = Value::Object(combined);
            }
            if let Some(obj) = out.as_object_mut() {
                obj.extend(notes);
            }
            return Ok(if nullable { allow_null(out) } else { out });
        }

        // 2019-09 and dynamic references point back to the type that is being described.
        if map.contains_key("$recursiveRef") || map.contains_key("$dynamicRef") {
            return Ok(match self.active.last().cloned() {
                Some(target) => {
                    let name = self.name(&target);
                    self.recursive.insert(name.clone());
                    json!({"$ref": format!("#/$defs/{name}")})
                }
                None => json!({}),
            });
        }
        let out = Value::Object(self.keywords(map, depth)?);
        Ok(if map.get("nullable") == Some(&json!(true)) {
            allow_null(out)
        } else {
            out
        })
    }

    fn keywords(
        &mut self,
        map: &serde_json::Map<String, Value>,
        depth: u8,
    ) -> Result<serde_json::Map<String, Value>> {
        let mut out = serde_json::Map::new();
        let mut read_only = vec![];
        for (key, value) in map {
            match key.as_str() {
                "example" | "examples" | "externalDocs" | "xml" | "discriminator"
                | "deprecated" | "readOnly" | "writeOnly" | "nullable" | "$schema" | "$id"
                | "$anchor" | "$comment" | "$recursiveAnchor" | "$dynamicAnchor"
                | "$vocabulary" | "$defs" | "definitions" => {}
                k if k.starts_with("x-") => {}
                "properties" | "patternProperties" | "dependentSchemas" => {
                    let mut items = serde_json::Map::new();
                    for (name, child) in value.as_object().into_iter().flatten() {
                        // The server fills read-only fields, so a request cannot require them.
                        if reference(self.root, child).is_ok_and(|c| c["readOnly"] == true)
                            || child["readOnly"] == true
                        {
                            read_only.push(json!(name));
                        }
                        items.insert(name.clone(), self.copy(child, depth + 1)?);
                    }
                    out.insert(key.clone(), Value::Object(items));
                }
                "items" if value.is_array() => {
                    let items = value.as_array().into_iter().flatten();
                    let copied: Result<Vec<_>> = items.map(|x| self.copy(x, depth + 1)).collect();
                    out.insert("prefixItems".into(), json!(copied?));
                }
                "items"
                | "additionalProperties"
                | "not"
                | "contains"
                | "propertyNames"
                | "if"
                | "then"
                | "else"
                | "unevaluatedItems"
                | "unevaluatedProperties" => {
                    out.insert(key.clone(), self.copy(value, depth + 1)?);
                }
                "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                    let copied: Result<Vec<_>> = value
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|x| self.copy(x, depth + 1))
                        .collect();
                    let copied = copied?;
                    if !copied.is_empty() {
                        out.insert(key.clone(), json!(copied));
                    }
                }
                "type" => {
                    let known = |t: &Value| t.as_str().is_some_and(|t| TYPES.contains(&t));
                    let valid = known(value)
                        || value
                            .as_array()
                            .is_some_and(|a| !a.is_empty() && a.iter().all(known));
                    if valid {
                        out.insert(key.clone(), value.clone());
                    }
                }
                "required" => {
                    if value.is_array() {
                        out.insert(key.clone(), value.clone());
                    }
                }
                // OpenAPI 3.0 used a boolean next to the limit.
                "exclusiveMinimum" | "exclusiveMaximum" if value.is_boolean() => {}
                _ => {
                    out.insert(key.clone(), value.clone());
                }
            }
        }
        for (flag, limit) in [
            ("exclusiveMinimum", "minimum"),
            ("exclusiveMaximum", "maximum"),
        ] {
            if map.get(flag) == Some(&json!(true))
                && let Some(value) = out.shift_remove(limit)
            {
                out.insert(flag.into(), value);
            }
        }
        if let Some(list) = out.get_mut("required").and_then(Value::as_array_mut) {
            list.retain(|name| !read_only.contains(name));
            let empty = list.is_empty();
            if empty {
                out.shift_remove("required");
            }
        }
        Ok(out)
    }
}

fn allow_null(mut schema: Value) -> Value {
    if let Some(list) = schema.get_mut("enum").and_then(Value::as_array_mut)
        && !list.contains(&Value::Null)
    {
        list.push(Value::Null);
    }
    match schema.get("type").cloned() {
        Some(Value::String(t)) if t != "null" => {
            schema["type"] = json!([t, "null"]);
            schema
        }
        Some(Value::Array(mut types)) => {
            if !types.contains(&json!("null")) {
                types.push(json!("null"));
            }
            schema["type"] = json!(types);
            schema
        }
        Some(_) => schema,
        None => json!({"anyOf": [schema, {"type": "null"}]}),
    }
}

fn drop_references(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if map.get("$ref").is_some_and(Value::is_string) {
                map.shift_remove("$ref");
            }
            map.values_mut().for_each(drop_references);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_references),
        _ => {}
    }
}

/// Drop constraints that the validator cannot compile, instead of losing the command.
pub(super) fn ensure_valid(schema: &mut Value) -> bool {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(map) => {
                if map.get("pattern").is_some_and(Value::is_string) {
                    map.shift_remove("pattern");
                }
                map.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    if jsonschema::validator_for(schema).is_ok() {
        return true;
    }
    strip(schema);
    if jsonschema::validator_for(schema).is_ok() {
        return false;
    }

    // One broken shared type must not take the healthy parameters with it.
    let names: Vec<String> = schema
        .get("$defs")
        .and_then(Value::as_object)
        .map(|d| d.keys().cloned().collect())
        .unwrap_or_default();
    for name in names {
        let mut alone = schema["$defs"][&name].clone();
        drop_references(&mut alone);
        if jsonschema::validator_for(&alone).is_err() {
            schema["$defs"][&name] = json!({});
        }
    }
    let defs = schema.get("$defs").cloned().unwrap_or(json!({}));
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for value in props.values_mut() {
            if jsonschema::validator_for(&json!({"$defs": defs, "allOf": [value.clone()]})).is_err()
            {
                *value = match value.get("description") {
                    Some(text) => json!({"description": text}),
                    None => json!({}),
                };
            }
        }
    }
    if jsonschema::validator_for(schema).is_err()
        && let Some(map) = schema.as_object_mut()
    {
        map.shift_remove("$defs");
        map.insert("properties".into(), json!({}));
        map.shift_remove("required");
        map.insert("additionalProperties".into(), json!(true));
    }
    false
}

/// Where requests go: `--base-url`, the description, or the place it was downloaded from.
#[derive(Default)]
pub(super) struct Origin<'a> {
    pub(super) base_url: Option<&'a str>,
    pub(super) source_url: Option<&'a str>,
}

fn server(op: &Value, item: &Value, doc: &Value, origin: &Origin) -> (String, Option<String>) {
    let own = [op, item]
        .iter()
        .find_map(|obj| obj["servers"].as_array().and_then(|a| a.first()));
    if let (None, Some(base)) = (own, origin.base_url) {
        return (base.trim_end_matches('/').to_owned(), None);
    }
    let Some(server) = own.or_else(|| doc["servers"].as_array().and_then(|a| a.first())) else {
        return (
            String::new(),
            Some("the description names no server".into()),
        );
    };
    let mut base = server["url"].as_str().unwrap_or("").trim().to_owned();
    for (name, var) in server["variables"].as_object().into_iter().flatten() {
        if let Some(def) = var["default"].as_str() {
            base = base.replace(&format!("{{{name}}}"), def);
        }
    }
    if base.contains(['{', '}']) {
        return (
            String::new(),
            Some(format!(
                "server URL '{base}' has a variable without default"
            )),
        );
    }
    if base.contains(['@', '?', '#']) || base.chars().any(char::is_whitespace) {
        return (
            String::new(),
            Some("the server URL carries credentials, a query or spaces".into()),
        );
    }
    if !base.contains("://") {
        let root = origin.source_url.and_then(|url| {
            let (scheme, rest) = url.split_once("://")?;
            Some(format!("{scheme}://{}", rest.split('/').next()?))
        });
        return match root {
            Some(root) => (
                format!("{root}/{}", base.trim_start_matches('/'))
                    .trim_end_matches('/')
                    .to_owned(),
                None,
            ),
            None => (
                String::new(),
                Some(format!("server URL '{base}' is relative")),
            ),
        };
    }
    (base, None)
}

fn scheme(doc: &Value, name: &str, scopes: &Value) -> Result<Value> {
    let def = &doc["components"]["securitySchemes"][name];
    ensure!(!def.is_null(), "security scheme {name} is not defined");
    let def = reference(doc, def)?;
    let (kind, location, field) = match def["type"].as_str() {
        Some("apiKey") => {
            let field = def["name"].as_str().context("missing apiKey name")?;
            let location = def["in"].as_str().context("missing apiKey location")?;
            ensure!(
                matches!(location, "header" | "query" | "cookie")
                    && !field.is_empty()
                    && field
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                "unsupported apiKey name or location for {name}"
            );
            ensure!(
                location != "header"
                    || !matches!(
                        field.to_ascii_lowercase().as_str(),
                        "host"
                            | "connection"
                            | "transfer-encoding"
                            | "content-length"
                            | "proxy-authorization"
                    ),
                "reserved authentication header"
            );
            ("apiKey", location, field)
        }
        Some("http") => match def["scheme"]
            .as_str()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "bearer" => ("bearer", "header", "Authorization"),
            "basic" => ("basic", "header", "Authorization"),
            other => bail!("unsupported HTTP authentication '{other}' for {name}"),
        },
        // The caller obtains the access token. Requests carry it like any bearer token.
        Some("oauth2" | "openIdConnect") => ("bearer", "header", "Authorization"),
        other => bail!(
            "unsupported security scheme {name} ({})",
            other.unwrap_or("no type")
        ),
    };
    let mut out = json!({"scheme": name, "kind": kind, "in": location, "name": field});
    if scopes.as_array().is_some_and(|a| !a.is_empty()) {
        out["scopes"] = scopes.clone();
    }
    Ok(out)
}

// Each outer entry is an alternative. All schemes in a group are required together.
fn security(doc: &Value, op: &Value) -> Result<Vec<Vec<Value>>> {
    let Some(raw) = op.get("security").or_else(|| doc.get("security")) else {
        return Ok(vec![]);
    };
    let mut alternatives = vec![];
    let mut problems = vec![];
    for requirement in raw.as_array().context("invalid security requirements")? {
        let group: Result<Vec<Value>> = requirement
            .as_object()
            .context("invalid security group")?
            .iter()
            .map(|(name, scopes)| scheme(doc, name, scopes))
            .collect();
        match group {
            Ok(group) => {
                let mut seen = BTreeSet::new();
                if group.iter().all(|s| {
                    seen.insert((
                        s["in"].to_string(),
                        s["name"].to_string().to_ascii_lowercase(),
                    ))
                }) {
                    if !alternatives.contains(&group) {
                        alternatives.push(group);
                    }
                } else {
                    problems.push("two schemes use the same destination".to_owned());
                }
            }
            Err(e) => problems.push(format!("{e:#}")),
        }
    }
    // One supported alternative is enough.
    ensure!(
        !alternatives.is_empty() || problems.is_empty(),
        "{}",
        problems.join("; ")
    );
    Ok(alternatives)
}

fn credential_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase().replace('_', "-");
    lower == "authorization"
        || ["api-key", "apikey", "auth-token", "access-token", "secret"]
            .iter()
            .any(|part| lower.contains(part))
}

fn ascii_kebab(text: &str) -> String {
    let words: String = text
        .replace('<', " lt ")
        .replace('>', " gt ")
        .chars()
        .map(|c| if c.is_ascii() { c } else { ' ' })
        .collect();
    words.to_kebab_case()
}

fn style(param: &Value, location: &str, schema: &Value) -> Result<&'static str> {
    if param.get("schema").is_none() && param["content"].is_object() {
        return Ok("json");
    }
    let compound = ["array", "object"].iter().any(|t| {
        schema["type"] == *t
            || schema["type"]
                .as_array()
                .is_some_and(|a| a.contains(&json!(t)))
    });
    let explode = param["explode"].as_bool();
    match (location, param["style"].as_str()) {
        ("query", None | Some("form")) => Ok(if compound && explode == Some(false) {
            "csv"
        } else {
            ""
        }),
        ("query", Some("spaceDelimited")) => Ok(if explode == Some(true) { "" } else { "space" }),
        ("query", Some("pipeDelimited")) => Ok(if explode == Some(true) { "" } else { "pipe" }),
        ("query", Some("deepObject")) => Ok("deep"),
        ("path" | "header", None | Some("simple")) | ("cookie", None | Some("form")) => Ok(""),
        (_, Some(other)) => bail!("unsupported parameter style {other}"),
        _ => bail!("unsupported {location} parameter"),
    }
}

/// Choose how to send the body. JSON wins when the API accepts several formats.
fn media(content: &serde_json::Map<String, Value>) -> Option<(&str, &'static str, &Value)> {
    let kind = |name: &str| -> &'static str {
        let base = name
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            "application/x-www-form-urlencoded" => "form",
            "multipart/form-data" => "multipart",
            "application/xml" => "text",
            b if b == "application/json" || b.ends_with("+json") || b.ends_with("/json") => "json",
            b if b.starts_with("text/") || b.ends_with("+xml") => "text",
            _ => "file",
        }
    };
    let exact = content.get_key_value("application/json");
    exact
        .map(|(name, spec)| (name.as_str(), "json", spec))
        .or_else(|| {
            ["json", "form", "multipart", "text", "file"]
                .iter()
                .find_map(|wanted| {
                    content
                        .iter()
                        .find(|(name, _)| kind(name) == *wanted)
                        .map(|(name, spec)| (name.as_str(), *wanted, spec))
                })
        })
}

fn is_file(schema: &Value) -> bool {
    let one = |s: &Value| {
        matches!(s["format"].as_str(), Some("binary"))
            || s.get("contentMediaType").is_some() && s.get("contentEncoding").is_none()
    };
    one(schema) || one(&schema["items"])
}

/// Names of the top-level response fields, so a caller can choose --fields without a trial.
fn output_fields(doc: &Value, op: &Value) -> Option<Value> {
    let responses = op["responses"].as_object()?;
    let reply = responses
        .iter()
        .find(|(code, _)| code.starts_with('2'))
        .map(|(_, r)| r)?;
    let content = reference(doc, reply).ok()?["content"].as_object()?;
    let (_, _, spec) = media(content).filter(|(_, kind, _)| *kind == "json")?;
    let mut schema = reference(doc, spec.get("schema")?).ok()?;
    let list = schema["type"] == "array";
    if list {
        schema = reference(doc, &schema["items"]).ok()?;
    }
    let mut names = vec![];
    let mut parts = vec![schema];
    parts.extend(schema["allOf"].as_array().into_iter().flatten());
    for part in parts {
        let part = reference(doc, part).ok()?;
        for name in part["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(n, _)| n)
        {
            if names.len() < 40 && !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    (!names.is_empty()).then(|| json!({"list": list, "names": names}))
}

struct Compiled {
    op: Value,
    notes: Vec<String>,
}

fn compile_operation(
    doc: &Value,
    path: &str,
    item: &Value,
    method: &str,
    op: &Value,
    origin: &Origin,
    names: &mut BTreeSet<String>,
) -> Result<Compiled> {
    ensure!(op.is_object(), "invalid {method} operation");
    // A fragment only tells two descriptions of one route apart. It is never sent.
    let wire_path = path.split('#').next().unwrap_or(path);
    let route = wire_path.split('?').next().unwrap_or("");
    ensure!(
        route.starts_with('/')
            && !path.contains('\\')
            && !route.split('/').any(|p| matches!(p, "." | "..")),
        "invalid API path"
    );
    let mut schemas = Schemas::new(doc);
    let mut declared: Vec<&Value> = vec![];
    for raw in [item, op]
        .iter()
        .filter_map(|b| b["parameters"].as_array())
        .flatten()
    {
        let param = reference(doc, raw)?;
        // An operation replaces a parameter that its path declares.
        declared.retain(|p| p["name"] != param["name"] || p["in"] != param["in"]);
        declared.push(param);
    }
    let has_body = op.get("requestBody").is_some();
    let mut props = json!({});
    let mut locations = json!({});
    let mut wire = json!({});
    let mut styles = json!({});
    let mut required = BTreeSet::new();
    let mut auth = security(doc, op)?;
    let mut in_path = BTreeSet::new();
    for param in declared {
        let name = param["name"].as_str().context("parameter without name")?;
        let location = param["in"].as_str().context("missing parameter location")?;
        let must = location == "path" || param["required"] == true;
        if location == "header" {
            // OpenAPI reserves these three for other parts of the description.
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "accept" | "content-type"
            ) {
                continue;
            }
            if credential_header(name) {
                let known = auth.iter().flatten().any(|s| {
                    s["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                });
                if !known {
                    let kind = if name.eq_ignore_ascii_case("authorization") {
                        "bearer"
                    } else {
                        "apiKey"
                    };
                    let spec = json!({"scheme": name, "kind": kind, "in": "header", "name": name});
                    if auth.is_empty() {
                        auth = if must {
                            vec![vec![]]
                        } else {
                            vec![vec![], vec![]]
                        };
                    }
                    if must {
                        auth.iter_mut().for_each(|g| g.push(spec.clone()));
                    } else {
                        auth[0].push(spec);
                    }
                }
                continue;
            }
        }
        if location == "path" && !route.contains(&format!("{{{name}}}")) {
            continue;
        }
        let source = param
            .get("schema")
            .or_else(|| param["content"].as_object()?.values().next()?.get("schema"));
        let mut spec = schemas.copy(source.unwrap_or(&json!({"type": "string"})), 0)?;
        let encoded = match style(param, location, &spec) {
            Ok(s) => s,
            Err(_) if !must => continue,
            Err(e) => return Err(e),
        };
        if let Some(text) = param["description"].as_str()
            && let Some(obj) = spec.as_object_mut()
        {
            obj.entry("description").or_insert_with(|| json!(text));
        }
        let mut key = name.to_owned();
        if props.get(&key).is_some() || (has_body && key == "body") {
            key = format!("{location}_{name}");
        }
        ensure!(props.get(&key).is_none(), "duplicate parameter {name}");
        if key != name {
            wire[&key] = json!(name);
        }
        if !encoded.is_empty() {
            styles[&key] = json!(encoded);
        }
        if location == "path" {
            in_path.insert(name.to_owned());
        }
        locations[&key] = json!(location);
        props[&key] = spec;
        if must {
            required.insert(key);
        }
    }
    for part in route.split('{').skip(1) {
        let (key, _) = part.split_once('}').context("malformed path")?;
        if !in_path.contains(key) {
            let mut field = key.to_owned();
            if props.get(key).is_some() {
                field = format!("path_{key}");
                wire[&field] = json!(key);
            }
            props[&field] =
                json!({"type": "string", "description": "Path segment without a declared type"});
            locations[&field] = json!("path");
            required.insert(field);
        }
    }
    let mut extra = json!({});
    if has_body {
        let body = reference(doc, &op["requestBody"])?;
        if let Some((name, kind, spec)) = body["content"].as_object().and_then(media) {
            let mut shape = schemas.copy(spec.get("schema").unwrap_or(&json!({})), 0)?;
            if kind == "file" {
                shape =
                    json!({"type": "string", "description": "Local path of the file to upload"});
            } else if kind == "text" {
                shape = json!({"type": "string", "description": format!("Raw {name} content")});
            }
            if kind != "json" {
                // A wildcard media range is not a valid Content-Type.
                let sent = if name.contains('*') {
                    "application/octet-stream"
                } else {
                    name
                };
                extra["encoding"] = json!(kind);
                extra["media"] = json!(sent);
            } else if name != "application/json" {
                extra["media"] = json!(name);
            }
            if kind == "multipart" {
                let mut files = vec![];
                if let Some(fields) = shape.get_mut("properties").and_then(Value::as_object_mut) {
                    for (field, value) in fields.iter_mut().filter(|(_, v)| is_file(v)) {
                        files.push(json!(field));
                        let note = "Local path of the file to upload";
                        *value = if value["type"] == "array" {
                            json!({"type": "array", "items": {"type": "string"}, "description": note})
                        } else {
                            json!({"type": "string", "description": note})
                        };
                    }
                }
                extra["files"] = json!(files);
            }
            if matches!(kind, "form" | "multipart") {
                for (field, rule) in spec["encoding"].as_object().into_iter().flatten() {
                    let mode = match (rule["style"].as_str(), rule["explode"].as_bool()) {
                        (Some("deepObject"), _) => "deep",
                        (Some("spaceDelimited"), _) => "space",
                        (Some("pipeDelimited"), _) => "pipe",
                        (_, Some(false)) => "csv",
                        _ if rule["contentType"] == "application/json" => "json",
                        _ => continue,
                    };
                    styles["body"][field] = json!(mode);
                }
            }
            if let Some(text) = body["description"].as_str()
                && let Some(obj) = shape.as_object_mut()
            {
                obj.entry("description").or_insert_with(|| json!(text));
            }
            props["body"] = shape;
            locations["body"] = json!("body");
            if body["required"] == true {
                required.insert("body".into());
            }
        }
    }
    let (base, problem) = server(op, item, doc, origin);
    let mut input = json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false
    });
    if !schemas.defs.is_empty() {
        input["$defs"] = Value::Object(std::mem::take(&mut schemas.defs));
    }
    let mut notes = vec![];
    notes.extend(problem.map(|p| format!("{p}. Pass --base-url at generation or on every call")));
    if !ensure_valid(&mut input) || schemas.simplified {
        notes.push(
            "some parameter schemas were simplified and accept more values than documented".into(),
        );
    }
    let id = op["operationId"].as_str().unwrap_or("");
    let mut out = json!({
        "command": unique_command(path, method, id, names),
        "id": id,
        "summary": summary(op.get("summary").filter(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())).unwrap_or(&op["description"])),
        "method": method.to_ascii_uppercase(),
        "path": wire_path,
        "base": base,
        "locations": locations,
        "security": auth,
        "destructive": matches!(method, "post" | "put" | "patch" | "delete"),
        "input_schema": input
    });
    for (key, value) in [("wire", wire), ("styles", styles)] {
        if value.as_object().is_some_and(|m| !m.is_empty()) {
            out[key] = value;
        }
    }
    for (key, value) in extra.as_object().into_iter().flatten() {
        out[key] = value.clone();
    }
    if let Some(fields) = output_fields(doc, op) {
        out["output_fields"] = fields;
    }
    Ok(Compiled { op: out, notes })
}

fn command(path: &str, method: &str, id: &str) -> String {
    let resource = path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .split('/')
        .rev()
        .find(|s| !s.is_empty() && !s.starts_with('{'))
        .map(ascii_kebab)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "root".into());
    let slug = ascii_kebab(id);
    let action = slug.split('-').next().unwrap_or("");
    if !slug.is_empty()
        && !matches!(
            action,
            "list" | "get" | "create" | "update" | "replace" | "delete" | "remove" | "patch"
        )
    {
        return slug;
    }
    let verb = if action.is_empty() {
        match method {
            "get" if !path.ends_with('}') => "list",
            "post" => "create",
            "put" => "replace",
            "patch" => "update",
            m => m,
        }
    } else {
        action
    };
    format!("{resource} {verb}")
}

/// Naming never drops an operation. Clashes try longer names, then a number.
fn unique_command(path: &str, method: &str, id: &str, names: &mut BTreeSet<String>) -> String {
    let long = format!("{method}-{}", ascii_kebab(path));
    let options = [command(path, method, id), ascii_kebab(id), long.clone()];
    let clean = |name: String| match name.split(' ').next() {
        Some("schema" | "version" | "help") => format!("api-{name}"),
        _ => name,
    };
    let picked = options
        .into_iter()
        .map(|o| clean(o.trim_matches('-').to_owned()))
        .find(|o| !o.is_empty() && !names.contains(o))
        .unwrap_or_else(|| {
            (2..)
                .map(|n| format!("{long}-{n}"))
                .find(|o| !names.contains(o))
                .unwrap_or(long)
        });
    names.insert(picked.clone());
    picked
}

pub(super) fn compile(doc: &Value, origin: &Origin) -> Result<Value> {
    let converted;
    let doc = if doc["swagger"].as_str().is_some_and(|s| s.starts_with("2.")) {
        converted = swagger::convert(doc)?;
        &converted
    } else {
        doc
    };
    ensure!(
        doc["openapi"].as_str().is_some_and(|s| s.starts_with("3.")),
        "expected OpenAPI 3.x or Swagger 2.0"
    );
    let mut commands = vec![];
    let mut unsupported = vec![];
    let mut names = BTreeSet::new();
    let mut notes: BTreeMap<String, usize> = BTreeMap::new();
    for (path, raw) in doc["paths"].as_object().context("missing paths")? {
        let item = match reference(doc, raw) {
            Ok(item) => item,
            Err(e) => {
                unsupported.push(json!({"id": path, "path": path, "reason": format!("{e:#}")}));
                continue;
            }
        };
        for method in METHODS {
            let Some(op) = item.get(*method) else {
                continue;
            };
            match compile_operation(doc, path, item, method, op, origin, &mut names) {
                Ok(done) => {
                    commands.push(done.op);
                    for note in done.notes {
                        *notes.entry(note).or_default() += 1;
                    }
                }
                Err(err) => {
                    let upper = method.to_ascii_uppercase();
                    unsupported.push(json!({
                        "id": format!("{upper} {path}"),
                        "method": upper,
                        "path": path,
                        "reason": format!("{err:#}"),
                    }));
                }
            }
        }
    }
    if commands.is_empty() && !unsupported.is_empty() {
        let shown: Vec<_> = unsupported.iter().take(5).collect();
        bail!(
            "none of the {} operations is supported, for example: {}",
            unsupported.len(),
            json!(shown)
        );
    }
    let mut out = json!({"backend":"openapi","commands":commands});
    if !unsupported.is_empty() {
        out["unsupported_operations"] = json!(unsupported);
    }
    if !notes.is_empty() {
        let list: Vec<String> = notes
            .into_iter()
            .map(|(note, n)| format!("{n} command(s): {note}"))
            .collect();
        out["warnings"] = json!(list);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(op: Value) -> Value {
        let doc = json!({
            "openapi": "3.0.3",
            "servers": [{"url": "https://api.example.com"}],
            "components": {
                "schemas": {"Filter": {"$recursiveAnchor": true, "type": "object", "properties": {"all": {"type": "array", "items": {"$recursiveRef": "#"}}}}, "Node": {"type": "object", "properties": {"child": {"$ref": "#/components/schemas/Node"}}}},
                "securitySchemes": {
                    "oauth": {"type": "oauth2", "flows": {}},
                    "mtls": {"type": "mutualTLS"},
                    "key": {"type": "apiKey", "in": "cookie", "name": "sid"}
                }
            },
            "paths": {"/things/{id}": {"post": op}}
        });
        compile(&doc, &Origin::default()).unwrap()["commands"][0].clone()
    }

    #[test]
    fn recursion_nullable_refs_and_boolean_limits_stay_usable() {
        let op = one(
            json!({"requestBody": {"content": {"application/json": {"schema": {
                "type": "object",
                "required": ["id", "tree"],
                "properties": {
                    "id": {"type": "integer", "readOnly": true},
                    "tree": {"$ref": "#/components/schemas/Node"},
                    "maybe": {"$ref": "#/components/schemas/Node", "nullable": true},
                    "n": {"type": "integer", "minimum": 0, "exclusiveMinimum": true},
                    "odd": {"type": "string", "pattern": "(?<bad"},
                "loop": {"$ref": "#/components/schemas/Filter"}
                }
            }}}}}),
        );
        let check = jsonschema::validator_for(&op["input_schema"]).unwrap();
        let valid =
            json!({"id": "x", "body": {"tree": {"child": {"child": {}}}, "maybe": null, "n": 1}});
        assert!(check.is_valid(&valid), "{}", op["input_schema"]);
        assert!(!check.is_valid(&json!({"id": "x", "body": {"tree": {}, "n": 0}})));
        assert!(!check.is_valid(&json!({"id": "x", "body": {"tree": {"child": 3}}})));
        let looped =
            |all: Value| json!({"id": "x", "body": {"tree": {}, "loop": {"all": [{"all": all}]}}});
        assert!(check.is_valid(&looped(json!([{}]))));
        assert!(!check.is_valid(&looped(json!([3]))));
    }

    #[test]
    fn one_supported_security_alternative_is_enough() {
        let op = one(json!({"security": [{"mtls": []}, {"oauth": ["read"]}, {"key": []}]}));
        assert_eq!(op["security"][0][0]["kind"], "bearer");
        assert_eq!(op["security"][0][0]["scopes"], json!(["read"]));
        assert_eq!(op["security"][1][0]["in"], "cookie");
    }

    #[test]
    fn names_never_drop_operations() {
        let mut names = BTreeSet::new();
        assert_eq!(
            unique_command("/version", "get", "", &mut names),
            "api-version list"
        );
        assert_eq!(unique_command("/a", "get", "listA", &mut names), "a list");
        assert_eq!(unique_command("/b/a", "get", "listA", &mut names), "list-a");
        assert_eq!(
            unique_command("/c/a", "get", "listA", &mut names),
            "get-c-a"
        );
        assert_eq!(
            unique_command("/c/a", "get", "listA", &mut names),
            "get-c-a-2"
        );
        assert_eq!(unique_command("/ñ", "get", "日本", &mut names), "root list");
    }

    #[test]
    fn swagger_two_becomes_commands() {
        let doc = json!({
            "swagger": "2.0", "host": "git.example.com", "basePath": "/api/v1", "schemes": ["https", "http"],
            "securityDefinitions": {"b": {"type": "basic"}}, "security": [{"b": []}],
            "definitions": {"Pet": {"type": "object", "properties": {"name": {"type": "string"}}}},
            "parameters": {"page": {"name": "page", "in": "query", "type": "integer"}},
            "paths": {"/pets": {
                "get": {"parameters": [{"$ref": "#/parameters/page"}, {"name": "tag", "in": "query", "type": "array", "items": {"type": "string"}}]},
                "post": {"parameters": [{"name": "p", "in": "body", "required": true, "schema": {"$ref": "#/definitions/Pet"}}]},
                "put": {"consumes": ["multipart/form-data"], "parameters": [{"name": "photo", "in": "formData", "type": "file", "required": true}]}
            }}
        });
        let out = compile(&doc, &Origin::default()).unwrap();
        let ops = out["commands"].as_array().unwrap();
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0]["base"], "https://git.example.com/api/v1");
        assert_eq!(ops[0]["styles"]["tag"], "csv");
        assert_eq!(
            ops[0]["input_schema"]["properties"]["page"]["type"],
            "integer"
        );
        assert_eq!(
            ops[1]["input_schema"]["properties"]["body"]["properties"]["name"]["type"],
            "string"
        );
        assert_eq!(ops[2]["files"], json!(["photo"]));
        assert_eq!(ops[2]["security"][0][0]["kind"], "basic");
    }
}
