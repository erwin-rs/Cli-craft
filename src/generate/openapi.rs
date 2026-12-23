use super::*;

// Resolve only local pointers, within a per-operation expansion budget. Never
// fetch URLs or copy the complete source spec into the generated package.
pub(super) fn resolve(root: &Value, node: &Value, depth: u8, left: &mut usize) -> Result<Value> {
    ensure!(
        depth < 48 && *left > 0,
        "recursive or oversized schema, supply a finite local schema"
    );
    *left -= 1;
    if let Some(pointer) = node.get("$ref").and_then(Value::as_str) {
        ensure!(
            pointer.starts_with("#/"),
            "only local JSON pointers are supported"
        );
        let target = root
            .pointer(&pointer[1..])
            .context("unresolved local reference")?;
        ensure!(
            node.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "$ref" | "description" | "summary" | "default" | "title"
            ))),
            "unsupported $ref siblings"
        );
        let mut resolved = resolve(root, target, depth + 1, left)?;
        if let Some(obj) = resolved.as_object_mut() {
            for field in ["default", "title", "description"] {
                if let Some(annotation) = node.get(field) {
                    obj.insert(field.to_string(), annotation.clone());
                }
            }
        }
        return Ok(resolved);
    }
    match node {
        Value::Array(a) => Ok(Value::Array(
            a.iter()
                .map(|x| resolve(root, x, depth + 1, left))
                .collect::<Result<_>>()?,
        )),
        Value::Object(o) => {
            let mut result = json!({});
            for (k, v) in o {
                result[k] = resolve(root, v, depth + 1, left)?;
            }
            Ok(result)
        }
        _ => Ok(node.clone()),
    }
}
fn reference<'a>(root: &'a Value, node: &'a Value) -> Result<&'a Value> {
    match node["$ref"].as_str() {
        None => Ok(node),
        Some(ptr) if ptr.starts_with("#/") => {
            root.pointer(&ptr[1..]).context("unresolved local pointer")
        }
        _ => bail!("external references must be bundled first"),
    }
}
fn schema(root: &Value, node: &Value) -> Result<Value> {
    let mut resolved = resolve(root, node, 0, &mut 50000)?;
    fn clean(v: &mut Value) {
        if let Some(o) = v.as_object_mut() {
            for key in ["example", "examples", "externalDocs"] {
                o.remove(key);
            }
            if o.remove("nullable") == Some(json!(true))
                && let Some(t) = o.get_mut("type")
                && t.is_string()
            {
                *t = json!([t, "null"]);
            }
            for field in ["properties", "patternProperties", "$defs", "definitions"] {
                if let Some(props) = o.get_mut(field).and_then(Value::as_object_mut) {
                    for p in props.values_mut() {
                        clean(p);
                    }
                }
            }
            for field in ["items", "additionalProperties", "not"] {
                if let Some(p) = o.get_mut(field) {
                    clean(p);
                }
            }
            for field in ["allOf", "anyOf", "oneOf"] {
                if let Some(a) = o.get_mut(field).and_then(Value::as_array_mut) {
                    for p in a {
                        clean(p);
                    }
                }
            }
        }
    }
    clean(&mut resolved);
    Ok(resolved)
}

fn resolve_server_url(op: &Value, item: &Value, doc: &Value) -> Result<String> {
    let server = [op, item, doc]
        .iter()
        .find_map(|obj| obj["servers"].as_array().and_then(|arr| arr.first()));
    let Some(server) = server else {
        return Ok(String::new());
    };
    let mut base = server["url"].as_str().unwrap_or("").to_string();
    if let Some(vars) = server.get("variables").and_then(Value::as_object) {
        for (name, var_spec) in vars {
            if let Some(def) = var_spec.get("default").and_then(Value::as_str) {
                base = base.replace(&format!("{{{name}}}"), def);
            }
        }
    }
    ensure!(
        !base.contains(['@', '?', '#']) && !base.chars().any(char::is_whitespace),
        "remove credentials, queries or fragments from server URL"
    );
    ensure!(
        !base.contains('{') && !base.contains('}'),
        "unresolved variable in server URL: {base}"
    );
    Ok(base)
}

