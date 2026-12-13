use super::*;
fn encode(value: &str) -> String {
    let mut encoded = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            encoded.push(b as char)
        } else {
            encoded.push_str(&format!("%{b:02X}"))
        }
    }
    encoded
}
pub(super) fn run(_: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    let base = opts
        .base
        .as_deref()
        .unwrap_or(string(&op["base"]))
        .trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://"))
        || base.contains(['?', '#', '@', '{', '}'])
    {
        return Err(invalid(
            "supply an absolute --base-url without credentials, query or fragments",
        ));
    }
    let mut path = text(&op["path"]);
    let mut pairs = vec![];
    let mut request = ureq::http::Request::builder()
        .method(string(&op["method"]))
        .header("Accept", "application/json");
    let mut body = Vec::new();
    for (k, v) in params
        .as_object()
        .ok_or_else(|| invalid("expected parameters"))?
    {
        let raw = text(v);
        match string(&op["locations"][k]) {
            "path" => {
                if matches!(raw.as_str(), "." | ".." | "")
                    || raw.contains(['/', '\\', '%'])
                    || raw.chars().any(char::is_control)
                {
                    return Err(invalid("invalid path component"));
                }
                path = path.replace(&format!("{{{k}}}"), &encode(&raw));
            }
            "query" => {
                let values = v
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(v));
                for part in values {
                    pairs.push(format!("{}={}", encode(k), encode(&text(part))));
                }
            }
            "header" => {
                if matches!(
                    k.to_ascii_lowercase().as_str(),
                    "host" | "content-length" | "transfer-encoding" | "connection"
                ) {
                    return Err(invalid("reserved HTTP header"));
                }
                request = request.header(k, raw)
            }
            "body" => {
                body = v.to_string().into_bytes();
                request = request.header("Content-Type", "application/json")
            }
            _ => return Err(invalid("unsupported parameter location")),
        }
    }
    if !pairs.is_empty() {
        path.push('?');
        path.push_str(&pairs.join("&"));
    }
    let mut secret = None;
    if let Some(var) = &opts.auth {
        let token = env::var(var)
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| (4, "missing bearer environment variable".into()))?;
        request = request.header("Authorization", format!("Bearer {token}"));
        secret = Some(token);
    }
    let request = request
        .uri(format!("{base}{path}"))
        .body(body)
        .map_err(|_| invalid("invalid HTTP request"))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .run(request)
        .map_err(|_| (5, "HTTP transport failed".into()))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err((
            match status {
                401 | 403 => 4,
                404 => 6,
                429 | 500..=599 => 5,
                _ => 1,
            },
            format!("HTTP {status}"),
        ));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .map_err(|_| failure("unreadable or oversized HTTP response"))?;
    if body.is_empty() {
        return Ok(json!({"status":status}));
    }
    if let Some(token) = secret
        && body.contains(&token)
    {
        return Err(failure("withheld response containing bearer credential"));
    }
    Ok(serde_json::from_str(&body).unwrap_or_else(|_| json!({"text":body})))
}
