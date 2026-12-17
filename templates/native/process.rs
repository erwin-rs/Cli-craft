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
        .take(300)
        .collect()
}

pub(super) fn run(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
    let mut cmd = Command::new(string(&data["binary"]));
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
    if data["backend"] == "script" {
        let switch = if data["binary"] == "node" { "-e" } else { "-c" };
        cmd.args([switch, ADAPTER, string(&op["command"]), &params.to_string()]);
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
            ADAPTER,
            "--",
            string(&op["command"]),
            &params.to_string(),
        ]);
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
    let mut child = cmd
        .args(&opts.rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                not_found_err("BACKEND_NOT_FOUND", "backend not installed")
            } else {
                failure_code("BACKEND_SPAWN_FAILED", "cannot start backend")
            }
        })?;
    let stdout = child.stdout.take().ok_or_else(|| failure("missing pipe"))?;
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut pipe = stdout.take(16777217);
        let result = pipe.read_to_end(&mut bytes).map(|_| bytes);
        let _ = tx.send(result);
    });
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stderr {
            let _ = pipe.take(MAX_STDERR_BYTES).read_to_end(&mut bytes);
        }
        let _ = err_tx.send(bytes);
    });
    let start = Instant::now();
    let timeout = Duration::from_millis(op["timeout_ms"].as_u64().unwrap_or(30000));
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
        let mut err = failure_code("BACKEND_FAILED", &msg);
        if !tail.is_empty() {
            err = err.with_details(json!({ "stderr_tail": tail }));
        }
        return Err(err);
    }
    let bytes = rx
        .recv_timeout(timeout.saturating_sub(start.elapsed()))
        .map_err(|_| transient_err("STDOUT_TIMEOUT", "stdout timeout"))?
        .map_err(|_| failure("stdout read failed"))?;
    if bytes.len() > 16777216 {
        return Err(failure_code("OUTPUT_TOO_LARGE", "output exceeds 16 MiB"));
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
