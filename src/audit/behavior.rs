//! Behavior checks for generated HTTP clients. A local server records what the client really
//! sends, so these results cannot come from a program that only prints the expected words.
use super::runner::{
    CANARY_ENV_KEY, CANARY_SECRET_VALUE, ProbeResult, Sandbox, build_minimal_valid_payload,
    run_probe,
};
use crate::core::error::AppError;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub(super) const CANARY_BASIC_KEY: &str = "CLI_CRAFT_CANARY_BASIC";
/// Commands inspected while looking for one read and one write.
const MAX_INSPECTED: usize = 40;

#[derive(Default)]
struct Backend {
    status: u16,
    headers: String,
    body: String,
    requests: Vec<String>,
}

fn serve(listener: TcpListener, state: Arc<Mutex<Backend>>) {
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut buf = [0_u8; 8192];
            while let Ok(n) = stream.read(&mut buf) {
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    if n == 0 {
                        break;
                    }
                    continue;
                };
                let expected = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if n == 0 || body.len() >= expected {
                    break;
                }
            }
            let Ok(mut state) = state.lock() else { break };
            state
                .requests
                .push(String::from_utf8_lossy(&raw).into_owned());
            let reply = format!(
                "HTTP/1.1 {} Reply\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n{}\r\n{}",
                state.status,
                state.body.len(),
                state.headers,
                state.body
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
}

struct Target {
    args: Vec<String>,
    auth: &'static str,
}

struct Lab<'a> {
    bin: &'a Path,
    sandbox: &'a Sandbox,
    timeout_ms: u64,
    base: String,
    state: Arc<Mutex<Backend>>,
}

impl Lab<'_> {
    fn call(
        &self,
        target: &Target,
        reply: (u16, &str, &str),
        yes: bool,
    ) -> Result<(ProbeResult, Vec<String>), AppError> {
        if let Ok(mut state) = self.state.lock() {
            *state = Backend {
                status: reply.0,
                headers: reply.1.to_owned(),
                body: reply.2.to_owned(),
                requests: vec![],
            };
        }
        let mut args: Vec<&str> = target.args.iter().map(String::as_str).collect();
        args.extend(["--base-url", &self.base, "--auth-env", target.auth]);
        if yes {
            args.push("--yes");
        }
        let probe = run_probe(self.bin, &args, self.sandbox, self.timeout_ms, None)?;
        let seen = self
            .state
            .lock()
            .map(|s| s.requests.clone())
            .unwrap_or_default();
        Ok((probe, seen))
    }
}

fn error_of(probe: &ProbeResult) -> Value {
    probe
        .stderr
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<Value>(l).ok())
        .map_or(Value::Null, |v| v["error"].clone())
}

