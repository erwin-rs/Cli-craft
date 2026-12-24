use super::*;
use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_STDERR_BYTES: u64 = 16384;
const STDERR_HEAD: usize = 1024;

fn check_file(path: &str, kind: &str) -> Result<u64> {
    let file = std::fs::File::open(path)
        .map_err(|_| failure_code("MISSING_OUTPUT_FILE", "missing output file"))?;
    let size = file
        .metadata()
        .map_err(|_| failure_code("MISSING_OUTPUT_METADATA", "missing output metadata"))?
        .len();
    let mut head = vec![];
    file.take(512)
        .read_to_end(&mut head)
        .map_err(|_| failure_code("UNREADABLE_OUTPUT", "unreadable output"))?;
    let valid = match kind {
        "png" => head.starts_with(b"\x89PNG\r\n\x1a\n"),
        "pdf" => head.starts_with(b"%PDF-"),
        "zip" => head.starts_with(b"PK\x03\x04"),
        "jpeg" | "jpg" => head.starts_with(b"\xff\xd8\xff"),
        "gif" => head.starts_with(b"GIF8"),
        "svg" => String::from_utf8_lossy(&head).contains("<svg"),
        "webp" => head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"),

        "blend" => head.starts_with(b"BLENDER"),
        "mp4" | "mov" | "m4a" => head.get(4..8) == Some(b"ftyp"),
        "webm" | "mkv" => head.starts_with(b"\x1a\x45\xdf\xa3"),
        "wav" => head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE"),
        "mp3" => head.starts_with(b"ID3") || head.starts_with(b"\xff\xfb"),
        "ogg" => head.starts_with(b"OggS"),
        "flac" => head.starts_with(b"fLaC"),
        "gz" => head.starts_with(b"\x1f\x8b"),
        "json" => head.iter().find(|b| !b.is_ascii_whitespace()).is_some_and(|b| b"{[".contains(b)),
        // Text after "text:" is the exact start of the file.
        _ => kind.strip_prefix("text:").is_some_and(|start| head.starts_with(start.as_bytes())),
    };
    if !valid {
        return Err(failure_code(
            "UNEXPECTED_OUTPUT_FORMAT",
            &format!("unexpected output format (expected {kind})"),
        ));
    }
    Ok(size)
}

fn expand(template: &str, params: &Value) -> Result<Option<String>> {
    let mut parts = template.split('{');
    let mut arg = parts.next().unwrap_or("").to_owned();
    for part in parts {
        let (key, suffix) = part
            .split_once('}')
            .ok_or_else(|| failure("bad placeholder"))?;
        let Some(v) = params.get(key) else {
            return Ok(None);
        };
        let s = text(v);
        if arg.is_empty() && s.starts_with('-') && v.is_string() {
            return Err(invalid_code(
                "FLAG_INJECTION_BLOCKED",
                "unexpected option in positional value",
            ));
        }
        arg.push_str(&s);
        arg.push_str(suffix);
    }
    Ok(Some(arg))
}

/// The end of a message, cut between words.
fn sanitize_stderr(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut kept: Vec<&str> = vec![];
    let mut size = 0;
    let mut complete = true;
    for word in text.split_whitespace().rev() {
        size += word.chars().count() + 1;
        if size > 300 && !kept.is_empty() {
            complete = false;
            break;
        }
        kept.push(word);
    }
    kept.reverse();
    let tail: String = kept.join(" ").chars().filter(|c| !c.is_control()).collect();
    let long = tail.chars().count().saturating_sub(300);
    let tail: String = tail.chars().skip(long).collect();
    if complete && long == 0 { tail } else { format!("… {tail}") }
}

/// Linux rejects one argument above 128 KiB and Windows limits the whole command line.
const INLINE_ADAPTER: usize = if cfg!(windows) { 24_000 } else { 96_000 };

