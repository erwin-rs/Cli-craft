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

fn credentials(op: &Value, opts: &Options) -> Result<Vec<(Value, String)>> {
    let groups = op["security"]
        .as_array()
        .ok_or_else(|| invalid("missing security contract"))?;
    if groups.is_empty() {
        return match &opts.auth {
            None => Ok(vec![]),
            Some(var) => Ok(vec![(
                json!({"kind":"bearer","name":"Authorization","in":"header"}),
                read_secret(var)?,
            )]),
        };
    }
    let mut optional = false;
    for group in groups {
        let list = group
            .as_array()
            .ok_or_else(|| invalid("invalid security group"))?;
        if list.is_empty() {
            optional = true;
            continue;
        }
        if opts.auth.is_some() && (list.len() != 1 || groups.len() != 1) {
            return Err(invalid(
                "map compound authentication with --credential-env at generation",
            ));
        }
        let mut values = vec![];
        for spec in list {
            let Some(var) = opts.auth.as_deref().or_else(|| spec["env"].as_str()) else {
                break;
            };
            let Ok(secret) = read_secret(var) else { break };
            values.push((spec.clone(), secret));
        }
        if values.len() == list.len() {
            return Ok(values);
        }
    }
    if optional && opts.auth.is_none() {
        return Ok(vec![]);
    }
    Err(auth_err("MISSING_AUTH_ENV","required credentials unavailable").with_hint("Inspect schema security. Set the mapped variables or use --auth-env NAME for one scheme."))
}
fn read_secret(var: &str) -> Result<String> {
    env::var(var)
        .ok()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(|| {
            auth_err(
                "MISSING_AUTH_ENV",
                "missing or invalid credential environment variable",
            )
        })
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
    if (opts.auth.is_some() || op["security"].as_array().is_some_and(|a| !a.is_empty()))
        && base.starts_with("http://")
        && !is_loopback_http(base)
        && !opts.allow_insecure_http
    {
        return Err(invalid_code(
            "INSECURE_AUTH_URL",
            "refusing to send credentials over cleartext http:// to a non-loopback host; use https:// or pass --allow-insecure-http",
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
    let mut secrets = vec![];
    for (spec, raw) in credentials(op, opts)? {
        let name = string(&spec["name"]);
        if spec["in"] == "query" {
            pairs.push(format!("{}={}", encode(name), encode(&raw)));
            secrets.push(encode(&raw));
        } else {
            let value = match string(&spec["kind"]) {
                "basic" => {
                    use base64::{Engine, engine::general_purpose::STANDARD};
                    if !raw.contains(':') {
                        return Err(auth_err(
                            "INVALID_BASIC",
                            "expected user:password in environment",
                        ));
                    }
                    let encoded = STANDARD.encode(&raw);
                    secrets.push(encoded.clone());
                    format!("Basic {encoded}")
                }
                "bearer" => format!("Bearer {raw}"),
                _ => raw.clone(),
            };
            request = request.header(name, value);
        }
        secrets.push(raw);
    }
    if !pairs.is_empty() {
        path.push('?');
        path.push_str(&pairs.join("&"));
    }
    let request = request
        .uri(format!("{base}{path}"))
        .body(body)
        .map_err(|_| invalid("invalid HTTP request"))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(opts.timeout(op)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent.run(request).map_err(|_| {
        transient_err(
            "HTTP_TRANSPORT_FAILED",
            "HTTP transport failed or timed out",
        )
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let raw_err = response
            .body_mut()
            .with_config()
            .limit(512)
            .read_to_string()
            .unwrap_or_default();
        let snippet = if secrets.is_empty() {
            raw_err
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(240)
                .collect::<String>()
        } else {
            String::new()
        };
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
        .limit(crate::capture_bytes() as u64)
        .read_to_string()
        .map_err(|_| {
            failure_code(
                "RESPONSE_READ_FAILED",
                "unreadable or oversized HTTP response",
            )
        })?;
    if body.is_empty() {
        return Ok(json!({"status":status}));
    }
    if secrets.iter().any(|token| body.contains(token)) {
        return Err(failure_code(
            "CREDENTIAL_ECHO_BLOCKED",
            "withheld response containing a credential",
        ));
    }
    Ok(serde_json::from_str(&body).unwrap_or_else(|_| json!({"text":body})))
}
