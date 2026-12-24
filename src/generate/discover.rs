use super::*;
use crate::{
    core::storage::XdgPaths,
    mcp::{self, McpServerProfile, McpTransport},
};
use std::process::Command;
use std::time::Duration;

fn executable(s: &str) -> Result<String> {
    ensure!(
        !s.trim().is_empty() && !s.chars().any(char::is_control),
        "invalid executable"
    );
    if s.contains('/') && !s.starts_with('/') {
        return Ok(fs::canonicalize(s)?.to_string_lossy().into_owned());
    }
    Ok(s.to_string())
}

fn profile(source: &str) -> Result<McpServerProfile> {
    let path = Path::new(source);
    let profile = if path.is_file() {
        let mut doc = document(path)?;
        if let Some(servers) = doc.get("mcpServers") {
            let servers = servers.as_object().context("expected mcpServers object")?;
            ensure!(servers.len() == 1, "supply exactly one MCP profile");
            doc = servers.values().next().context("missing profile")?.clone();
        }
        let obj = doc.as_object_mut().context("invalid MCP profile")?;
        ensure!(
            obj.keys().all(|k| matches!(
                k.as_str(),
                "name" | "transport" | "command" | "args" | "url" | "header_env" | "idle_secs"
            )),
            "unknown profile keys. Use inherited environment and header_env names only"
        );
        let transport = if obj.contains_key("command") {
            "stdio"
        } else {
            "http"
        };
        for (k, v) in [
            ("name", json!("backend")),
            ("idle_secs", json!(300)),
            ("transport", json!(transport)),
            ("args", json!([])),
            ("header_env", json!({})),
        ] {
            obj.entry(k).or_insert(v);
        }
        serde_json::from_value::<McpServerProfile>(doc).context("invalid MCP profile fields")?
    } else {
        mcp::validate_server_name(source)
            .map_err(|_| anyhow::anyhow!("invalid MCP profile name or missing file"))?;
        mcp::load_server_profile(&XdgPaths::resolve(), source)
            .map_err(|_| anyhow::anyhow!("MCP profile not registered"))?
    };
    Ok(profile)
}

pub(super) fn header_variables(source: &str) -> Result<Vec<String>> {
    Ok(profile(source)?.header_env.into_values().collect())
}

