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

/// Lowercase `host[:port]` of an absolute HTTP URL.
fn authority(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    Some(rest.split(['/', '?', '#']).next()?.to_ascii_lowercase())
}

fn is_loopback(url: &str) -> bool {
    let host_port = authority(url).unwrap_or_default();
    if let Some(after_bracket) = host_port.strip_prefix('[') {
        return after_bracket.starts_with("::1]");
    }
    matches!(
        host_port.split(':').next(),
        Some("localhost" | "127.0.0.1")
    )
}

fn read_secret(var: &str) -> Option<String> {

    crate::secrets::lookup(var).filter(|s| !s.chars().any(char::is_control))
}

/// Each outer entry of `security` is an alternative. Every scheme in a group is needed.
fn alternatives(op: &Value) -> Vec<Vec<Value>> {
    op["security"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .filter_map(|g| g.as_array().cloned())
                .collect()
        })
        .unwrap_or_default()
}

fn variables(op: &Value) -> Vec<String> {
    let mut names: Vec<String> = alternatives(op)
        .iter()
        .flatten()
        .filter_map(|spec| spec["env"].as_str().map(str::to_owned))
        .collect();
    names.dedup();
    names
}

fn credentials(op: &Value, opts: &Options) -> Result<Vec<(Value, String)>> {
    let groups = alternatives(op);
    if let Some(var) = &opts.auth {
        let secret = read_secret(var).ok_or_else(|| {
            auth_err(
                "MISSING_AUTH_ENV",
                &format!("environment variable '{var}' is missing, empty or invalid"),
            )
        })?;
        // A single scheme says where the value goes. Without one, send a bearer token.
        let single = groups.iter().find(|g| g.len() == 1).map(|g| g[0].clone());
        return match single {
            Some(spec) => Ok(vec![(spec, secret)]),
            None if groups.iter().all(Vec::is_empty) => Ok(vec![(
                json!({"kind":"bearer","name":"Authorization","in":"header"}),
                secret,
            )]),
            None => Err(invalid(
                "this operation needs several credentials, map them with --credential-env at generation",
            )),
        };
    }
    for group in groups.iter().filter(|g| !g.is_empty()) {
        let found: Vec<_> = group
            .iter()
            .filter_map(|spec| Some((spec.clone(), read_secret(spec["env"].as_str()?)?)))
            .collect();
        if found.len() == group.len() {
            return Ok(found);
        }
    }
    if groups.is_empty() || groups.iter().any(Vec::is_empty) {
        return Ok(vec![]);
    }
    let names = variables(op);
    let hint = if names.is_empty() {
        "Pass --auth-env NAME with the variable that holds the credential.".to_owned()
    } else {
        format!("Set {} in the environment, or pass --auth-env NAME.", names.join(" or "))
    };
        let cause = crate::secrets::problem()
        .map_or("required credentials unavailable".to_owned(), |p| {
            format!("required credentials unavailable: {p}")
        });
    Err(
        auth_err("MISSING_AUTH_ENV", &cause)
        .with_hint(&hint)
        .with_details(json!({"env": names})))
}

fn scalar(v: &Value) -> String {
    if v.is_null() { String::new() } else { text(v) }
}

/// `{"a":{"b":[1]}}` becomes `a[b][0]=1`, the encoding used by Stripe-style forms.
fn brackets(name: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(map) => map
            .iter()
            .for_each(|(k, x)| brackets(&format!("{name}[{k}]"), x, out)),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .for_each(|(i, x)| brackets(&format!("{name}[{i}]"), x, out)),
        _ => out.push((name.to_owned(), scalar(v))),
    }
}

