//! Convert Swagger 2.0 into the OpenAPI 3 shape that the compiler reads.
use super::*;

fn rename_refs(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(Value::String(target)) = map.get_mut("$ref") {
                for (old, new) in [
                    ("#/definitions/", "#/components/schemas/"),
                    ("#/parameters/", "#/x-parameters/"),
                    ("#/responses/", "#/x-responses/"),
                ] {
                    if let Some(rest) = target.strip_prefix(old) {
                        *target = format!("{new}{rest}");
                    }
                }
            }
            map.values_mut().for_each(rename_refs);
        }
        Value::Array(items) => items.iter_mut().for_each(rename_refs),
        _ => {}
    }
}

const SCHEMA_KEYS: &[&str] = &[
    "type",
    "format",
    "items",
    "enum",
    "default",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "minItems",
    "maxItems",
    "uniqueItems",
    "pattern",
    "multipleOf",
];

fn inline_schema(param: &Value) -> Value {
    let mut out = json!({});
    for key in SCHEMA_KEYS {
        if let Some(v) = param.get(*key) {
            out[*key] = v.clone();
        }
    }
    if out["type"] == "file" {
        out = json!({"type": "string", "format": "binary"});
    }
    out
}

fn operation(doc: &Value, item: &Value, op: &Value) -> Value {
    let mut out = op.clone();
    let mut params: Vec<Value> = vec![];
    let mut fields = json!({});
    let mut required = vec![];
    let mut has_file = false;
    let mut body = None;
    for raw in [item, op]
        .iter()
        .filter_map(|b| b["parameters"].as_array())
        .flatten()
    {
        let param = match raw["$ref"].as_str().and_then(|r| r.strip_prefix('#')) {
            Some(pointer) => doc.pointer(pointer).unwrap_or(raw),
            None => raw,
        };
        let name = param["name"].as_str().unwrap_or_default();
        match param["in"].as_str() {
            Some("body") => body = Some(param),
            Some("formData") => {
                has_file |= param["type"] == "file";
                let mut field = inline_schema(param);
                if let Some(text) = param.get("description") {
                    field["description"] = text.clone();
                }
                fields[name] = field;
                if param["required"] == true {
                    required.push(json!(name));
                }
            }
            _ => {
                let mut next = json!({
                    "name": name, "in": param["in"], "required": param["required"] == true,
                    "schema": inline_schema(param),
                });
                if let Some(text) = param.get("description") {
                    next["description"] = text.clone();
                }
                // Swagger joins lists with commas unless collectionFormat says otherwise.
                if param["type"] == "array" && param["in"] == "query" {
                    let (style, explode) = match param["collectionFormat"].as_str() {
                        Some("multi") => ("form", true),
                        Some("ssv") => ("spaceDelimited", false),
                        Some("pipes") => ("pipeDelimited", false),
                        _ => ("form", false),
                    };
                    next["style"] = json!(style);
                    next["explode"] = json!(explode);
                }
                params.push(next);
            }
        }
    }
    out["parameters"] = json!(params);
    let consumes: Vec<&str> = op["consumes"]
        .as_array()
        .or_else(|| doc["consumes"].as_array())
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if let Some(param) = body {
        let mut content = json!({});
        for media in if consumes.is_empty() {
            vec!["application/json"]
        } else {
            consumes.clone()
        } {
            content[media] = json!({"schema": param["schema"]});
        }
        out["requestBody"] = json!({"required": param["required"] == true, "content": content});
    } else if fields.as_object().is_some_and(|f| !f.is_empty()) {
        let media = if has_file
            || (consumes.contains(&"multipart/form-data")
                && !consumes.contains(&"application/x-www-form-urlencoded"))
        {
            "multipart/form-data"
        } else {
            "application/x-www-form-urlencoded"
        };
        let mut content = json!({});
        content[media] =
            json!({"schema": {"type": "object", "properties": fields, "required": required}});
        out["requestBody"] = json!({"required": !required.is_empty(), "content": content});
    }
    if let Some(responses) = out.get_mut("responses").and_then(Value::as_object_mut) {
        for reply in responses.values_mut() {
            if let Some(schema) = reply.get("schema").cloned() {
                reply["content"] = json!({"application/json": {"schema": schema}});
            }
        }
    }
    out
}

pub(super) fn convert(source: &Value) -> Result<Value> {
    let mut doc = source.clone();
    rename_refs(&mut doc);
    if let Some(map) = doc.as_object_mut() {
        for (old, new) in [("parameters", "x-parameters"), ("responses", "x-responses")] {
            if let Some(v) = map.remove(old) {
                map.insert(new.into(), v);
            }
        }
    }
    let mut schemes = json!({});
    if let Some(defs) = doc["securityDefinitions"].as_object() {
        for (name, def) in defs {
            schemes[name] = match def["type"].as_str() {
                Some("basic") => json!({"type": "http", "scheme": "basic"}),
                _ => def.clone(),
            };
        }
    }
    let host = doc["host"].as_str().unwrap_or("");
    let root = doc["basePath"].as_str().unwrap_or("");
    let server = if host.is_empty() {
        root.to_owned()
    } else {
        let offered = doc["schemes"].as_array().cloned().unwrap_or_default();
        let plain = offered.contains(&json!("http")) && !offered.contains(&json!("https"));
        format!("{}://{host}{root}", if plain { "http" } else { "https" })
    };
    let mut paths = json!({});
    for (path, item) in doc["paths"].as_object().context("missing paths")? {
        let mut next = json!({});
        for method in openapi::METHODS {
            if let Some(op) = item.get(*method) {
                next[*method] = operation(&doc, item, op);
            }
        }
        paths[path] = next;
    }
    let mut out = json!({
        "openapi": "3.0.3",
        "info": doc["info"],
        "paths": paths,
        "components": {"schemas": doc["definitions"], "securitySchemes": schemes},
        "x-parameters": doc["x-parameters"],
        "x-responses": doc["x-responses"],
    });
    if !server.is_empty() {
        out["servers"] = json!([{"url": server}]);
    }
    if let Some(security) = doc.get("security") {
        out["security"] = security.clone();
    }
    Ok(out)
}