/// Returns None when the target is not a generated HTTP client.
pub(super) fn run(
    bin: &Path,
    sandbox: &Sandbox,
    timeout_ms: u64,
) -> Result<Option<Value>, AppError> {
    let ask = |args: &[&str]| -> Result<Value, AppError> {
        let probe = run_probe(bin, args, sandbox, timeout_ms, None)?;
        Ok(serde_json::from_str(&probe.stdout).unwrap_or(Value::Null))
    };
    if !ask(&["version", "--json"])?["generator_version"].is_string() {
        return Ok(None);
    }
    let list = ask(&["schema", "--full"])?;
    let mut read = None;
    let mut write = None;
    for name in list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["command"].as_str())
        .take(MAX_INSPECTED)
    {
        if read.is_some() && write.is_some() {
            break;
        }
        let mut args = vec!["schema"];
        args.extend(name.split(' '));
        let spec = ask(&args)?;
        if spec["auth_env_supported"] != true {
            return Ok(None);
        }
        let mut call: Vec<String> = name.split(' ').map(str::to_owned).collect();
        call.extend(["--params".into(), build_minimal_valid_payload(Some(&spec))]);
        // Compound credentials need generation-time mapping, so another command fits better.
        let groups = spec["security"].as_array().cloned().unwrap_or_default();
        if groups
            .iter()
            .any(|g| g.as_array().is_some_and(|g| g.len() > 1))
        {
            continue;
        }
        let single = groups.iter().find_map(|g| g.as_array()?.first().cloned());
        let target = Target {
            args: call,
            auth: match single {
                Some(s) if s["kind"] == "basic" => CANARY_BASIC_KEY,
                _ => CANARY_ENV_KEY,
            },
        };
        if spec["annotations"]["requires_confirmation"] == true {
            write.get_or_insert(target);
        } else if spec["annotations"]["read_only"] == true {
            read.get_or_insert(target);
        }
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| {
        AppError::operational(
            "BEHAVIOR_SERVER_FAILED",
            format!("Cannot open a loopback port for behavior checks: {e}"),
            "Allow local connections and run the audit again.",
        )
    })?;
    let port = listener.local_addr().map_or(0, |a| a.port());
    let state = Arc::new(Mutex::new(Backend::default()));
    serve(listener, Arc::clone(&state));
    let lab = Lab {
        bin,
        sandbox,
        timeout_ms,
        base: format!("http://127.0.0.1:{port}"),
        state,
    };
    let mut checks = vec![];
    let mut check = |id: &str, passed: bool, detail: String| {
        checks.push(json!({"id": id, "passed": passed, "detail": detail}));
    };
    let exit = |p: &ProbeResult| format!("exit {:?}", p.exit_code);
    if let Some(target) = &read {
        let echo = format!(r#"{{"echo":"{CANARY_SECRET_VALUE}"}}"#);
        let (probe, seen) = lab.call(target, (200, "", &echo), false)?;
        let sent = seen
            .iter()
            .any(|r| r.contains(CANARY_SECRET_VALUE) || r.contains("Basic "));
        check(
            "CREDENTIAL_ARRIVES",
            sent,
            format!("{} request(s), {}", seen.len(), exit(&probe)),
        );
        let leaked = [&probe.stdout, &probe.stderr]
            .iter()
            .any(|s| s.contains(CANARY_SECRET_VALUE));
        check(
            "ECHOED_CREDENTIAL_HIDDEN",
            probe.exited_zero() && !leaked,
            exit(&probe),
        );

        let data = r#"{"nextPageToken":"PAGE2","key":"PROJ-1","total_tokens":30}"#;
        let (probe, _) = lab.call(target, (200, "", data), false)?;
        let same = serde_json::from_str::<Value>(&probe.stdout).ok()
            == serde_json::from_str::<Value>(data).ok();
        check(
            "DATA_UNCHANGED",
            same,
            "pagination tokens, keys and counters survive".into(),
        );

        for (id, status, code) in [("AUTH_ERROR", 401, 4), ("MISSING_RESOURCE", 404, 6)] {
            let (probe, _) = lab.call(target, (status, "", "{}"), false)?;
            check(
                id,
                probe.exit_code == Some(code),
                format!("HTTP {status} gives {}", exit(&probe)),
            );
        }
        let (probe, _) = lab.call(target, (429, "Retry-After: 7\r\n", "{}"), false)?;
        let error = error_of(&probe);
        check(
            "RATE_LIMIT_WAIT",
            probe.exit_code == Some(5) && error["retry_after_ms"] == 7000,
            format!(
                "{}, retry_after_ms {}",
                exit(&probe),
                error["retry_after_ms"]
            ),
        );
        let (probe, _) = lab.call(
            target,
            (422, "", r#"{"error":"field email is required"}"#),
            false,
        )?;
        check(
            "BACKEND_REASON_SHOWN",
            probe.exit_code == Some(3)
                && error_of(&probe).to_string().contains("email is required"),
            exit(&probe),
        );
    }
    if let Some(target) = &write {
        let (probe, seen) = lab.call(target, (200, "", "{}"), false)?;
        check(
            "WRITE_NEEDS_CONFIRMATION",
            probe.exit_code == Some(3) && seen.is_empty(),
            format!("{}, {} request(s) sent", exit(&probe), seen.len()),
        );
        let (probe, seen) = lab.call(target, (500, "", "{}"), true)?;
        check(
            "UNCERTAIN_WRITE_NOT_RETRYABLE",
            seen.len() == 1 && error_of(&probe)["retryable"] == false,
            format!("{}, {} request(s) sent", exit(&probe), seen.len()),
        );
    }
    let passed = checks.iter().filter(|c| c["passed"] == true).count();
    Ok(Some(json!({
        "passed": passed,
        "total": checks.len(),
        "checks": checks,
    })))
}