fn pairs(name: &str, v: &Value, style: &str) -> Vec<(String, String)> {
    let joined = |sep: &str| {
        let parts: Vec<String> = match v {
            Value::Array(items) => items.iter().map(scalar).collect(),
            Value::Object(map) => map
                .iter()
                .flat_map(|(k, x)| [k.clone(), scalar(x)])
                .collect(),
            _ => vec![scalar(v)],
        };
        vec![(name.to_owned(), parts.join(sep))]
    };
    match style {
        "json" => vec![(name.to_owned(), v.to_string())],
        "csv" => joined(","),
        "space" => joined(" "),
        "pipe" => joined("|"),
        "deep" => {
            let mut out = vec![];
            brackets(name, v, &mut out);
            out
        }
        _ => match v {
            Value::Array(items) => items
                .iter()
                .map(|x| (name.to_owned(), scalar(x)))
                .collect(),
            Value::Object(map) => map.iter().map(|(k, x)| (k.clone(), scalar(x))).collect(),
            _ => vec![(name.to_owned(), scalar(v))],
        },
    }
}

fn read_upload(path: &str) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|_| {
        CliError::new(
            6,
            "UPLOAD_NOT_FOUND",
            "not_found",
            &format!("cannot read upload file '{path}'"),
        )
    })
}

fn form(op: &Value, body: &Value) -> Result<Vec<u8>> {
    let map = body
        .as_object()
        .ok_or_else(|| invalid("a form body must be a JSON object"))?;
    let mut fields = vec![];
    for (k, v) in map.iter().filter(|(_, v)| !v.is_null()) {
        let nested = v.is_object()
            || v.as_array()
                .is_some_and(|a| a.iter().any(|x| x.is_object() || x.is_array()));
        let style = op["styles"]["body"][k]
            .as_str()
            .unwrap_or(if nested { "deep" } else { "" });
        fields.extend(pairs(k, v, style));
    }
    Ok(fields
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes())
}

/// Fields listed in `files` hold local paths. Everything else is sent as text or JSON.
fn multipart(op: &Value, body: &Value) -> Result<(String, Vec<u8>)> {
    let map = body
        .as_object()
        .ok_or_else(|| invalid("a multipart body must be a JSON object"))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let boundary = format!("----{NAME}-{:x}-{nanos:x}", std::process::id());
    let quoted = |s: &str| s.replace(['"', '\r', '\n'], "_");
    let mut out = vec![];
    for (k, v) in map.iter().filter(|(_, v)| !v.is_null()) {
        let is_file = op["files"].as_array().is_some_and(|a| a.contains(&json!(k)));
        let items = match v {
            Value::Array(a) if is_file || a.iter().all(|x| !x.is_object() && !x.is_array()) => {
                a.clone()
            }
            _ => vec![v.clone()],
        };
        for item in items {
            out.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"", quoted(k)).bytes());
            if is_file {
                let path = string(&item);
                let bytes = read_upload(path)?;
                let name = std::path::Path::new(path)
                    .file_name()
                    .map_or("file".into(), |n| n.to_string_lossy());
                out.extend(
                    format!("; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", quoted(&name), media_type(&name)).bytes(),
                );
                out.extend(bytes);
            } else {
                if item.is_object() || item.is_array() {
                    out.extend(b"\r\nContent-Type: application/json");
                }
                out.extend(format!("\r\n\r\n{}", scalar(&item)).bytes());
            }
            out.extend(b"\r\n");
        }
    }
    out.extend(format!("--{boundary}--\r\n").bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), out))
}

fn reserved_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host" | "content-length" | "transfer-encoding" | "connection" | "proxy-authorization"
    )
}

struct Call {
    base: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    cookies: Vec<String>,
    body: Vec<u8>,
}