pub(super) fn mcp(source: &str) -> Result<Value> {
    let mut profile = profile(source)?;
    for (k, v) in &profile.header_env {
        ensure!(
            k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !k.is_empty()
                && mcp::validate_env_var_name(k, v).is_ok(),
            "invalid header_env"
        );
    }
    match profile.transport {
        McpTransport::Stdio => {
            ensure!(
                profile.url.is_none() && profile.header_env.is_empty(),
                "unexpected HTTP options"
            );
            profile.command = Some(executable(
                profile
                    .command
                    .as_deref()
                    .context("missing stdio command")?,
            )?);
            for arg in &mut profile.args {
                if arg.starts_with("./") || arg.starts_with("../") {
                    *arg = fs::canonicalize(&*arg)?.to_string_lossy().into_owned();
                }
                ensure!(
                    !mcp::looks_like_raw_secret(arg)
                        && !crate::core::security::is_secret_key(
                            arg.split('=').next().unwrap_or("")
                        )
                        && !(arg.contains("://") && arg.contains(['@', '?'])),
                    "use inherited environment for MCP secrets and simple arguments"
                );
            }
        }
        McpTransport::Http => {
            let url = profile.url.as_deref().context("missing MCP URL")?;
            ensure!(
                profile.command.is_none()
                    && profile.args.is_empty()
                    && mcp::validate_http_url(url).is_ok()
                    && !url.contains(['@', '?', '#']),
                "invalid HTTP profile, supply credentials via header_env"
            );
        }
    }

    let mut notes = vec![];
    let tools = match mcp::client::fetch_tools_list(&profile) {
        // Many servers list their tools to anybody and only protect the calls.
        Err(e) if e.code == "MISSING_ENV_VAR" => {
            let mut open = profile.clone();
            open.header_env.clear();
            let tools = mcp::client::fetch_tools_list(&open).map_err(|_| TypedError(e.clone()))?;
            notes.push(format!(
                "tools were listed without a credential. Calls need {}",
                profile
                    .header_env
                    .values()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            tools
        }
        other => other.map_err(TypedError)?,
    };
    let mut commands = vec![];
    let mut unsupported = vec![];
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap_or_default();
        let schema = match tool_schema(&tool) {
            Ok(schema) if !name.is_empty() => schema,
            Ok(_) => {
                unsupported.push(json!({"id": "unnamed tool", "reason": "missing tool name"}));
                continue;
            }
            Err(e) => {
                unsupported.push(json!({"id": name, "reason": format!("{e:#}")}));
                continue;
            }
        };
        let mut base = name.to_kebab_case();
        if base.is_empty()
            || !base.is_ascii()
            || matches!(base.as_str(), "help" | "version" | "schema")
        {
            let ascii: String = base.chars().filter(char::is_ascii).collect();
            base = format!("tool-{}", ascii.trim_matches('-'))
                .trim_end_matches('-')
                .to_owned();
        }
        let mut command = base.clone();
        let mut suffix = 2;
        while !names.insert(command.clone()) {
            command = format!("{base}-{suffix}");
            suffix += 1;
        }
        // MCP: an absent destructiveHint means true, unless the tool is read-only.
        let hints = &tool["annotations"];
        let safe = hints["readOnlyHint"] == true || hints["destructiveHint"] == false;
        let mut entry = json!({
            "command": command,
            "id": name,
            "summary": summary(&tool["description"]),
            "input_schema": schema,
            "destructive": !safe,
        });
        if hints.is_object() {
            entry["annotations"] = hints.clone();
        }
        describe(&mut entry, &tool["description"]);
        commands.push(entry);
    }
    // Local servers can stay open between calls.
    if profile.transport == McpTransport::Stdio && names.insert("sessions".to_owned()) {
        commands.push(json!({
            "command": "sessions",
            "id": "sessions",
            "builtin": "sessions",
            "summary": "List servers kept open with --keep-session NAME, or close one with --stop NAME",
            "destructive": false,
            "annotations": {"readOnlyHint": true, "openWorldHint": false},
            "input_schema": {
                "type": "object",
                "properties": {"stop": {"type": "string", "description": "Close this session and its server"}},
                "required": [],
                "additionalProperties": false
            }
        }));
    }
    let mut out = json!({"backend":"mcp","profile":profile,"commands":commands});
    if !unsupported.is_empty() {
        out["unsupported_operations"] = json!(unsupported);
    }

    if !notes.is_empty() {
        out["warnings"] = json!(notes);
    }
    Ok(out)
}

fn tool_schema(tool: &Value) -> Result<Value> {
    let input = tool.get("inputSchema").context("missing inputSchema")?;
    let mut copies = openapi::Schemas::new(input);
    let mut schema = copies.copy(input, 0)?;
    let defs = std::mem::take(&mut copies.defs);
    let map = schema
        .as_object_mut()
        .context("expected MCP object schema")?;
    if map.contains_key("properties") {
        map.entry("type").or_insert(json!("object"));
    }
    ensure!(
        map.get("type").is_some_and(|t| t == "object"),
        "expected MCP object schema"
    );
    if map.get("additionalProperties") == Some(&json!({})) {
        map.insert("additionalProperties".into(), json!(true));
    }
    map.entry("additionalProperties").or_insert(json!(false));
    if !defs.is_empty() {
        map.insert("$defs".into(), Value::Object(defs));
    }
    openapi::ensure_valid(&mut schema);
    Ok(schema)
}

pub(super) fn app(doc: Value) -> Result<Value> {
    ensure!(
        doc["shell"] != true && doc["no_shell"] != false,
        "shell execution not supported"
    );
    let binary = executable(doc["binary"].as_str().context("missing app binary")?)?;
    let mut commands = vec![];
    for (name, spec) in doc["commands"].as_object().context("missing command map")? {
        let mut properties = json!({});
        let mut defaults = json!({});
        let mut required = vec![];
        let mut paths = vec![];
        if let Some(params) = spec.get("params") {
            for (key, p) in params.as_object().context("invalid params")? {
                ensure!(
                    !key.is_empty() && !key.contains(['{', '}']),
                    "invalid placeholder name"
                );
                let mut field = p.clone();
                let props = field.as_object_mut().context("invalid parameter")?;
                if props.remove("required") == Some(json!(true)) {
                    required.push(key);
                }
                match p["type"].as_str() {
                    Some("path") => {
                        paths.push(key);
                        props.insert("type".into(), json!("string"));
                    }
                    Some("enum") => {
                        ensure!(
                            p["allowed"].as_array().is_some_and(|a| !a.is_empty()),
                            "empty enum"
                        );
                        props.remove("allowed");
                        props.insert("type".into(), json!("string"));
                        props.insert("enum".into(), p["allowed"].clone());
                    }
                    Some("string" | "boolean" | "integer" | "number" | "array" | "object") => {}
                    _ => bail!("unsupported app parameter type"),
                }
                if let Some(default) = props.get_mut("default") {
                    if matches!(p["type"].as_str(), Some("number" | "integer" | "boolean"))
                        && let Some(raw) = default.as_str()
                    {
                        *default = serde_json::from_str(raw).context("invalid scalar default")?;
                    }
                    match p["type"].as_str() {
                        Some("number") => ensure!(default.is_number(), "invalid number default"),
                        Some("integer") => ensure!(
                            default.is_i64() || default.is_u64(),
                            "invalid integer default"
                        ),
                        Some("boolean") => ensure!(default.is_boolean(), "invalid boolean default"),
                        _ => {}
                    }
                    defaults[key] = default.clone();
                }
                properties[key] = field;
            }
        }
        let argv = spec["argv"].as_array().context("missing argv")?;
        ensure!(
            !argv.is_empty() || spec["passthrough"] == true,
            "empty argv"
        );
        for part in argv {
            let template = part.as_str().context("argv entries must be strings")?;
            for segment in template.split('{').skip(1) {
                let (key, _) = segment
                    .split_once('}')
                    .context("unterminated placeholder")?;
                ensure!(properties.get(key).is_some(), "undeclared parameter {key}");
            }
        }
        let timeout = spec
            .get("timeout_ms")
            .or_else(|| doc.get("timeout_ms"))
            .map_or(Some(15000), Value::as_u64)
            .context("invalid timeout")?;
        ensure!((1..=3600000).contains(&timeout), "invalid timeout");
        if let Some(verify) = spec.get("verify_output").filter(|v| !v.is_null()) {
            let obj = verify
                .as_object()
                .context("verify_output must be an object")?;
            let param = obj
                .get("param")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .context("verify_output requires non-empty param")?;
            ensure!(
                properties.get(param).is_some(),
                "verify_output.param references undeclared parameter {param}"
            );
            let magic = obj
                .get("expected_magic")
                .and_then(Value::as_str)
                .context("verify_output requires expected_magic")?;

            ensure!(
                matches!(
                    magic,
                    "png"
                        | "pdf"
                        | "zip"
                        | "jpeg"
                        | "jpg"
                        | "gif"
                        | "svg"
                        | "webp"
                        | "blend"
                        | "mp4"
                        | "mov"
                        | "m4a"
                        | "webm"
                        | "mkv"
                        | "wav"
                        | "mp3"
                        | "ogg"
                        | "flac"
                        | "gz"
                        | "json"
                ) || magic
                    .strip_prefix("text:")
                    .is_some_and(|start| !start.is_empty()),
                "unsupported verify_output.expected_magic: {magic}"
            );
        }
        let command = name
            .split_whitespace()
            .map(ToKebabCase::to_kebab_case)
            .collect::<Vec<_>>()
            .join(" ");
        ensure!(
            spec["destructive"].is_null() || spec["destructive"].is_boolean(),
            "destructive must be true or false in {command}"
        );
        let read_only = spec["read_only"] == true;
        ensure!(
            !read_only || spec["destructive"] != true,
            "{command} cannot be read_only and destructive"
        );
        // Without a declaration the effect is unknown. Null says so to the caller.
        let destructive = if read_only {
            json!(false)
        } else {
            spec["destructive"].clone()
        };
        let mut entry = json!({"command":command,"summary":summary(&spec["summary"]),"argv":argv,"defaults":defaults,"paths":paths,"timeout_ms":timeout,"verify_output":spec["verify_output"],"destructive":destructive,"input_schema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}});

        if read_only {
            entry["annotations"] = json!({"readOnlyHint": true});
        }
        if spec["passthrough"] == true {
            entry["passthrough"] = json!(true);

            entry["guard"] = json!(GUARDED);
            // Some commands speak a protocol, so they always need the original streams.
            if spec["native"] == true {
                entry["native"] = json!(true);
            }
        }
        if let Some(own) = spec["binary"].as_str() {
            entry["binary"] = json!(executable(own)?);
        }
        // Relations between parameters, written as JSON Schema keywords.
        for (keyword, rule) in spec["rules"].as_object().into_iter().flatten() {
            ensure!(
                matches!(
                    keyword.as_str(),
                    "dependentRequired"
                        | "dependentSchemas"
                        | "oneOf"
                        | "anyOf"
                        | "allOf"
                        | "not"
                        | "if"
                        | "then"
                        | "else"
                ),
                "unsupported rule {keyword} in {command}"
            );
            entry["input_schema"][keyword] = rule.clone();
        }
        jsonschema::validator_for(&entry["input_schema"])
            .map_err(|e| anyhow::anyhow!("invalid parameters or rules in {command}: {e}"))?;
        describe(&mut entry, &spec["description"]);
        commands.push(entry);
    }

    let mut out = json!({"backend":"app","binary":binary,"commands":commands});
    if let Some(effects) = doc["effects"].as_object() {
        ensure!(
            effects.values().all(Value::is_boolean),
            "effects maps a subcommand to true (needs --yes) or false (reads)"
        );
        out["effects"] = doc["effects"].clone();
    }
    Ok(out)
}

/// Verbs that discard data in common programs. Passthrough clients ask before forwarding them.
const GUARDED: &[&str] = &[
    "rm",
    "rmi",
    "remove",
    "delete",
    "del",
    "destroy",
    "prune",
    "purge",
    "drop",
    "uninstall",
    "reset",
    "wipe",
    "kill",
    "erase",
    "unlink",
    "clean",
    "revoke",
    "terminate",
];

/// Run `PROGRAM --help` with an empty home directory. Returns the text and whether it used stderr.
fn probe_help(binary: &str, fixed: &[String]) -> Result<(String, bool)> {
    let dir = tempfile::tempdir()?;
    let mut cmd = Command::new(binary);

    cmd.args(fixed)
        .arg("--help")
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("NO_COLOR", "1")
        .env("LC_ALL", "C");
    let result = run_with_timeout(
        &mut cmd,
        Duration::from_secs(20),
        2 * 1024 * 1024,
        2 * 1024 * 1024,
    )?;
    if result.timed_out {
        return Err(TypedError(AppError::transient(
            "HELP_PROBE_TIMEOUT",
            format!("'{binary} --help' timed out after 20s"),
            "Supply a reviewed --app manifest instead of probing --help.",
        ))
        .into());
    }
    ensure!(
        result.status.success(),
        "--help failed with an empty home directory: {}. Save the help yourself and pass --cli-help FILE, or write an --app manifest",
        String::from_utf8_lossy(&result.stderr)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(240)
            .collect::<String>()
    );
    ensure!(
        result.stdout.len() <= 2 * 1024 * 1024 && result.stderr.len() <= 2 * 1024 * 1024,
        "incomplete help exceeds 2 MiB, supply a reviewed --app manifest"
    );

    let on_stderr = result.stdout.iter().all(u8::is_ascii_whitespace);
    let bytes = if on_stderr {
        &result.stderr
    } else {
        &result.stdout
    };
    Ok((String::from_utf8_lossy(bytes).into_owned(), on_stderr))
}

pub(super) fn cli(source: &str, fixed: &[String], saved_help: Option<&Path>) -> Result<Value> {
    let binary = executable(source)?;
    let (help, help_on_stderr) = match saved_help {
        Some(path) => (String::from_utf8_lossy(&read(path)?).into_owned(), false),
        None => probe_help(&binary, fixed)?,
    };
    let basename = Path::new(&binary)
        .file_name()
        .and_then(|b| b.to_str())
        .unwrap_or("");
    let prefix = format!("{basename} ");
    let mut commands = vec![];
    let mut section = false;
    let mut push = |given: &str, description: &str, own: Vec<&str>| {
        // These names belong to the client, so the original command gets a prefix.
        let taken = matches!(given, "version" | "schema") || given == "run" && !own.is_empty();
        let renamed = format!("backend-{given}");
        let cmd = if taken { renamed.as_str() } else { given };
        let args: Vec<&str> = fixed.iter().map(String::as_str).chain(own).collect();
        let destructive = match cmd {
            "backend-help" => json!(false),
            _ if cmd.split('-').any(|part| GUARDED.contains(&part)) => json!(true),
            _ => Value::Null,
        };
        commands.push(json!({"command":cmd,"summary":description,"argv":args,"passthrough":true,"destructive":destructive,"backend_command":if taken { json!(given) } else { Value::Null },"guard":GUARDED,"timeout_ms":30000,"input_schema":{"type":"object","properties":{},"additionalProperties":false}}));
    };
    push("run", "Forward arguments after --", vec![]);
    push("backend-help", "Show original help", vec!["--help"]);

    let mut seen = BTreeSet::new();
    // Some programs group commands under an indented title, with the names one level deeper.
    let mut grouped = false;
    for line in help.lines() {
        let text = line.trim();
        let heading = text.trim_end_matches(':').to_ascii_lowercase();
        if line.starts_with('╭') {
            section = text.contains(" Commands ");
            continue;
        }

        // `terse lookups (cheaper than show):` is a title, not a command.
        if section && text.ends_with(':') && text.contains(' ') {
            continue;
        }
        let candidate = if let Some(usage) = line
            .strip_prefix(&prefix)
            .or_else(|| line.strip_prefix(&format!("  {prefix}")))
            // `python   Run code` lists a subcommand that shares the name of the program.
            .filter(|usage| !usage.starts_with(' '))
        {
            usage.trim_start()
        } else if let Some((_, usage)) = line.split_once(':').filter(|(label, rest)| {
            !label.trim().is_empty()
                && label.split_whitespace().count() <= 3
                && rest.trim_start().starts_with(&prefix)
                && !label.trim().eq_ignore_ascii_case("usage")
        }) {
            // "Network:  tool network <action>"
            usage.trim_start().strip_prefix(&prefix).unwrap_or("")
        } else if section && line.starts_with("│ ") && !line.starts_with("│  ") {
            text.trim_matches('│').trim()
        } else if line.starts_with('│') {
            continue;
        } else if !line.starts_with(char::is_whitespace) {
            if matches!(
                heading.as_str(),
                "installation" | "install" | "quick start" | "examples" | "getting started"
            ) {
                section = false;
                continue;
            }
            grouped = false;
            section =
                (basename == "git" && !text.starts_with("usage:") && !text.starts_with("See "))
                    || matches!(
                        heading.as_str(),
                        "commands"
                            | "subcommands"
                            | "available commands"
                            | "common commands"
                            | "main commands"
                    )
                    || (text == text.to_ascii_uppercase() && text.ends_with(" COMMANDS"))
                    || (text.ends_with(':')
                        && !heading.is_empty()
                        && heading.split_whitespace().count() <= 4
                        && !matches!(
                            heading.as_str(),
                            "usage"
                                | "name"
                                | "description"
                                | "version"
                                | "about"
                                | "author"
                                | "authors"
                                | "copyright"
                                | "examples"
                                | "example"
                                | "options"
                                | "global options"
                                | "flags"
                                | "global flags"
                                | "arguments"
                                | "args"
                                | "environment"
                                | "env"
                                | "environment variables"
                                | "exit codes"
                                | "notes"
                                | "see also"
                                | "learn more"
                        ));
            continue;
        } else if section && text.ends_with(':') && text.split_whitespace().count() <= 3 {
            grouped = true;
            continue;
        } else if section
            && line.starts_with("  ")
            && (!line.starts_with("     ") || grouped && !line.starts_with("         "))
        {
            text
        } else {
            continue;
        };

        // Two spaces or a tab separate the names from the description.
        let (names, desc) = candidate
            .split_once("  ")
            .or_else(|| candidate.split_once('\t'))
            .or_else(|| candidate.split_once(char::is_whitespace))
            .unwrap_or((candidate, ""));
        let name = names
            .split([',', ' ', '\t'])
            .next()
            .unwrap_or_default()
            .trim_end_matches([':', ',', '*'])
            .split('|')
            .next()
            .unwrap_or_default();
        if !name.is_empty()
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !matches!(name, "help" | "backend-help")
            && seen.insert(name)
        {
            push(name, &summary(&json!(desc.trim())), vec![name]);
        }
    }

    if help_on_stderr {
        commands[1]["output"] = json!("stderr");
    }
    if commands.len() == 2 {
        // Without subcommands, a word such as "drop" is only a value of some option.
        for entry in &mut commands {
            entry["guard"] = json!([]);
        }
    }
    Ok(json!({"backend":"cli","commands":commands,"binary":binary}))
}

fn download_github_tarball(owner: &str, repo: &str, dest: &Path) -> Result<()> {
    const MAX_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;
    const MAX_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_ENTRIES: usize = 4096;

    let agent = crate::core::http::build_agent(Duration::from_secs(60), 5);
    let url = format!("https://codeload.github.com/{owner}/{repo}/tar.gz/HEAD");
    let mut resp = agent
        .get(&url)
        .header(
            "User-Agent",
            concat!("cli-craft/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .context("HTTPS GitHub archive request failed")?;
    ensure!(
        resp.status().as_u16() == 200,
        "GitHub archive download returned HTTP {}",
        resp.status().as_u16()
    );
    let raw = resp
        .body_mut()
        .with_config()
        .limit(MAX_ARCHIVE_BYTES)
        .read_to_vec()
        .context("failed reading GitHub archive bytes")?;

    fs::create_dir_all(dest)?;
    let decoder = flate2::read::GzDecoder::new(std::io::Cursor::new(raw));
    let mut archive = tar::Archive::new(decoder);
    let mut total_bytes: u64 = 0;
    let mut count: usize = 0;

    for entry in archive.entries()? {
        let mut entry = entry?;
        count += 1;
        ensure!(
            count <= MAX_ENTRIES,
            "repository archive exceeds entry limit"
        );

        let entry_type = entry.header().entry_type();
        if !entry_type.is_file() && !entry_type.is_dir() {
            // Skip symlinks and special entries safely.
            continue;
        }
        let rel = entry.path()?.into_owned();
        let mut components = rel.components();
        // Strip top-level GitHub `<repo>-<sha>/` wrapper directory.
        let _prefix = components.next();
        let mut clean = PathBuf::new();
        for comp in components {
            match comp {
                std::path::Component::Normal(part) => clean.push(part),
                std::path::Component::CurDir => {}
                _ => bail!("unsafe path in repository archive"),
            }
        }
        if clean.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest.join(&clean);
        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        let size = entry.header().size()?;
        total_bytes = total_bytes.saturating_add(size);
        ensure!(
            total_bytes <= MAX_EXTRACTED_BYTES,
            "extracted repository archive exceeds 64 MiB limit"
        );
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }

    Ok(())
}

pub(super) fn repository(source: &str, origin: &openapi::Origin) -> Result<Value> {
    let temp;
    let path = if let Some(slug) = source.strip_prefix("https://github.com/") {
        let clean_slug = slug.trim_end_matches('/').trim_end_matches(".git");
        let parts: Vec<&str> = clean_slug.split('/').collect();
        ensure!(
            parts.len() == 2
                && clean_slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-./_".contains(&b))
                && !clean_slug.contains(".."),
            "expected a GitHub owner/repository URL"
        );
        temp = tempfile::tempdir()?;
        let dest = temp.path().join("source");
        // Native-first: fetch public GitHub archives directly over HTTPS without requiring `git`.
        if download_github_tarball(parts[0], parts[1], &dest).is_err() {
            let _ = fs::remove_dir_all(&dest);
            if let Some(git_bin) = crate::env::find_executable(&["git"]) {
                let mut clone = Command::new(git_bin);
                clone
                    .args(["clone", "--depth=1", "--quiet", "--", source])
                    .arg(&dest)
                    .env("GIT_TERMINAL_PROMPT", "0");
                let capture =
                    run_with_timeout(&mut clone, Duration::from_secs(120), 256 * 1024, 256 * 1024)?;
                if capture.timed_out || !capture.status.success() {
                    return Err(TypedError(AppError::transient(
                        "REPO_CLONE_FAILED",
                        if capture.timed_out {
                            "repository clone timed out after 120s".to_string()
                        } else {
                            "repository download and git clone failed".to_string()
                        },
                        "Check network connectivity and repository accessibility, then retry.",
                    ))
                    .into());
                }
            } else {
                return Err(TypedError(AppError::transient(
                    "REPO_FETCH_FAILED",
                    format!("failed to download GitHub archive for '{clean_slug}' over HTTPS"),
                    "Verify the repository is public and reachable over HTTPS (or pass a local directory / install git for private repositories).",
                ))
                .into());
            }
        }
        dest
    } else {
        PathBuf::from(source)
    };
    let file = if path.is_dir() {
        let mut found = Vec::new();
        for sub in ["", "docs", "api", "spec", "src", "openapi"] {
            for name in [
                "cli-craft.json",
                "openapi.json",
                "openapi.yaml",
                "openapi.yml",
                "swagger.json",
                "swagger.yaml",
            ] {
                let p = path.join(sub).join(name);
                if p.is_file() {
                    ensure!(
                        p.canonicalize()?.starts_with(path.canonicalize()?),
                        "descriptor outside repository"
                    );
                    found.push(p);
                }
            }
        }
        ensure!(
            found.len() == 1,
            "found {} root/API descriptors. Choose a file or follow the agent guide and provide --adapter",
            found.len()
        );
        found.remove(0)
    } else {
        path
    };
    let doc = document(&file)?;
    if doc.get("openapi").is_some() || doc.get("swagger").is_some() {
        openapi::compile(&doc, origin)
    } else {
        app(doc)
    }
}

pub(super) fn blender() -> Result<Value> {
    let mut catalog = app(serde_json::from_str(include_str!(
        "../../examples/blender.json"
    ))?)?;
    catalog["backend"] = json!("blender");
    Ok(catalog)
}
