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

fn is_loopback_http(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("http://") else {
        return false;
    };
    let host_port = rest.split('/').next().unwrap_or("");
    if let Some(after_bracket) = host_port.strip_prefix('[') {
        return after_bracket.starts_with("::1]");
    }
    let host = host_port.split(':').next().unwrap_or("");
    matches!(host, "localhost" | "127.0.0.1")
}

fn sanitize_snippet(raw: &str, secret: Option<&str>) -> String {
    let scrubbed = match secret {
        Some(tok) if !tok.is_empty() => raw.replace(tok, "[REDACTED]"),
        _ => raw.to_owned(),
    };
    scrubbed
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect()
}

pub(super) fn run(_: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    // Intentionally select `ring` to avoid pulling `aws-lc-sys` and requiring CMake.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let base = opts
        .base
        .as_deref()
        .unwrap_or(string(&op["base"]))
        .trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://"))
        || base.contains(['?', '#', '@', '{', '}'])
    {
        return Err(invalid_code(
            "INVALID_BASE_URL",
            "supply an absolute --base-url without credentials, query or fragments",
        ));
    }
    if opts.auth.is_some()
        && base.starts_with("http://")
        && !is_loopback_http(base)
        && !opts.allow_insecure_http
    {
        return Err(invalid_code(
            "INSECURE_AUTH_URL",
            "refusing to send bearer token over cleartext http:// to a non-loopback host; use https:// or pass --allow-insecure-http",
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
                    return Err(invalid_code("INVALID_PATH_PARAM", "invalid path component"));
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
                    return Err(invalid_code("RESERVED_HEADER", "reserved HTTP header"));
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
            .ok_or_else(|| {
                auth_err(
                    "MISSING_AUTH_ENV",
                    &format!("missing or empty bearer environment variable '{var}'"),
                )
            })?;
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
        .map_err(|e| transient_err("HTTP_TRANSPORT_FAILED", &format!("HTTP transport failed: {e}")))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let raw_err = response
            .body_mut()
            .with_config()
            .limit(512)
            .read_to_string()
            .unwrap_or_default();
        let snippet = sanitize_snippet(&raw_err, secret.as_deref());
        let msg = if snippet.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {snippet}")
        };
        let code = format!("HTTP_{status}");
        let mut err = match status {
            400 | 422 => invalid_code(&code, &msg),
            401 | 403 => auth_err(&code, &msg),
            404 => not_found_err(&code, &msg),
            429 | 500..=599 => transient_err(&code, &msg),
            _ => failure_code(&code, &msg),
        };
        err = err.with_details(json!({ "status": status }));
        return Err(err);
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .map_err(|_| failure_code("RESPONSE_READ_FAILED", "unreadable or oversized HTTP response"))?;
    if body.is_empty() {
        return Ok(json!({"status":status}));
    }
    if let Some(token) = secret
        && body.contains(&token)
    {
        return Err(failure_code(
            "CREDENTIAL_ECHO_BLOCKED",
            "withheld response containing bearer credential",
        ));
    }
    Ok(serde_json::from_str(&body).unwrap_or_else(|_| json!({"text":body})))
}
