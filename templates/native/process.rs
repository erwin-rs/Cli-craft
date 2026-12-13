use super::*;
use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn check_file(path: &str, kind: &str) -> Result<u64> {
    let file = std::fs::File::open(path).map_err(|_| failure("missing output file"))?;
    let size = file
        .metadata()
        .map_err(|_| failure("missing output metadata"))?
        .len();
    let mut head = vec![];
    file.take(512)
        .read_to_end(&mut head)
        .map_err(|_| failure("unreadable output"))?;
    let valid = match kind {
        "png" => head.starts_with(b"\x89PNG\r\n\x1a\n"),
        "pdf" => head.starts_with(b"%PDF-"),
        "zip" => head.starts_with(b"PK\x03\x04"),
        "jpeg" | "jpg" => head.starts_with(b"\xff\xd8\xff"),
        "gif" => head.starts_with(b"GIF8"),
        "svg" => String::from_utf8_lossy(&head).contains("<svg"),
        "webp" => head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"),
        "blend" => head.starts_with(b"ADAPTER"),
        _ => false,
    };
    if !valid {
        return Err(failure("unexpected output format"));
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
            return Err(invalid("unexpected option in positional value"));
        }
        arg.push_str(&s);
        arg.push_str(suffix);
    }
    Ok(Some(arg))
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
                    return Err(invalid("unsafe file path"));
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
        return Err(invalid("choose a new output path"));
    }
    let mut child = cmd
        .args(&opts.rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                (6, "backend not installed".into())
            } else {
                failure("cannot start backend")
            }
        })?;
    let stdout = child.stdout.take().ok_or_else(|| failure("missing pipe"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut pipe = stdout.take(16777217);
        let result = pipe.read_to_end(&mut bytes).map(|_| bytes);
        let _ = tx.send(result);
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
            return Err((5, "backend timeout".into()));
        }
        thread::sleep(Duration::from_millis(5));
    };
    if !status.success() {
        return Err(failure(&format!("backend exited with {status}")));
    }
    let bytes = rx
        .recv_timeout(timeout.saturating_sub(start.elapsed()))
        .map_err(|_| (5, "stdout timeout".into()))?
        .map_err(|_| failure("stdout read failed"))?;
    if bytes.len() > 16777216 {
        return Err(failure("output exceeds 16 MiB"));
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
