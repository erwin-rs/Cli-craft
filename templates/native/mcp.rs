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
    let mut result = match &opts.session {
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
        None => {
            // A screenshot would fill the context of the caller with base64.
            if !opts.full && opts.result_file.is_none() {
                let blocks = result.get_mut("content").and_then(Value::as_array_mut);
                for block in blocks.into_iter().flatten() {
                    if let Some(size) = block["data"].as_str().map(str::len).filter(|n| *n > 4096) {
                        block["data"] = json!(format!(
                            "[{} bytes left out. Save them with --unwrap --result-file NEW_FILE, or pass --full]",
                            size / 4 * 3
                        ));
                    }
                }
            }
            result
        }
    };
    scrub_value(&mut result, &secrets);
    if let Some((message, mut body)) = reported_failure(&result) {
        redact(&mut body);
        let code = [&body["code"], &body["error"]["code"], &body["status"], &body["error"]["status"], &body["error"]]
            .into_iter()
            .map(text)
            .find_map(|label| exit_for(&label));
        let mut err = failure_code(
            "MCP_TOOL_REPORTED_FAILURE",
            &format!("the tool answered with an error: {message}"),
        );
        reclassify(&mut err, code.or_else(|| stated_exit(&message)));
        return Err(err.with_details(json!({ "answer": body })));
    }
    Ok(result)
}

fn cli_error(e: &crate::mcp::client::CallError, op: &Value) -> CliError {
    if e.code == "MISSING_ENV_VAR"
        && let Some(problem) = crate::secrets::problem()
    {
        return auth_err(&e.code, &format!("{}: {problem}", e.message));
    }
    let mut err = match e.exit_code.as_i32() {
        2 => usage(&e.code, &e.message),
        3 => invalid_code(&e.code, &e.message),
        4 => auth_err(&e.code, &e.message),
        5 => transient_err(&e.code, &e.message),
        6 => not_found_err(&e.code, &e.message),
        _ => failure_code(&e.code, &e.message),
    };
    if e.code == "MCP_TOOL_ERROR" {
        let said = e.message.split_once("failed: ").map_or("", |(_, said)| said);
        reclassify(&mut err, stated_exit(said));
    }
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

/// Exit status of a well-known error name or HTTP status.
fn exit_for(label: &str) -> Option<i32> {
    match label.to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
        "401" | "403" | "no_auth" | "auth" | "unauthorized" | "unauthenticated" | "forbidden"
        | "permission_denied" | "not_logged_in" => Some(4),
        "404" | "410" | "not_found" => Some(6),
        "408" | "425" | "429" | "502" | "503" | "504" | "rate_limit" | "rate_limited"
        | "too_many_requests" | "timeout" | "unavailable" => Some(5),
        _ => None,
    }
}

/// The kind of an error text that announces it at the beginning: `Error (forbidden): ...`,
/// `[not_found] ...`, `Error 404 on GET ...` or `HTTP 429`.
fn stated_exit(message: &str) -> Option<i32> {
    let head: String = message.chars().take(60).collect();
    let marked = head
        .split_once(['(', '['])
        .filter(|(before, _)| before.trim().is_empty() || before.trim().eq_ignore_ascii_case("error"))
        .and_then(|(_, rest)| rest.split_once([')', ']']))
        .and_then(|(name, _)| exit_for(name.trim()));
    marked.or_else(|| {
        let words: Vec<&str> = head
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        words.windows(2).find_map(|pair| {
            let announced = ["error", "http", "status", "code"]
                .iter()
                .any(|w| pair[0].eq_ignore_ascii_case(w));
            (announced && pair[1].len() == 3).then(|| exit_for(pair[1])).flatten()
        })
    })
}

fn reclassify(err: &mut CliError, exit: Option<i32>) {
    let Some(exit) = exit else { return };
    let (message, code) = (err.message.clone(), err.code.clone());
    *err = match exit {
        4 => auth_err(&code, &message),
        5 => transient_err(&code, &message),
        _ => not_found_err(&code, &message),
    };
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
/// Images leave only their size: `--result-file` saves a single one as it is.
fn unwrap_text(result: &Value) -> Option<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut texts = vec![];
    let mut media = vec![];
    let mut raw = vec![];
    for block in result["content"].as_array()? {
        if let Some(text) = block["text"].as_str() {
            texts.push(text);
        } else {
            let bytes = STANDARD.decode(block["data"].as_str()?).ok()?;
            media.push(json!({"mime_type": block["mimeType"], "bytes": bytes.len()}));
            raw.push(bytes);
        }
    }
    if texts.is_empty() && media.is_empty() {
        return None;
    }
    let text = texts.join("\n");
    let mut out = serde_json::from_str(&text).unwrap_or_else(|_| json!({"text": text}));
    if !media.is_empty() {
        if !out.is_object() {
            out = json!({ "text": out });
        }
        out["media"] = json!(media);
        if let [_] = raw.as_slice() {
            let _ = crate::RAW.set(raw.remove(0));
            out["recovery_hint"] = json!("Repeat with --result-file NEW_FILE to save the file.");
        }
    }
    Some(out)
}

pub(super) fn plan(data: &Value, op: &Value, _: &Value, opts: &Options) -> Result<Value> {
    let mut plan = json!({"server": data["profile"]["name"], "tool": op["id"]});
    if let Some(session) = &opts.session {
        plan["keep_session"] = json!(session);
    }
    Ok(plan)
}
