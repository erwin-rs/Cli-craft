use super::*;

pub(super) fn run(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    let profile: crate::mcp::McpServerProfile = serde_json::from_value(data["profile"].clone())
        .map_err(|_| failure_code("INVALID_MCP_PROFILE", "invalid server profile"))?;

    crate::mcp::client::use_secret_lookup(crate::secrets::lookup);
    let result = crate::mcp::client::call_tool_with_timeout(
        &profile,
        string(&op["id"]),
        params,
        opts.timeout(op),
    )
    .map_err(|e| {
        let exit = e.exit_code.as_i32();
        let mut err = match exit {
            2 => usage(&e.code, &e.message),
            3 => invalid_code(&e.code, &e.message),
            4 => auth_err(&e.code, &e.message),
            5 => transient_err(&e.code, &e.message),
            6 => not_found_err(&e.code, &e.message),
            _ => failure_code(&e.code, &e.message),
        };
        if !e.recovery_hint.is_empty() {
            err = err.with_hint(&e.recovery_hint);
        }
        if !e.details.is_null() && e.details != json!({}) {
            err = err.with_details(e.details.clone());
        }
        err
    })?;
    let secrets: Vec<String> = profile
        .header_env
        .values()
        .filter_map(|key| crate::secrets::lookup(key))
        .filter(|secret| !secret.is_empty())
        .collect();
    let mut result = match result.get("structuredContent").filter(|v| !v.is_null()) {
        Some(structured) => structured.clone(),
        None if opts.unwrap => unwrap_text(&result).unwrap_or(result),
        None => result,
    };
    scrub_value(&mut result, &secrets);
    Ok(result)
}

/// Many servers return JSON inside a text block. Expose it, so filters can reach the fields.
fn unwrap_text(result: &Value) -> Option<Value> {
    let blocks: Option<Vec<&str>> = result["content"]
        .as_array()?
        .iter()
        .map(|block| block["text"].as_str())
        .collect();
    let text = blocks.filter(|b| !b.is_empty())?.join("\n");
    Some(serde_json::from_str(&text).unwrap_or_else(|_| json!({"text": text})))
}

pub(super) fn plan(data: &Value, op: &Value, _: &Value, _: &Options) -> Result<Value> {
    Ok(json!({"server": data["profile"]["name"], "tool": op["id"]}))
}