fn prepare(op: &Value, params: &Value, opts: &Options, upload: bool) -> Result<Call> {
    let base = opts
        .base
        .as_deref()
        .unwrap_or(string(&op["base"]))
        .trim_end_matches('/')
        .to_owned();
    if authority(&base).is_none_or(|host| host.is_empty()) || base.contains(['?', '#', '@', '{', '}', ' '])
    {
        return Err(invalid_code(
            "INVALID_BASE_URL",
            &format!("'{base}' is not an absolute API root without credentials, query or fragment"),
        )
        .with_hint("Pass --base-url https://HOST/ROOT, or regenerate with cli-craft generate --base-url URL."));
    }
    let mut call = Call {
        base,
        path: String::new(),
        query: vec![],
        headers: vec![],
        cookies: vec![],
        body: vec![],
    };
    let wire_path = string(&op["path"]);
    let (path, fixed) = wire_path.split_once('?').unwrap_or((wire_path, ""));
    call.path = path.to_owned();
    for part in fixed.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        call.query.push((k.to_owned(), v.to_owned()));
    }
    for (k, v) in params
        .as_object()
        .ok_or_else(|| invalid("expected parameters"))?
    {
        let name = op["wire"][k].as_str().unwrap_or(k);
        let style = op["styles"][k].as_str().unwrap_or("");
        let location = string(&op["locations"][k]);
        if v.is_null() && location != "body" {
            continue;
        }
        match location {
            "path" => {
                let raw = pairs(name, v, if style.is_empty() { "csv" } else { style })
                    .into_iter()
                    .map(|(_, x)| x)
                    .collect::<Vec<_>>()
                    .join(",");
                if matches!(raw.as_str(), "." | ".." | "")
                    || raw.contains(['/', '\\', '%'])
                    || raw.chars().any(char::is_control)
                {
                    return Err(invalid_code("INVALID_PATH_PARAM", "invalid path component"));
                }
                call.path = call.path.replace(&format!("{{{name}}}"), &encode(&raw));
            }
            "query" => call.query.extend(pairs(name, v, style)),
            "cookie" => call.cookies.extend(
                pairs(name, v, "csv")
                    .into_iter()
                    .map(|(n, x)| format!("{n}={}", encode(&x))),
            ),
            "header" => {
                if reserved_header(name) {
                    return Err(invalid_code("RESERVED_HEADER", "reserved HTTP header"));
                }
                let style = if style.is_empty() { "csv" } else { style };
                call.headers
                    .extend(pairs(name, v, style).into_iter().map(|(_, x)| (name.to_owned(), x)));
            }
            "body" => {
                let media = op["media"].as_str().unwrap_or("application/json");
                let (media, bytes) = match string(&op["encoding"]) {
                    "form" => (media.to_owned(), form(op, v)?),
                    "multipart" if upload => multipart(op, v)?,
                    "multipart" => (media.to_owned(), vec![]),
                    "file" if upload => (media.to_owned(), read_upload(string(v))?),
                    "file" => (media.to_owned(), vec![]),
                    "text" => (media.to_owned(), scalar(v).into_bytes()),
                    _ => (media.to_owned(), v.to_string().into_bytes()),
                };
                call.headers.push(("Content-Type".into(), media));
                call.body = bytes;
            }
            _ => return Err(invalid("unsupported parameter location")),
        }
    }
    if call.path.contains('{') {
        return Err(invalid_code(
            "MISSING_PATH_PARAM",
            "a path parameter has no value",
        ));
    }
    Ok(call)
}

type Pairs = Vec<(String, String)>;

/// Extra headers may read a secret with `--http-header 'X-Key: env:NAME'`.
fn extra_headers(opts: &Options) -> Result<(Pairs, Vec<String>)> {
    let mut headers = vec![];
    let mut secrets = vec![];
    for (name, value) in &opts.headers {
        if reserved_header(name) {
            return Err(invalid_code("RESERVED_HEADER", "reserved HTTP header"));
        }
        let value = if let Some(var) = value.strip_prefix("env:") {
            let secret = read_secret(var).ok_or_else(|| {
                auth_err("MISSING_AUTH_ENV", &format!("environment variable '{var}' is missing"))
            })?;
            secrets.push(secret.clone());
            secret
        } else if is_secret_name(name) {
            return Err(invalid_code(
                "SECRET_IN_ARGUMENT",
                &format!("do not write credentials in arguments, use --http-header '{name}: env:VARIABLE'"),
            ));
        } else {
            value.clone()
        };
        headers.push((name.clone(), value));
    }
    Ok((headers, secrets))
}

