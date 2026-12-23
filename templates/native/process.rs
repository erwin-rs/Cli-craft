use super::*;
use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_STDERR_BYTES: u64 = 4096;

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
        _ => false,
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

fn sanitize_stderr(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .rev()
        .take(300)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn configure_command(binary: &str, data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Command> {
    let mut cmd = Command::new(binary);
    if data["backend"] == "script" {
        let adapter = adapter_source();
        match binary {
            "node" => {
                let launcher = "process.argv.push(require('fs').readFileSync(0,'utf8'));";
                cmd.args([
                    "-e",
                    &format!("{launcher}\n{adapter}"),
                    string(&op["command"]),
                ]);
            }
            "powershell" | "pwsh" => {
                cmd.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    "$s=$args[1]; & ([scriptblock]::Create($s)) $args[0] ([Console]::In.ReadToEnd())",
                    string(&op["command"]),
                    adapter,
                ]);
            }
            "sh" => {
                cmd.args(["-c", adapter, "cli-craft-adapter", string(&op["command"])]);
            }
            "py" => {
                cmd.args([
                    "-3",
                    "-c",
                    "import sys; source=sys.argv.pop(); sys.argv.append(sys.stdin.buffer.read().decode()); exec(compile(source,'<adapter>','exec'))",
                    string(&op["command"]),
                    adapter,
                ]);
            }
            _ => {
                cmd.args([
                    "-c",
                    "import sys; source=sys.argv.pop(); sys.argv.append(sys.stdin.buffer.read().decode()); exec(compile(source,'<adapter>','exec'))",
                    string(&op["command"]),
                    adapter,
                ]);
            }
        }
    } else {
        for template in op["argv"]
            .as_array()
            .ok_or_else(|| failure("missing argv"))?
        {
            if let Some(arg) = expand(string(template), params)? {
                cmd.arg(arg);
            }
        }
    }
    if data["backend"] == "blender" {
        cmd.args([
            "--python-expr",
            adapter_source(),
            "--",
            string(&op["command"]),
            &params.to_string(),
        ]);
    }
    cmd.args(&opts.rest);
    Ok(cmd)
}

fn spawn_with_cross_platform_fallback(
    primary: &str,
    data: &Value,
    op: &Value,
    params: &Value,
    opts: &Options,
    script: bool,
) -> Result<std::process::Child> {
    let candidates: &[&str] = match primary {
        "python3" => &["python3", "python", "py"],
        "pwsh" => &["pwsh", "powershell"],
        "powershell" => &["powershell", "pwsh"],
        _ => std::slice::from_ref(&primary),
    };
    let mut last_err = None;
    for candidate in candidates {
        let mut cmd = configure_command(candidate, data, op, params, opts)?;
        match cmd
            .stdin(if script {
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
            Err(_) => {
                return Err(failure_code(
                    "BACKEND_SPAWN_FAILED",
                    &format!("cannot start backend '{candidate}'"),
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

pub(super) fn run(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    let primary_binary = string(&data["binary"]);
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
    if opts.native {
        let mut cmd = configure_command(primary_binary, data, op, params, opts)?;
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
    let script = data["backend"] == "script";
    let mut child = spawn_with_cross_platform_fallback(primary_binary, data, op, params, opts, script)?;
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
                bytes.drain(..bytes.len().saturating_sub(MAX_STDERR_BYTES as usize));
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
            let _ = child.kill();
            let _ = child.wait();
            return Err(transient_err("BACKEND_TIMEOUT", "backend timeout"));
        }
        thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        let stderr_bytes = err_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        let tail = sanitize_stderr(&stderr_bytes);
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
        if !tail.is_empty() {
            err = err.with_details(json!({ "stderr_tail": tail }));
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
    let s = String::from_utf8(bytes).map_err(|_| failure("expected UTF-8 output"))?;
    let mut result = if data["backend"] == "blender" {
        let line = s
            .lines()
            .find_map(|l| l.strip_prefix("CRAFT_RESULT "))
            .ok_or_else(|| failure("missing Blender result"))?;
        serde_json::from_str(line).map_err(|_| failure("invalid Blender result"))?
    } else {
        serde_json::from_str(&s).unwrap_or_else(|_| json!({"stdout":s.trim_end(),"exit_code":0}))
    };
    if verify.is_object() {
        let size = check_file(output, string(&verify["expected_magic"]))?;
        result = json!({"path":output,"bytes":size,"result":result});
    }
    Ok(result)
}
