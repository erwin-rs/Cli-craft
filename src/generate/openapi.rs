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
            for key in [
                "example",
                "examples",
                "default",
                "externalDocs",
                "description",
            ] {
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
        "expected OpenAPI 3.x"
    );
    let mut commands = vec![];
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
            ensure!(names.insert(cmd.clone()), "duplicate operation name {cmd}");
            let mut props = json!({});
            let mut locations = json!({});
            let mut required = BTreeSet::new();
            for block in [item, op] {
                if let Some(arr) = block.get("parameters") {
                    for raw in arr.as_array().context("parameters must be an array")? {
                        let param = reference(doc, raw)?;
                        let key = param["name"].as_str().context("parameter without name")?;
                        let location =
                            param["in"].as_str().context("missing parameter location")?;
                        ensure!(
                            matches!(location, "query" | "header" | "path"),
                            "unsupported {location} parameter"
                        );
                        ensure!(
                            locations.get(key).is_none() || locations[key] == location,
                            "duplicate parameter across locations: {key}"
                        );
                        let spec = schema(
                            doc,
                            param.get("schema").context("parameter schema required")?,
                        )?;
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
                let media = body["content"]
                    .get("application/json")
                    .context("only application/json bodies supported")?;
                ensure!(
                    props.get("body").is_none(),
                    "body parameter conflicts with JSON body"
                );
                props["body"] = schema(doc, media.get("schema").unwrap_or(&json!({})))?;
                locations["body"] = json!("body");
                if body["required"] == true {
                    required.insert("body".into());
                }
            }
            let base = [op, item, doc]
                .iter()
                .find_map(|obj| obj["servers"][0]["url"].as_str())
                .unwrap_or("");
            ensure!(
                !base.contains(['@', '?', '#']) && !base.chars().any(char::is_whitespace),
                "remove credentials, queries or fragments from server URL"
            );
            commands.push(json!({"command":cmd,"id":id,"summary":summary(&op["summary"]),"method":method.to_ascii_uppercase(),"path":path,"base":base,"locations":locations,"destructive":method=="delete","input_schema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}));
        }
    }
    Ok(json!({"backend":"openapi","commands":commands}))
}