/// Attach credentials only where the contract or the user allows them.
fn authorize(call: &mut Call, op: &Value, opts: &Options) -> Result<Vec<String>> {
    let (extra, mut secrets) = extra_headers(opts)?;
    let found = credentials(op, opts)?;
    if !found.is_empty() || !secrets.is_empty() {
        if call.base.starts_with("http://") && !is_loopback(&call.base) && !opts.allow_insecure_http {
            return Err(invalid_code(
                "INSECURE_AUTH_URL",
                "refusing to send credentials over cleartext http:// to a non-loopback host; use https:// or pass --allow-insecure-http",
            ));
        }
        let expected = authority(string(&op["base"]));
        if expected.is_some()
            && expected != authority(&call.base)
            && !is_loopback(&call.base)
            && !opts.trust_base_url
        {
            return Err(invalid_code(
                "CREDENTIAL_HOST_MISMATCH",
                &format!(
                    "refusing to send credentials to '{}', this contract belongs to '{}'",
                    authority(&call.base).unwrap_or_default(),
                    expected.unwrap_or_default()
                ),
            )
            .with_hint("Pass --trust-base-url only when the user confirmed that host."));
        }
    }
    call.headers.extend(extra);
    for (spec, raw) in found {
        let name = string(&spec["name"]);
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
        match string(&spec["in"]) {
            "query" => {
                secrets.push(encode(&raw));
                call.query.push((name.to_owned(), value));
            }
            "cookie" => {
                secrets.push(encode(&raw));
                call.cookies.push(format!("{name}={}", encode(&value)));
            }
            _ => call.headers.push((name.to_owned(), value)),
        }
        secrets.push(raw);
    }
    // Longest first, so a value contained in another one cannot leave fragments behind.
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    Ok(secrets)
}

fn url(call: &Call) -> String {
    let query = call
        .query
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let mark = if query.is_empty() { "" } else { "?" };
    format!("{}{}{mark}{query}", call.base, call.path)
}

pub(super) fn plan(_: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    let call = prepare(op, params, opts, false)?;
    let mut probe = prepare(op, params, opts, false)?;
    let auth = match authorize(&mut probe, op, opts) {
        Ok(secrets) => json!({"ready": true, "sent": !secrets.is_empty()}),
        Err(e) if e.exit == 4 => json!({"ready": false, "problem": e.message, "hint": e.hint}),
        Err(e) => return Err(e),
    };
    let mut out = json!({
        "method": op["method"],
        "path": op["path"],
        "url": url(&call),
        "auth": auth,
    });
    if !op["media"].is_null() && params.get("body").is_some() {
        out["content_type"] = op["media"].clone();
    }
    Ok(out)
}

/// Reads may follow redirects on the same host. Writes and other hosts never do.
fn redirect(from: &str, location: &str) -> Option<String> {
    let host = authority(from)?;
    if location.starts_with('/') && !location.starts_with("//") {
        let scheme = from.split_once("://")?.0;
        return Some(format!("{scheme}://{host}{location}"));
    }
    let safe = authority(location)? == host
        && (location.starts_with("https://") || from.starts_with("http://"));
    safe.then(|| location.to_owned())
}

fn retry_after(headers: &ureq::http::HeaderMap) -> Option<u64> {
    let seconds: u64 = headers.get("retry-after")?.to_str().ok()?.trim().parse().ok()?;
    seconds.checked_mul(1000)
}