// Each outer entry is an alternative. All schemes in a group are required together.
fn security(doc: &Value, op: &Value, locations: &Value) -> Result<Value> {
    let Some(raw) = op.get("security").or_else(|| doc.get("security")) else {
        return Ok(json!([]));
    };
    let mut alternatives = vec![];
    for requirement in raw.as_array().context("invalid security requirements")? {
        let mut group = vec![];
        let mut destinations = BTreeSet::new();
        for (scheme, scopes) in requirement.as_object().context("invalid security group")? {
            ensure!(
                scopes.as_array().is_some_and(Vec::is_empty),
                "unsupported scopes for {scheme}"
            );
            let def = reference(doc, &doc["components"]["securitySchemes"][scheme])?;
            let (kind, location, name) = match def["type"].as_str() {
                Some("apiKey") => {
                    let name = def["name"].as_str().context("missing apiKey name")?;
                    let location = def["in"].as_str().context("missing apiKey location")?;
                    ensure!(
                        matches!(location, "header" | "query")
                            && !name.is_empty()
                            && name
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                        "unsupported apiKey name or location for {scheme}"
                    );
                    ensure!(
                        location != "header"
                            || !matches!(
                                name.to_ascii_lowercase().as_str(),
                                "host"
                                    | "connection"
                                    | "transfer-encoding"
                                    | "content-length"
                                    | "proxy-authorization"
                            ),
                        "reserved authentication header"
                    );
                    ("apiKey", location, name)
                }
                Some("http") => match def["scheme"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "bearer" => ("bearer", "header", "Authorization"),
                    "basic" => ("basic", "header", "Authorization"),
                    _ => bail!("unsupported HTTP authentication for {scheme}"),
                },
                _ => bail!("missing or unsupported security scheme {scheme}"),
            };
            ensure!(
                destinations.insert((location, name.to_ascii_lowercase()))
                    && !locations
                        .as_object()
                        .unwrap()
                        .iter()
                        .any(|(key, loc)| loc == location && key.eq_ignore_ascii_case(name)),
                "conflicting credential destination for {scheme}"
            );
            group.push(json!({"scheme":scheme,"kind":kind,"in":location,"name":name}));
        }
        alternatives.push(group);
    }
    Ok(json!(alternatives))
}