/// Private temporary copy of an adapter that cannot travel as an argument.
struct AdapterFile(std::path::PathBuf);
impl Drop for AdapterFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
impl AdapterFile {
    fn create(binary: &str) -> Result<Option<Self>> {
        use std::io::Write;
        let source = adapter_source();
        let powershell = matches!(binary, "powershell" | "pwsh");
        if !powershell && source.len() <= INLINE_ADAPTER {
            return Ok(None);
        }
        let ext = match binary {
            "node" => "js",
            "sh" => "sh",
            "powershell" | "pwsh" => "ps1",
            _ => "py",
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir()
            .join(format!("{NAME}-{}-{nanos:x}.{ext}", std::process::id()));
        let mut open = std::fs::OpenOptions::new();
        open.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        let fail = |_| failure_code("ADAPTER_WRITE_FAILED", "cannot write the adapter to a temporary file");
        let mut file = open.open(&path).map_err(fail)?;
        let saved = Self(path);
        file.write_all(source.as_bytes()).map_err(fail)?;
        Ok(Some(saved))
    }
}

fn adapter_command(cmd: &mut Command, binary: &str, command: &str, file: Option<&AdapterFile>) {
    let source = adapter_source();
    let path = file.map(|f| f.0.to_string_lossy().into_owned());
    match binary {
        "node" => {
            let input = "process.argv.push(require('fs').readFileSync(0,'utf8'));";
            let code = match &path {
                Some(p) => format!("{input}\nrequire({});", json!(p)),
                None => format!("{input}\n{source}"),
            };
            cmd.args(["-e", &code, command]);
        }
        "powershell" | "pwsh" => {
            // With -Command, trailing words become script text and $args stays empty. Name the
            // file and the command inside the script. Stop on errors, so an adapter never goes
            // on with missing input. Read and write UTF-8 regardless of the console code page.
            let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
            let code = format!(
                "$ErrorActionPreference='Stop'; \
                 [Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); \
                 $craftInput=[System.IO.StreamReader]::new([Console]::OpenStandardInput(),[System.Text.UTF8Encoding]::new($false)).ReadToEnd(); \
                 $craftCode=[System.IO.File]::ReadAllText({},[System.Text.Encoding]::UTF8); \
                 & ([scriptblock]::Create($craftCode)) {} $craftInput",
                quote(path.as_deref().unwrap_or("")),
                quote(command)
            );
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &code,
            ]);
        }
        "sh" => match &path {
            Some(p) => {
                cmd.args([p.as_str(), command]);
            }
            None => {
                cmd.args(["-c", source, "cli-craft-adapter", command]);
            }
        },
        _ => {
            if binary == "py" {
                cmd.arg("-3");
            }
            cmd.env("PYTHONUTF8", "1");
            let load = if path.is_some() {
                "source=open(sys.argv.pop(),encoding='utf-8').read()"
            } else {
                "source=sys.argv.pop()"
            };
            // A file such as `json.py` in the current folder must not replace a module.
            let code = format!(
                "import sys; {load}; sys.path[:]=[p for p in sys.path if p]; sys.argv.append(sys.stdin.buffer.read().decode()); exec(compile(source,'<adapter>','exec'))"
            );
            cmd.args(["-c", &code, command, path.as_deref().unwrap_or(source)]);
        }
    }
}

fn expanded(op: &Value, params: &Value, opts: &Options) -> Result<Vec<String>> {
    let mut args = vec![];
    for template in op["argv"]
        .as_array()
        .ok_or_else(|| failure("missing argv"))?
    {
        if let Some(arg) = expand(string(template), params)? {
            args.push(arg);
        }
    }
    args.extend(opts.rest.iter().cloned());
    Ok(args)
}


/// A manifest may mix script commands with commands that run a program directly.
fn effective<'a>(data: &'a Value, op: &'a Value) -> (&'a str, &'a str) {
    match op["binary"].as_str() {
        Some(own) => (own, "app"),
        None => (string(&data["binary"]), string(&data["backend"])),
    }
}

fn configure_command(
    binary: &str,
    data: &Value,
    op: &Value,
    params: &Value,
    opts: &Options,
    file: Option<&AdapterFile>,
) -> Result<Command> {

    let mut cmd = Command::new(binary);
    match effective(data, op).1 {
        "script" => {
            adapter_command(&mut cmd, binary, string(&op["command"]), file);
            cmd.args(&opts.rest);
        }
        "blender" => {
            let fixed = op["argv"]
                .as_array()
                .ok_or_else(|| failure("missing argv"))?;
            for template in fixed {
                if let Some(arg) = expand(string(template), params)? {
                    cmd.arg(arg);
                }
            }
            cmd.args([
                "--python-expr",
                adapter_source(),
                "--",
                string(&op["command"]),
                &params.to_string(),
            ]);
            cmd.args(&opts.rest);
        }
        _ => {
            cmd.args(expanded(op, params, opts)?);
        }
    }
    Ok(cmd)
}