pub(super) fn run(_: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    // Intentionally select `ring` to avoid pulling `aws-lc-sys` and requiring CMake.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut call = prepare(op, params, opts, true)?;
    let secrets = authorize(&mut call, op, opts)?;
    let has = |name: &str| call.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    let mut defaults = vec![];
    if !has("accept") {
        defaults.push(("Accept".to_owned(), "application/json, */*;q=0.5".to_owned()));
    }
    if !has("user-agent") {
        defaults.push(("User-Agent".to_owned(), format!("{NAME} (cli-craft client)")));
    }
    call.headers.extend(defaults);
    if !call.cookies.is_empty() {
        call.headers.push(("Cookie".into(), call.cookies.join("; ")));
    }
    let method = string(&op["method"]).to_owned();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(opts.timeout(op)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut target = url(&call);
    let mut hops = 0;
    let mut response = loop {
        let mut request = ureq::http::Request::builder()
            .method(method.as_str())
            .uri(&target);
        for (name, value) in &call.headers {
            request = request.header(name, value);
        }
        let request = request
            .body(call.body.clone())
            .map_err(|_| invalid("invalid HTTP request, check header and parameter characters"))?;
        let response = agent.run(request).map_err(|e| {
            transient_err(
                "HTTP_TRANSPORT_FAILED",
                &format!("HTTP transport failed: {}", scrub(&e.to_string(), &secrets)),
            )
        })?;
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if (300..400).contains(&response.status().as_u16())
            && matches!(method.as_str(), "GET" | "HEAD")
            && hops < 5
            && let Some(next) = location.and_then(|l| redirect(&target, &l))
        {
            target = next;
            hops += 1;
            continue;
        }
        break response;
    };
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if !(200..300).contains(&status) {
        let wait = retry_after(response.headers());
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(|l| scrub(l, &secrets));
        let raw = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()
            .unwrap_or_default();
        let clean = scrub(&String::from_utf8_lossy(&raw), &secrets);
        let snippet: String = clean
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(400)
            .collect();
        let mut details = json!({ "status": status });
        if let Ok(mut parsed) = serde_json::from_str::<Value>(&clean)
            && clean.len() <= 8192
        {
            redact(&mut parsed);
            details["body"] = parsed;
        }
        if let Some(location) = &location {
            details["location"] = json!(location);
        }
        let msg = match (snippet.is_empty(), &location) {
            (_, Some(to)) => format!("HTTP {status} redirects to {to}"),
            (true, None) => format!("HTTP {status}"),
            (false, None) => format!("HTTP {status}: {snippet}"),
        };
        let code = format!("HTTP_{status}");
        let mut err = match status {
            400 | 422 => invalid_code(&code, &msg),
            401 | 403 => auth_err(&code, &msg),
            404 | 410 => not_found_err(&code, &msg),
            408 | 425 | 429 | 500..=599 => transient_err(&code, &msg),
            _ => failure_code(&code, &msg),
        };
        if location.is_some() {
            err = err.with_hint("Redirects to another host or after a write are not followed. Check --base-url.");
        }
        err.retry_after_ms = wait;
        return Err(err.with_details(details));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(crate::capture_bytes() as u64)
        .read_to_vec()
        .map_err(|_| {
            failure_code(
                "RESPONSE_READ_FAILED",
                "unreadable response, or larger than --capture-bytes",
            )
        })?;
    if bytes.is_empty() {
        return Ok(json!({"status":status}));
    }
    match String::from_utf8(bytes) {
        Ok(body) => {
            let mut value =
                serde_json::from_str(&body).unwrap_or_else(|_| json!({"text":body}));
            scrub_value(&mut value, &secrets);
            Ok(value)
        }
        Err(e) => {
            let bytes = e.into_bytes();
            let size = bytes.len();
            let _ = crate::RAW.set(bytes);
            Ok(json!({
                "binary": true,
                "bytes": size,
                "content_type": content_type,
                "recovery_hint": "Repeat a safe read with --result-file NEW_FILE to save the content."
            }))
        }
    }
}

/// Type of an uploaded file. Some APIs reject the generic one.
fn media_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext).to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}