fn compile_operation(
    doc: &Value,
    path: &str,
    item: &Value,
    method: &str,
    op: &Value,
    names: &mut BTreeSet<String>,
) -> Result<Value> {
    ensure!(op.is_object(), "invalid {method} operation");
    let id = op["operationId"].as_str().unwrap_or("");
    let mut cmd = command(path, method, id);
    if names.contains(&cmd) {
        cmd = if id.is_empty() {
            format!("{method}-{}", path.to_kebab_case())
        } else {
            id.to_kebab_case()
        };
    }
    ensure!(!names.contains(&cmd), "duplicate operation name {cmd}");
    let mut props = json!({});
    let mut locations = json!({});
    let mut required = BTreeSet::new();
    for block in [item, op] {
        if let Some(arr) = block.get("parameters") {
            for raw in arr.as_array().context("parameters must be an array")? {
                let param = reference(doc, raw)?;
                let key = param["name"].as_str().context("parameter without name")?;
                let location = param["in"].as_str().context("missing parameter location")?;
                ensure!(
                    matches!(location, "query" | "header" | "path"),
                    "unsupported {location} parameter"
                );
                ensure!(
                    locations.get(key).is_none() || locations[key] == location,
                    "duplicate parameter across locations: {key}"
                );
                let mut spec = schema(
                    doc,
                    param.get("schema").context("parameter schema required")?,
                )?;
                if let Some(desc) = param.get("description").and_then(Value::as_str)
                    && let Some(obj) = spec.as_object_mut()
                {
                    obj.entry("description").or_insert_with(|| json!(desc));
                }
                ensure!(
                    spec["type"] != "object"
                        && (spec["type"] != "array"
                            || location == "query" && param["explode"] != false),
                    "unsupported parameter encoding for {key}"
                );
                ensure!(
                    param.get("style").is_none_or(|v| v
                        == if location == "query" {
                            "form"
                        } else {
                            "simple"
                        }),
                    "unsupported parameter style"
                );
                locations[key] = json!(location);
                props[key] = spec;
                if location == "path" || param["required"] == true {
                    required.insert(key.to_owned());
                } else {
                    required.remove(key);
                }
            }
        }
    }
    for component in path.split('{').skip(1) {
        let (key, _) = component.split_once('}').context("malformed path")?;
        ensure!(locations[key] == "path", "missing path parameter {key}");
    }
    if let Some(raw) = op.get("requestBody") {
        let body = reference(doc, raw)?;
        let content = body["content"]
            .as_object()
            .context("requestBody missing content")?;
        let media = content
            .get("application/json")
            .or_else(|| {
                content
                    .iter()
                    .find(|(k, _)| k.ends_with("+json"))
                    .map(|(_, v)| v)
            })
            .context("only application/json bodies supported")?;
        ensure!(
            props.get("body").is_none(),
            "body parameter conflicts with JSON body"
        );
        let mut body_schema = schema(doc, media.get("schema").unwrap_or(&json!({})))?;
        if let Some(desc) = body.get("description").and_then(Value::as_str)
            && let Some(obj) = body_schema.as_object_mut()
        {
            obj.entry("description").or_insert_with(|| json!(desc));
        }
        props["body"] = body_schema;
        locations["body"] = json!("body");
        if body["required"] == true {
            required.insert("body".into());
        }
    }
    let base = resolve_server_url(op, item, doc)?;
    let auth = security(doc, op, &locations)?;
    names.insert(cmd.clone());
    Ok(json!({
        "command": cmd,
        "id": id,
        "summary": summary(op.get("summary").filter(|v| v.is_string()).unwrap_or(&op["description"])),
        "method": method.to_ascii_uppercase(),
        "path": path,
        "base": base,
        "locations": locations,
        "security": auth,
        "destructive": matches!(method,"post"|"put"|"patch"|"delete"),
        "input_schema": {
            "type": "object",
            "properties": props,
            "required": required,
            "additionalProperties": false
        }
    }))
}
fn command(path: &str, method: &str, id: &str) -> String {
    let resource = path
        .split('/')
        .rev()
        .find(|s| !s.is_empty() && !s.starts_with('{'))
        .unwrap_or("root")
        .to_kebab_case();
    let slug = id.to_kebab_case();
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

pub(super) fn compile(doc: &Value) -> Result<Value> {
    ensure!(
        doc["openapi"].as_str().is_some_and(|s| s.starts_with("3.")),
        "expected OpenAPI 3.x. For Swagger 2.0 convert locally with swagger2openapi input.json -o openapi.json and review servers and security before generation"
    );
    let mut commands = vec![];
    let mut unsupported = vec![];
    let mut names = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().context("missing paths")? {
        ensure!(
            path.starts_with('/')
                && !path.contains(['?', '#', '\\'])
                && !path.split('/').any(|p| matches!(p, "." | "..")),
            "invalid API path"
        );
        let item = reference(doc, item)?;
        for method in [
            "get", "post", "put", "patch", "delete", "head", "options", "trace",
        ] {
            let Some(op) = item.get(method) else { continue };
            match compile_operation(doc, path, item, method, op, &mut names) {
                Ok(compiled) => commands.push(compiled),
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
        bail!("no supported operations: {}", json!(unsupported));
    }
    let mut out = json!({"backend":"openapi","commands":commands});
    if !unsupported.is_empty() {
        out["unsupported_operations"] = json!(unsupported);
    }
    Ok(out)
}