pub(super) fn plan(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    check_paths(op, params)?;

    let (binary, backend) = effective(data, op);
    if matches!(backend, "script" | "blender") {
        return Ok(json!({"binary": binary}));
    }
    let mut argv = vec![binary.to_owned()];
    argv.extend(expanded(op, params, opts)?);
    Ok(json!({"argv": hide_arguments(argv)}))
}

fn spawn_with_cross_platform_fallback(
    primary: &str,
    data: &Value,
    op: &Value,
    params: &Value,
    opts: &Options,
    script: bool,
    file: Option<&AdapterFile>,
) -> Result<std::process::Child> {
    let candidates: &[&str] = match primary {
        "python3" => &["python3", "python", "py"],
        "pwsh" => &["pwsh", "powershell"],
        "powershell" => &["powershell", "pwsh"],
        _ => std::slice::from_ref(&primary),
    };
    let mut last_err = None;
    for candidate in candidates {
        let mut cmd = configure_command(candidate, data, op, params, opts, file)?;
        match cmd
            .stdin(if opts.stdin && op["passthrough"] == true {
                Stdio::inherit()
            } else if script {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => return Ok(child),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                last_err = Some(e);
                continue;
            }
            Err(e) => {
                return Err(failure_code(
                    "BACKEND_SPAWN_FAILED",
                    &format!("cannot start backend '{candidate}': {e}"),
                ));
            }
        }
    }
    let _ = last_err;
    Err(not_found_err(
        "BACKEND_NOT_FOUND",
        &format!("backend executable '{primary}' is not installed or not on PATH"),
    )
    .with_hint(&format!(
        "Install '{primary}' (globally or in a local tools directory) and ensure it is on PATH."
    )))
}



fn adapter_error(stderr: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(stderr);
    let parse = |s: &str| serde_json::from_str(s.trim()).ok().filter(Value::is_object);
    let mut body = parse(&text).or_else(|| text.lines().rev().find_map(parse))?;
    redact(&mut body);
    Some(body)
}


/// A plan shows the command line, so hide what follows options such as --password.
fn hide_arguments(argv: Vec<String>) -> Vec<String> {
    let mut hide_next = false;
    argv.into_iter()
        .map(|arg| {
            if std::mem::take(&mut hide_next) && !arg.starts_with('-') {
                return REDACTED.to_owned();
            }
            if let Some(name) = arg.strip_prefix('-') {
                let name = name.trim_start_matches('-');
                match name.split_once('=') {
                    Some((key, _)) if is_secret_name(key) => {
                        return format!("{}={REDACTED}", &arg[..arg.len() - name.len() + key.len()]);
                    }
                    None => hide_next = is_secret_name(name),
                    _ => {}
                }
                // `-HAuthorization: x` or `--headers=Cookie:x`
                if let Some((before, value)) = arg.split_once(':')
                    && !value.trim().is_empty()
                    && is_secret_name(before.trim_start_matches("-H").rsplit('=').next().unwrap_or(""))
                {
                    return format!("{before}: {REDACTED}");
                }
                return redact_text(&arg).unwrap_or(arg);
            }
            if let Some((name, value)) = arg.split_once(':')
                && is_secret_name(name.trim())
                && !value.trim().is_empty()
                && !name.contains('/')
            {
                return format!("{name}: {REDACTED}");
            }
            redact_text(&arg).unwrap_or(arg)
        })
        .collect()
}

/// Many programs print one JSON object per line. Return them as a list.
fn json_lines(text: &str) -> Option<Value> {
    let lines = text.lines().filter(|l| !l.trim().is_empty());
    let items: Option<Vec<Value>> = lines
        .map(|l| serde_json::from_str(l).ok().filter(Value::is_object))
        .collect();
    items.filter(|i| i.len() > 1).map(Value::Array)
}

