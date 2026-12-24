use super::*;

pub(super) fn run(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    let profile: crate::mcp::McpServerProfile = serde_json::from_value(data["profile"].clone())
        .map_err(|_| failure_code("INVALID_MCP_PROFILE", "invalid server profile"))?;

    if op["builtin"] == "sessions" {
        return crate::mcp::sessions::manage(&NAME.to_string(), params["stop"].as_str())
            .map_err(|e| cli_error(&e, op));
    }
    crate::mcp::client::use_secret_lookup(crate::secrets::lookup);
    let (tool, timeout) = (string(&op["id"]), opts.timeout(op));
    let result = match &opts.session {
        Some(session) => crate::mcp::sessions::call(
            &profile,
            &NAME.to_string(),
            session,
            tool,
            params,
            timeout,
        ),
        None => crate::mcp::client::call_tool_with_timeout(&profile, tool, params, timeout),
    }
    .map_err(|e| cli_error(&e, op))?;
    let secrets: Vec<String> = profile
        .header_env
        .values()
        .filter_map(|key| crate::secrets::lookup(key))
        .filter(|secret| !secret.is_empty())
        .collect();
    let mut result = match result.get("structuredContent").filter(|v| !v.is_null()) {
        // Some servers wrap a plain answer: {"result": "{...}"}.
        Some(structured) if opts.unwrap => match lone_result(structured) {
            Some(Value::String(text)) => {
                serde_json::from_str(text).unwrap_or_else(|_| json!({ "text": text }))
            }
            Some(inner) => inner.clone(),
            None => structured.clone(),
        },
        Some(structured) => structured.clone(),
        None if opts.unwrap => unwrap_text(&result).unwrap_or(result),
        None => result,
    };
    scrub_value(&mut result, &secrets);
    if let Some((message, mut body)) = reported_failure(&result) {
        redact(&mut body);
        return Err(failure_code(
            "MCP_TOOL_REPORTED_FAILURE",
            &format!("the tool answered with an error: {message}"),
        )
        .with_details(json!({ "answer": body })));
    }
    Ok(result)
}

fn cli_error(e: &crate::mcp::client::CallError, op: &Value) -> CliError {
    let mut err = match e.exit_code.as_i32() {
        2 => usage(&e.code, &e.message),
        3 => invalid_code(&e.code, &e.message),
        4 => auth_err(&e.code, &e.message),
        5 => transient_err(&e.code, &e.message),
        6 => not_found_err(&e.code, &e.message),
        _ => failure_code(&e.code, &e.message),
    };
    // Hints of the shared engine name commands that this client does not have.
    let hint = e.recovery_hint.as_str();
    if hint.contains("mcp tools") {
        err = err.with_hint(&format!("Check the parameters with '{NAME} schema {}'.", string(&op["command"])));
    } else if hint.contains("mcp daemon") {
        err = err.with_hint(&format!("Check the open sessions with '{NAME} sessions' and retry."));
    } else if !hint.is_empty() {
        err = err.with_hint(hint);
    }
    if !e.details.is_null() && e.details != json!({}) {
        let mut details = e.details.clone();
        redact(&mut details);
        err = err.with_details(details);
    }
    err
}

fn lone_result(v: &Value) -> Option<&Value> {
    v.as_object().filter(|map| map.len() == 1)?.get("result")
}

/// Many servers answer a failure as if it were a result. Only accept unmistakable shapes:
/// `{"ok": false, "error": ...}` or an object that holds nothing besides the error.
fn reported_failure(result: &Value) -> Option<(String, Value)> {
    let text = lone_result(result).or_else(|| match result["content"].as_array()?.as_slice() {
        [only] => only.get("text"),
        _ => None,
    });
    let body = match text.unwrap_or(result) {
        Value::String(s) if s.trim_start().starts_with('{') => serde_json::from_str(s).ok()?,
        other => other.clone(),
    };
    let map = body.as_object()?;
    let stated = |e: &&Value| e.as_str().is_some_and(|s| !s.is_empty()) || e.is_object();
    let refused = ["ok", "success"].iter().any(|key| map.get(*key) == Some(&json!(false)));
    let only_error = map.keys().all(|key| {
        matches!(
            key.as_str(),
            "error" | "message" | "code" | "status" | "status_code" | "details" | "detail"
                | "hint" | "ok" | "success" | "request_id" | "type"
        )
    });
    let claims_success = ["ok", "success"].iter().any(|key| map.get(*key) == Some(&json!(true)));
    // After a refusal the reason may also be `message` or `data.error`.
    let nested = map.get("data").and_then(|data| data.get("error"));
    let error = map.get("error").filter(stated).or_else(|| {
        nested
            .or_else(|| map.get("message"))
            .filter(|_| refused)
            .filter(stated)
    })?;
    if !refused && (!only_error || claims_success) {
        return None;
    }
    let message: String = [error, &error["message"], map.get("message").unwrap_or(&Value::Null)]
        .into_iter()
        .find_map(Value::as_str)
        .unwrap_or("see details")
        .chars()
        .take(500)
        .collect();
    Some((message, body))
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

pub(super) fn plan(data: &Value, op: &Value, _: &Value, opts: &Options) -> Result<Value> {
    let mut plan = json!({"server": data["profile"]["name"], "tool": op["id"]});
    if let Some(session) = &opts.session {
        plan["keep_session"] = json!(session);
    }
    Ok(plan)
}