fn check_paths(op: &Value, params: &Value) -> Result<()> {
    if let Some(paths) = op["paths"].as_array() {
        for key in paths {
            if let Some(value) = params.get(string(key)) {
                let path = Path::new(string(value));
                if string(value).is_empty()
                    || string(value).chars().any(char::is_control)
                    || path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(invalid_code("PATH_TRAVERSAL_BLOCKED", "unsafe file path"));
                }
            }
        }
    }
    let verify = &op["verify_output"];
    let output = string(&params[string(&verify["param"])]);
    if verify.is_object()
        && (output.is_empty()
            || Path::new(output).try_exists().unwrap_or(true)
            || Path::new(output).is_symlink())
    {
        return Err(invalid_code(
            "OUTPUT_PATH_EXISTS",
            "choose a new output path",
        ));
    }
    Ok(())
}

pub(super) fn run(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {

    let (primary_binary, backend) = effective(data, op);
    check_paths(op, params)?;
    let verify = &op["verify_output"];
    let output = string(&params[string(&verify["param"])]);
    if opts.native {
        let mut cmd = configure_command(primary_binary, data, op, params, opts, None)?;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let err = cmd.exec();
            return Err(failure_code("BACKEND_EXEC_FAILED", &err.to_string()));
        }
        #[cfg(not(unix))]
        {
            let status = cmd
                .status()
                .map_err(|_| failure("cannot start native process"))?;
            std::process::exit(status.code().unwrap_or(1));
        }
    }
    let script = backend == "script";
    let file = if script {
        AdapterFile::create(primary_binary)?
    } else {
        None
    };
    let mut child = spawn_with_cross_platform_fallback(
        primary_binary,
        data,
        op,
        params,
        opts,
        script,
        file.as_ref(),
    )?;
    let input = child.stdin.take().map(|mut pipe| {
        let bytes = params.to_string();
        thread::spawn(move || {
            use std::io::Write;
            pipe.write_all(bytes.as_bytes())
        })
    });
    let stdout = child.stdout.take().ok_or_else(|| failure("missing pipe"))?;
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut pipe = stdout;
        let result = (&mut pipe)
            .take(crate::capture_bytes() as u64 + 1)
            .read_to_end(&mut bytes)
            .and_then(|_| {
                std::io::copy(&mut pipe, &mut std::io::sink())?;
                Ok(bytes)
            });
        let _ = tx.send(result);
    });

    // Some programs print their help to stderr. The generator marks that command.
    let from_stderr = op["output"] == "stderr";
    let stderr_limit = if from_stderr { crate::capture_bytes() } else { MAX_STDERR_BYTES as usize };
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = stderr {
            let mut buf = [0; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
                
                // Keep the beginning and the end.
                let excess = bytes.len().saturating_sub(stderr_limit);
                if excess > 0 {
                    bytes.drain(STDERR_HEAD..STDERR_HEAD + excess);
                }
            }
        }
        let _ = err_tx.send(bytes);
    });
    let start = Instant::now();
    let timeout = opts.timeout(op);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| failure("wait failed"))? {
            break status;
        }
        if start.elapsed() > timeout {
            kill_tree(&mut child);
            return Err(transient_err(
                "BACKEND_TIMEOUT",
                &format!("backend exceeded {} ms and was stopped", timeout.as_millis()),
            ));
        }
        thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {

        let mut stderr_bytes = err_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        if backend == "blender" {
            // Blender repeats the whole script after the traceback and hides the cause.
            let text = String::from_utf8_lossy(&stderr_bytes).into_owned();
            if let Some((cause, _)) = text.split_once("Error: script failed, expr:") {
                stderr_bytes = cause.as_bytes().to_vec();
            }
        }

        // An adapter may explain its failure with a JSON object. Keep it whole.
        let reported = script.then(|| adapter_error(&stderr_bytes)).flatten();
        let tail = match &reported {
            Some(body) => ["message", "error", "detail"]
                .iter()
                .find_map(|key| body[*key].as_str().map(str::to_owned))
                .unwrap_or_else(|| sanitize_stderr(&stderr_bytes)),

            None => sanitize_stderr(&stderr_bytes),
        };
        // Some programs explain a failure on stdout.

        let spoken = rx
            .recv_timeout(Duration::from_millis(200))
            .ok()
            .and_then(std::result::Result::ok)
            .unwrap_or_default();
        let printed = adapter_error(&spoken);
        let tail = match &printed {
            _ if !tail.is_empty() => tail,
            Some(body) => ["message", "error", "detail"]
                .iter()
                .find_map(|key| body[*key].as_str().map(str::to_owned))
                .unwrap_or_else(|| sanitize_stderr(&spoken)),
            None => sanitize_stderr(&spoken),
        };
        let msg = if tail.is_empty() {
            format!("backend exited with {status}")
        } else {
            format!("backend exited with {status}: {tail}")
        };
        let mut err = match (script, status.code()) {
            (true, Some(2)) => usage("ADAPTER_USAGE", &msg),
            (true, Some(3)) => invalid_code("ADAPTER_INPUT", &msg),
            (true, Some(4)) => auth_err("ADAPTER_AUTH", &msg),
            (true, Some(5)) => transient_err("ADAPTER_TRANSIENT", &msg),
            (true, Some(6)) => not_found_err("ADAPTER_NOT_FOUND", &msg),
            _ => failure_code("BACKEND_FAILED", &msg),
        };


        // The original status can mean something: 4 is "not found" in some programs.
        let mut details = json!({});
        if let Some(code) = status.code() {
            details["exit_code"] = json!(code);
        }
        let said = sanitize_stderr(&stderr_bytes);
        if let Some(body) = reported {
            details["adapter_error"] = body;
        } else if !said.is_empty() {
            let text = String::from_utf8_lossy(&stderr_bytes)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            // With a long usage text, the reason is at the beginning.
            if text.chars().count() > 300 {
                details["stderr_head"] = json!(text.chars().take(300).collect::<String>());
            }
            details["stderr_tail"] = json!(said);
        }
        if let Some(body) = printed {
            details["output"] = body;
        } else if !spoken.is_empty() {
            details["stdout_tail"] = json!(sanitize_stderr(&spoken));
        }
        if details != json!({}) {
            err = err.with_details(details);
        }
        return Err(err);
    }
    if input.is_some_and(|t| t.is_finished() && !matches!(t.join(), Ok(Ok(())))) {
        return Err(failure_code(
            "ADAPTER_STDIN_FAILED",
            "adapter closed input early",
        ));
    }
    let bytes = rx
        .recv_timeout(timeout.saturating_sub(start.elapsed()))
        .map_err(|_| transient_err("STDOUT_TIMEOUT", "stdout timeout"))?
        .map_err(|_| failure("stdout read failed"))?;
    if bytes.len() > crate::capture_bytes() {
        return Err(
            failure_code("OUTPUT_TOO_LARGE", "output exceeds --capture-bytes").with_hint(
                "Page at source or use --native with the original program output options.",
            ),
        );
    }

    let bytes = if bytes.iter().all(u8::is_ascii_whitespace) && from_stderr {
        err_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_default()
    } else {
        bytes
    };
        let s = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            let bytes = e.into_bytes();
            let size = bytes.len();
            let _ = crate::RAW.set(bytes);
            return Ok(json!({
                "binary": true,
                "bytes": size,
                "content_type": "application/octet-stream",
                "recovery_hint": "Repeat with --result-file NEW_FILE to save the content."
            }));
        }
    };
    let mut result = if backend == "blender" {
        let line = s
            .lines()
            .find_map(|l| l.strip_prefix("CRAFT_RESULT "))
            .ok_or_else(|| failure("missing Blender result"))?;
        serde_json::from_str(line).map_err(|_| failure("invalid Blender result"))?
    } else {

        serde_json::from_str(&s)
            .ok()

            .or_else(|| json_lines(&s))
            .unwrap_or_else(|| {
                let mut plain = json!({"stdout":s.trim_end(),"exit_code":0});
                if s.trim().is_empty() {
                    // Status messages and warnings often go to stderr, even on success.
                    let notes = err_rx
                        .recv_timeout(Duration::from_millis(200))
                        .unwrap_or_default();
                    let notes = String::from_utf8_lossy(&notes).trim().to_owned();
                    if !notes.is_empty() {
                        plain["stderr"] = json!(notes);
                    }
                }
                plain
            })
    };
    if verify.is_object() {
        let size = check_file(output, string(&verify["expected_magic"]))?;
        result = json!({"path":output,"bytes":size,"result":result});
    }
    Ok(result)
}
