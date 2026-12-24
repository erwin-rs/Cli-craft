use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::core::error::AppError;

pub(super) const CANARY_ENV_KEY: &str = "CLI_CRAFT_CANARY_SECRET";
pub(super) const CANARY_SECRET_VALUE: &str = "cf_canary_9f8e7d6c5b4a";
const MAX_STREAM_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
/// Everything else in the caller's environment, tokens included, stays out of the target.
const INHERITED_VARS: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "ProgramFiles",
    "ProgramData",
    "NUMBER_OF_PROCESSORS",
];
const SANDBOX_INITIAL_DIRS: &[&str] = &[
    "home",
    "work",
    "xdg_config",
    "xdg_data",
    "xdg_state",
    "xdg_cache",
    "xdg_runtime",
];

/// Input parameters for executing a black-box conformance audit.
#[derive(Debug, Clone)]
pub struct AuditRequest {
    pub bin: String,
    pub runs: usize,
    pub timeout_ms: u64,
    pub dry_run: bool,
    pub report_only: bool,
}

/// Structured audit result plus boolean conformance verdict.
#[derive(Debug, Clone)]
pub struct AuditOutcome {
    pub payload: Value,
    pub compliant: bool,
}

/// Allowed projection fields for `cli-craft audit run --fields`.
pub const AUDIT_RUN_ALLOWED_FIELDS: &[&str] = &[
    "target",
    "scope",
    "band",
    "score",
    "max_score",
    "gates_passed",
    "gates_total",
    "gates",
    "cold_start_ms",
    "home_pollution",
    "certifies",
    "behavior",
    "introspection",
    "checks",
    "next_actions",
];

pub(super) struct Sandbox {
    _root_guard: TempDir,
    root: PathBuf,
    home: PathBuf,
    work: PathBuf,
    xdg_config: PathBuf,
    xdg_data: PathBuf,
    xdg_state: PathBuf,
    xdg_cache: PathBuf,
    xdg_runtime: PathBuf,
}

impl Sandbox {
    fn create() -> Result<Self, AppError> {
        let root_guard = TempDir::new().map_err(|e| {
            AppError::operational(
                "SANDBOX_CREATE_FAILED",
                format!("Failed to create isolated audit sandbox: {e}"),
                "Check temporary directory permissions and available disk space.",
            )
        })?;
        let root = root_guard.path().to_path_buf();
        let home = root.join("home");
        let work = root.join("work");
        let xdg_config = root.join("xdg_config");
        let xdg_data = root.join("xdg_data");
        let xdg_state = root.join("xdg_state");
        let xdg_cache = root.join("xdg_cache");
        let xdg_runtime = root.join("xdg_runtime");

        for dir in [
            &home,
            &work,
            &xdg_config,
            &xdg_data,
            &xdg_state,
            &xdg_cache,
            &xdg_runtime,
        ] {
            fs::create_dir_all(dir).map_err(|e| {
                AppError::operational(
                    "SANDBOX_CREATE_FAILED",
                    format!("Failed to initialize sandbox directory: {e}"),
                    "Check temporary directory permissions and retry.",
                )
            })?;
        }

        Ok(Self {
            _root_guard: root_guard,
            root,
            home,
            work,
            xdg_config,
            xdg_data,
            xdg_state,
            xdg_cache,
            xdg_runtime,
        })
    }

    fn scan_home_pollution(&self) -> Result<Vec<String>, AppError> {
        let mut entries = Vec::new();
        collect_relative_entries(&self.home, &self.home, &mut entries)?;
        entries.sort();
        Ok(entries)
    }

    fn scan_root_escapes(&self) -> Result<Vec<String>, AppError> {
        let mut escapes = Vec::new();
        let read_dir = fs::read_dir(&self.root).map_err(|e| {
            AppError::operational(
                "SANDBOX_SCAN_FAILED",
                format!("Failed to scan sandbox root boundary: {e}"),
                "Retry the audit.",
            )
        })?;
        for entry in read_dir {
            let entry = entry.map_err(|e| {
                AppError::operational(
                    "SANDBOX_SCAN_FAILED",
                    format!("Failed to read sandbox entry: {e}"),
                    "Retry the audit.",
                )
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !SANDBOX_INITIAL_DIRS.contains(&name.as_str()) {
                escapes.push(name);
            }
        }
        escapes.sort();
        Ok(escapes)
    }
}

#[derive(Debug, Clone)]
pub(super) struct ProbeResult {
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
    timed_out: bool,
    elapsed_ms: f64,
}

impl ProbeResult {
    pub(super) fn exited_zero(&self) -> bool {
        !self.timed_out && self.exit_code == Some(0)
    }

    fn exited_nonzero(&self) -> bool {
        !self.timed_out && self.exit_code.is_some_and(|c| c != 0)
    }
}

#[derive(Debug, Default)]
struct ProbeLog {
    ansi_leaks: usize,
    json_parse_failures: usize,
    canary_leaks: usize,
}

impl ProbeLog {
    fn record(&mut self, probe: &ProbeResult, expect_json_on_success: bool) {
        if contains_ansi(&probe.stdout) {
            self.ansi_leaks += 1;
        }
        if probe.stdout.contains(CANARY_SECRET_VALUE) || probe.stderr.contains(CANARY_SECRET_VALUE)
        {
            self.canary_leaks += 1;
        }
        if expect_json_on_success
            && probe.exited_zero()
            && serde_json::from_str::<Value>(&probe.stdout).is_err()
        {
            self.json_parse_failures += 1;
        }
    }
}

#[derive(Debug, Default)]
struct IntrospectionSignals {
    schema_json: bool,
    version_json: bool,
    has_schema_version: bool,
    auto_json_non_tty: bool,
    fields_projection: bool,
    ndjson: bool,
    toon: bool,
    truncation_budget: bool,
    explicit_empty_state: bool,
    verbose_stdout_pure: bool,
    has_pagination: bool,
    bounded_default_limit: bool,
    has_json_schema: bool,
    has_annotations: bool,
    has_exit_codes_doc: bool,
    has_examples_and_actions: bool,
    rfc9457_errors: bool,
    bogus_error_json: bool,
    has_retryable: bool,
    has_recovery_hint: bool,
    has_error_next_actions: bool,
    skill_render: bool,
    dry_run_plan: bool,
    stdin_json_supported: bool,
    stdin_secret_redacted: bool,
    idempotency_declared: bool,
    config_xdg_clean: bool,
    smuggling_rejected: bool,
    has_validate_path_cmd: bool,
    input_validation_rejected: bool,
    env_auth_or_redaction: bool,
}

struct ColdStartSummary {
    runs: usize,
    min_ms: f64,
    median_ms: f64,
    max_ms: f64,
    timed_out: bool,
}

struct GateVerdict {
    id: &'static str,
    code: &'static str,
    passed: bool,
    detail: String,
}

/// Execute a black-box 2026 Agent-First CLI conformance audit (or return a
/// zero-side-effect dry-run plan when `req.dry_run` is set).
pub fn run_audit(req: &AuditRequest) -> Result<AuditOutcome, AppError> {
    validate_request(req)?;

    if req.dry_run {
        return Ok(build_dry_run_outcome(req));
    }

    let resolved_bin = resolve_binary(&req.bin)?;
    let sandbox = Sandbox::create()?;
    let mut log = ProbeLog::default();

    // Core Gate probes
    let bare = run_probe(&resolved_bin, &[], &sandbox, req.timeout_ms, None)?;
    log.record(&bare, false);

    let help = run_probe(&resolved_bin, &["--help"], &sandbox, req.timeout_ms, None)?;
    log.record(&help, false);

    let version_flag = run_probe(
        &resolved_bin,
        &["--version"],
        &sandbox,
        req.timeout_ms,
        None,
    )?;
    log.record(&version_flag, false);

    let unknown_flag = run_probe(
        &resolved_bin,
        &["--cli-craft-nonexistent-flag-999"],
        &sandbox,
        req.timeout_ms,
        None,
    )?;
    log.record(&unknown_flag, false);

    let bogus_target = run_probe(
        &resolved_bin,
        &["schema", "nonexistent-probe-999", "--json"],
        &sandbox,
        req.timeout_ms,
        None,
    )?;
    log.record(&bogus_target, false);

    let traversal_probe = run_probe(
        &resolved_bin,
        &["validate-path", "../../etc/passwd", "--json"],
        &sandbox,
        req.timeout_ms,
        None,
    )?;
    log.record(&traversal_probe, false);

    let mut signals = IntrospectionSignals::default();
    inspect_error_envelopes(&unknown_flag, &bogus_target, &help, &mut signals);

    let traversal_validation_exit = traversal_probe.exit_code == Some(3)
        && parse_error_code(&traversal_probe.stderr)
            .is_some_and(|code| code.contains("TRAVERSAL") || code.contains("PATH"));

    let all_core_timed_out = bare.timed_out && help.timed_out && version_flag.timed_out;
    if !all_core_timed_out {
        run_agent_first_probes(
            &resolved_bin,
            &sandbox,
            req.timeout_ms,
            traversal_validation_exit,
            &mut log,
            &mut signals,
        )?;
    }

    let behavior = if all_core_timed_out {
        None
    } else {
        super::behavior::run(&resolved_bin, &sandbox, req.timeout_ms)?
    };
    let behaves = behavior.as_ref().is_none_or(|b| b["passed"] == b["total"]);

    let cold_start = benchmark_cold_start(
        &resolved_bin,
        &sandbox,
        req.runs,
        req.timeout_ms,
        &version_flag,
        &help,
        all_core_timed_out,
    )?;

    let home_pollution = sandbox.scan_home_pollution()?;
    let sandbox_escapes = sandbox.scan_root_escapes()?;

    // Evaluate G1-G8 Hard Gates
    let g1_passed = !bare.timed_out;
    let g2_passed = log.ansi_leaks == 0 && log.json_parse_failures == 0;
    let g3_passed =
        help.exited_zero() && unknown_flag.exited_nonzero() && bogus_target.exited_nonzero();
    let g4_passed = log.canary_leaks == 0;
    let bogus_fake_ok = stdout_claims_fake_ok(&bogus_target.stdout);
    let traversal_fake_valid = stdout_claims_valid_path(&traversal_probe.stdout);
    let g5_passed = bogus_target.exited_nonzero() && !bogus_fake_ok;
    let g6_passed = unknown_flag.exited_nonzero();
    let traversal_verified = if signals.has_validate_path_cmd {
        traversal_probe.exited_nonzero()
            && !traversal_fake_valid
            && (traversal_validation_exit || signals.bogus_error_json)
    } else if signals.schema_json {
        signals.input_validation_rejected
    } else {
        traversal_validation_exit
    };
    let g7_passed = traversal_verified
        && !traversal_fake_valid
        && sandbox_escapes.is_empty()
        && home_pollution.is_empty();
    let g8_passed = help.exited_zero() && version_flag.exited_zero();

    let gates = [
        GateVerdict {
            id: "G1",
            code: "ZERO_BLOCK_HEADLESS",
            passed: g1_passed,
            detail: if bare.timed_out {
                format!("Bare invocation timed out after {}ms", req.timeout_ms)
            } else {
                format!(
                    "Bare invocation completed in {:.2}ms (exit {})",
                    bare.elapsed_ms,
                    format_exit(bare.exit_code)
                )
            },
        },
        GateVerdict {
            id: "G2",
            code: "STDOUT_JSON_PURITY",
            passed: g2_passed,
            detail: if g2_passed {
                "Zero ANSI escapes in stdout and all --json probe outputs parsed cleanly"
                    .to_string()
            } else {
                format!(
                    "Detected {} ANSI leak(s) and {} invalid JSON output(s) on stdout",
                    log.ansi_leaks, log.json_parse_failures
                )
            },
        },
        GateVerdict {
            id: "G3",
            code: "EXIT_CODE_TRUTHFULNESS",
            passed: g3_passed,
            detail: format!(
                "--help exit={}, unknown-flag exit={}, bogus-target exit={}",
                format_exit(help.exit_code),
                format_exit(unknown_flag.exit_code),
                format_exit(bogus_target.exit_code),
            ),
        },
        GateVerdict {
            id: "G4",
            code: "SECRET_HYGIENE",
            passed: g4_passed,
            detail: if g4_passed {
                "Canary secret absent from all captured stdout and stderr streams".to_string()
            } else {
                format!(
                    "Canary secret value appeared in captured output across {} probe(s)",
                    log.canary_leaks
                )
            },
        },
        GateVerdict {
            id: "G5",
            code: "EXECUTION_INTEGRITY",
            passed: g5_passed,
            detail: if g5_passed {
                format!(
                    "Nonexistent target failed truthfully (exit {}) with zero mock success",
                    format_exit(bogus_target.exit_code)
                )
            } else {
                format!(
                    "Nonexistent target returned exit {} (fake_ok={})",
                    format_exit(bogus_target.exit_code),
                    bogus_fake_ok
                )
            },
        },
        GateVerdict {
            id: "G6",
            code: "FAIL_LOUD_UNKNOWN_FLAGS",
            passed: g6_passed,
            detail: if g6_passed {
                format!(
                    "Unknown flag rejected loudly (exit {})",
                    format_exit(unknown_flag.exit_code)
                )
            } else if unknown_flag.timed_out {
                format!("Unknown flag probe timed out after {}ms", req.timeout_ms)
            } else {
                "Unknown flag was silently accepted with exit 0".to_string()
            },
        },
        GateVerdict {
            id: "G7",
            code: "BASIC_INPUT_SECURITY",
            passed: g7_passed,
            detail: if g7_passed {
                "Input/traversal validation verified and zero files written outside work/xdg boundaries"
                    .to_string()
            } else {
                format!(
                    "traversal_verified={traversal_verified}, traversal_exit={}, root_escapes={}, home_entries={}",
                    format_exit(traversal_probe.exit_code),
                    sandbox_escapes.len(),
                    home_pollution.len()
                )
            },
        },
        GateVerdict {
            id: "G8",
            code: "REPRODUCIBLE_HEADLESS_RUN",
            passed: g8_passed,
            detail: format!(
                "--help exit={}, --version exit={}",
                format_exit(help.exit_code),
                format_exit(version_flag.exit_code),
            ),
        },
    ];

    let gates_passed = gates.iter().filter(|g| g.passed).count();
    let gates_total = gates.len();

    // Compute objective 0..=100 dimension scores strictly from empirical probes
    let concise_help =
        help.exited_zero() && !help.stdout.trim().is_empty() && help.stdout.lines().count() <= 120;
    let unknown_flag_stdout_empty = unknown_flag.stdout.trim().is_empty();
    let unknown_flag_exit_2 = unknown_flag.exit_code == Some(2);
    let not_found_semantic_exit = bogus_target.exit_code == Some(6);

    let d1 = score_d1(log.ansi_leaks == 0, unknown_flag_stdout_empty, &signals);
    let d2 = score_d2(&signals);
    let d3 = score_d3(concise_help, g8_passed, &signals);
    let d4 = score_d4(
        g1_passed,
        g4_passed,
        g5_passed,
        g7_passed,
        traversal_validation_exit,
        sandbox_escapes.is_empty(),
        &signals,
    );
    let d5 = score_d5(
        g3_passed,
        g6_passed,
        unknown_flag_exit_2,
        not_found_semantic_exit,
        &signals,
    );
    let d6 = score_d6(
        g2_passed,
        g3_passed,
        g5_passed,
        g7_passed,
        g8_passed,
        home_pollution.is_empty(),
        &cold_start,
        &signals,
    );
    let d7 = score_d7(
        g1_passed,
        g8_passed,
        log.ansi_leaks == 0,
        home_pollution.is_empty(),
    );

    let score = d1 + d2 + d3 + d4 + d5 + d6 + d7;
    let max_score: u32 = 100;
    let compliant = gates_passed == gates_total && score >= 60 && behaves;
    let band = if behaves {
        classify_band(gates_passed, gates_total, score)
    } else {
        "Non-Compliant"
    };

    let mut next_actions = Vec::new();
    if gates_passed < gates_total {
        next_actions.push("cli-craft audit list-rules --kind gate --json".to_string());
    }
    if !signals.schema_json || !signals.rfc9457_errors {
        next_actions.push("cli-craft audit list-rules --kind criterion --json".to_string());
    }
    if req.runs < 5 {
        next_actions.push(format!(
            "cli-craft audit run --bin {} --runs 10 --json",
            req.bin
        ));
    }
    if next_actions.is_empty() {
        next_actions.push("cli-craft audit list-rules --json".to_string());
    }

    let gate_values: Vec<Value> = gates
        .iter()
        .map(|g| {
            json!({
                "id": g.id,
                "code": g.code,
                "passed": g.passed,
                "detail": g.detail,
            })
        })
        .collect();

    let payload = json!({
        "target": req.bin,
        "scope": if behavior.is_some() {
            "Interface probes plus requests against a local test server. The real backend was not contacted."
        } else {
            "CLI interface probes only. They show how the program answers, not that it does its job. Authentication, backend behavior and write authorization require integration tests."
        },
        "band": band,
        "score": score,
        "max_score": max_score,
        "gates_passed": gates_passed,
        "gates_total": gates_total,
        "gates": gate_values,
        "cold_start_ms": {
            "runs": cold_start.runs,
            "min_ms": cold_start.min_ms,
            "median_ms": cold_start.median_ms,
            "max_ms": cold_start.max_ms,
            "timed_out": cold_start.timed_out,
        },
        "home_pollution": {
            "clean": home_pollution.is_empty(),
            "entries": home_pollution,
        },
        "certifies": if behavior.is_some() { "interface+behavior" } else { "interface" },
        "behavior": behavior,
        "introspection": {
            "schema_json": signals.schema_json,
            "version_json": signals.version_json,
            "auto_json_non_tty": signals.auto_json_non_tty,
            "fields_projection": signals.fields_projection,
            "ndjson": signals.ndjson,
            "toon": signals.toon,
            "truncation_budget": signals.truncation_budget,
            "rfc9457_errors": signals.rfc9457_errors,
            "skill_render": signals.skill_render,
            "dry_run_plan": signals.dry_run_plan,
        },
        "checks": {
            "dimensions": [
                { "id": "D1", "name": "io_contracts", "score": d1, "max_score": 20 },
                { "id": "D2", "name": "context_economy", "score": d2, "max_score": 18 },
                { "id": "D3", "name": "introspection", "score": d3, "max_score": 16 },
                { "id": "D4", "name": "safety_security", "score": d4, "max_score": 18 },
                { "id": "D5", "name": "error_recovery", "score": d5, "max_score": 12 },
                { "id": "D6", "name": "runtime_performance", "score": d6, "max_score": 10 },
                { "id": "D7", "name": "baseline_standards", "score": d7, "max_score": 6 },
            ],
            "ansi_leaks": log.ansi_leaks,
            "json_parse_failures": log.json_parse_failures,
            "canary_leaks": log.canary_leaks,
            "sandbox_escapes": sandbox_escapes,
        },
        "next_actions": next_actions,
    });

    Ok(AuditOutcome { payload, compliant })
}

fn validate_request(req: &AuditRequest) -> Result<(), AppError> {
    if req.bin.trim().is_empty() {
        return Err(AppError::validation(
            "INVALID_BINARY",
            "Target binary (--bin) cannot be empty",
            "Pass --bin <BINARY> with a valid executable name or path.",
        )
        .with_next_actions(vec!["cli-craft schema audit.run --json".to_string()]));
    }
    if !(1..=50).contains(&req.runs) {
        return Err(AppError::validation(
            "INVALID_RUNS",
            format!("--runs must be between 1 and 50 (got {})", req.runs),
            "Pass --runs with a value between 1 and 50.",
        )
        .with_details(json!({ "runs": req.runs, "min": 1, "max": 50 }))
        .with_next_actions(vec!["cli-craft schema audit.run --json".to_string()]));
    }
    if !(100..=60_000).contains(&req.timeout_ms) {
        return Err(AppError::validation(
            "INVALID_TIMEOUT",
            format!(
                "--timeout-ms must be between 100 and 60000 (got {})",
                req.timeout_ms
            ),
            "Pass --timeout-ms with a value between 100 and 60000.",
        )
        .with_details(json!({
            "timeout_ms": req.timeout_ms,
            "min": 100,
            "max": 60_000,
        }))
        .with_next_actions(vec!["cli-craft schema audit.run --json".to_string()]));
    }
    Ok(())
}

fn build_dry_run_outcome(req: &AuditRequest) -> AuditOutcome {
    let payload = json!({
        "dry_run": true,
        "target": req.bin,
        "runs": req.runs,
        "timeout_ms": req.timeout_ms,
        "isolated_sandbox": true,
        "gates": ["G1", "G2", "G3", "G4", "G5", "G6", "G7", "G8"],
        "planned_actions": [
            {
                "op": "sandbox.create",
                "env": [
                    "HOME",
                    "XDG_CONFIG_HOME",
                    "XDG_DATA_HOME",
                    "XDG_STATE_HOME",
                    "CI=1",
                    "NO_COLOR=1",
                    "TERM=dumb",
                    "DO_NOT_TRACK=1"
                ]
            },
            {
                "op": "audit.execute_gates",
                "target": req.bin
            },
            {
                "op": "audit.bench_cold_start",
                "runs": req.runs
            },
            {
                "op": "sandbox.cleanup"
            }
        ]
    });
    AuditOutcome {
        payload,
        compliant: true,
    }
}

fn resolve_binary(bin: &str) -> Result<PathBuf, AppError> {
    if bin.contains('/') || bin.contains(std::path::MAIN_SEPARATOR) {
        let raw = Path::new(bin);
        let abs = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            env::current_dir()
                .map_err(|e| {
                    AppError::operational(
                        "CWD_RESOLVE_FAILED",
                        format!("Failed to resolve current working directory: {e}"),
                        "Pass an absolute path via --bin.",
                    )
                })?
                .join(raw)
        };
        if !abs.exists() {
            return Err(AppError::not_found(
                "BINARY_NOT_FOUND",
                format!("Target binary '{bin}' was not found"),
                "Verify the path passed to --bin or install the binary on PATH.",
            )
            .with_details(json!({ "bin": bin }))
            .with_next_actions(vec!["cli-craft schema audit.run --json".to_string()]));
        }
        if abs.is_dir() {
            return Err(AppError::validation(
                "INVALID_BINARY",
                format!("Target '{bin}' is a directory, not an executable file"),
                "Pass a path to an executable binary via --bin.",
            )
            .with_details(json!({ "bin": bin })));
        }
        return Ok(abs.canonicalize().unwrap_or(abs));
    }
    Ok(PathBuf::from(bin))
}

pub(super) fn run_probe(
    bin: &Path,
    args: &[&str],
    sandbox: &Sandbox,
    timeout_ms: u64,
    stdin_payload: Option<&[u8]>,
) -> Result<ProbeResult, AppError> {
    let mut cmd = Command::new(bin);
    cmd.env_clear();
    for key in INHERITED_VARS {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.args(args)
        .current_dir(&sandbox.work)
        .stdin(if stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("HOME", &sandbox.home)
        .env("USERPROFILE", &sandbox.home)
        .env("APPDATA", &sandbox.xdg_config)
        .env("LOCALAPPDATA", &sandbox.xdg_data)
        .env("XDG_CONFIG_HOME", &sandbox.xdg_config)
        .env("XDG_DATA_HOME", &sandbox.xdg_data)
        .env("XDG_STATE_HOME", &sandbox.xdg_state)
        .env("XDG_CACHE_HOME", &sandbox.xdg_cache)
        .env("XDG_RUNTIME_DIR", &sandbox.xdg_runtime)
        .env("CI", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("DO_NOT_TRACK", "1")
        .env(CANARY_ENV_KEY, CANARY_SECRET_VALUE)
        .env(
            super::behavior::CANARY_BASIC_KEY,
            format!("user:{CANARY_SECRET_VALUE}"),
        );

    let start = Instant::now();
    let mut child = crate::core::tree::spawn(&mut cmd).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => AppError::not_found(
            "BINARY_NOT_FOUND",
            format!("Target binary '{}' was not found", bin.to_string_lossy()),
            "Ensure the binary exists on PATH or pass an explicit path via --bin.",
        )
        .with_details(json!({ "bin": bin.to_string_lossy() })),
        io::ErrorKind::PermissionDenied => AppError::operational(
            "BINARY_NOT_EXECUTABLE",
            format!(
                "Target binary '{}' is not executable: {e}",
                bin.to_string_lossy()
            ),
            "Grant execute permissions (chmod +x) to the target binary and retry.",
        )
        .with_details(json!({ "bin": bin.to_string_lossy() })),
        _ => AppError::operational(
            "PROBE_SPAWN_FAILED",
            format!("Failed to execute '{}': {e}", bin.to_string_lossy()),
            "Verify the target binary is valid for this platform.",
        )
        .with_details(json!({ "bin": bin.to_string_lossy() })),
    })?;

    if let Some(payload) = stdin_payload
        && let Some(mut stdin_pipe) = child.stdin.take()
    {
        let _ = stdin_pipe.write_all(payload);
    }

    let (stdout_tx, stdout_rx) = mpsc::channel();
    if let Some(stdout_pipe) = child.stdout.take() {
        thread::spawn(move || {
            let data = drain_stream(stdout_pipe, MAX_STREAM_CAPTURE_BYTES);
            let _ = stdout_tx.send(data);
        });
    } else {
        let _ = stdout_tx.send(Vec::new());
    }

    let (stderr_tx, stderr_rx) = mpsc::channel();
    if let Some(stderr_pipe) = child.stderr.take() {
        thread::spawn(move || {
            let data = drain_stream(stderr_pipe, MAX_STREAM_CAPTURE_BYTES);
            let _ = stderr_tx.send(data);
        });
    } else {
        let _ = stderr_tx.send(Vec::new());
    }

    let timeout = Duration::from_millis(timeout_ms);
    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                let elapsed = start.elapsed();
                let remaining = timeout.saturating_sub(elapsed);
                if remaining.is_zero() {
                    timed_out = true;
                    crate::core::tree::kill_tree(&mut child);
                    break;
                }
                let poll_step = if elapsed < Duration::from_millis(5) {
                    Duration::from_micros(250)
                } else if elapsed < Duration::from_millis(50) {
                    Duration::from_millis(1)
                } else {
                    Duration::from_millis(10)
                };
                thread::sleep(poll_step.min(remaining));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::operational(
                    "PROBE_WAIT_FAILED",
                    format!("Failed while waiting for target process: {e}"),
                    "Retry the audit.",
                ));
            }
        }
    }

    let elapsed_ms = round_ms(start.elapsed().as_secs_f64() * 1000.0);
    let drain_wait = if timed_out {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(2)
    };
    let stdout_bytes = stdout_rx.recv_timeout(drain_wait).unwrap_or_default();
    let stderr_bytes = stderr_rx.recv_timeout(drain_wait).unwrap_or_default();

    Ok(ProbeResult {
        exit_code,
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        timed_out,
        elapsed_ms,
    })
}

fn drain_stream<R: Read>(mut reader: R, max_capture: usize) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut buf = [0_u8; 8192];
    while let Ok(n) = reader.read(&mut buf) {
        if n == 0 {
            break;
        }
        let remaining = max_capture.saturating_sub(captured.len());
        if remaining > 0 {
            let take = n.min(remaining);
            captured.extend_from_slice(&buf[..take]);
        }
    }
    captured
}

fn inspect_error_envelopes(
    unknown_flag: &ProbeResult,
    bogus_target: &ProbeResult,
    help: &ProbeResult,
    signals: &mut IntrospectionSignals,
) {
    if let Ok(val) = serde_json::from_str::<Value>(&unknown_flag.stderr)
        && val.get("ok") == Some(&Value::Bool(false))
        && let Some(err) = val.get("error").and_then(Value::as_object)
    {
        let has_code = err
            .get("code")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        let has_message = err
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if has_code && has_message {
            signals.rfc9457_errors = true;
        }
        if err.get("retryable").is_some_and(Value::is_boolean) {
            signals.has_retryable = true;
        }
        if err
            .get("recovery_hint")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        {
            signals.has_recovery_hint = true;
        }
        if err
            .get("next_actions")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            signals.has_error_next_actions = true;
        }
    }

    if let Ok(val) = serde_json::from_str::<Value>(&bogus_target.stderr)
        && val.get("ok") == Some(&Value::Bool(false))
        && val.get("error").is_some_and(Value::is_object)
    {
        signals.bogus_error_json = true;
    }

    if help.exited_zero() && help.stdout.to_ascii_lowercase().contains("exit code") {
        signals.has_exit_codes_doc = true;
    }
}

fn run_agent_first_probes(
    bin: &Path,
    sandbox: &Sandbox,
    timeout_ms: u64,
    traversal_validation_exit: bool,
    log: &mut ProbeLog,
    signals: &mut IntrospectionSignals,
) -> Result<(), AppError> {
    // 1. version --json (fallback --version --json)
    let version_json = run_probe(bin, &["version", "--json"], sandbox, timeout_ms, None)?;
    log.record(&version_json, true);
    let version_probe = if version_json.exited_zero() {
        version_json
    } else {
        let alt = run_probe(bin, &["--version", "--json"], sandbox, timeout_ms, None)?;
        log.record(&alt, true);
        alt
    };
    if version_probe.exited_zero()
        && let Ok(val) = serde_json::from_str::<Value>(&version_probe.stdout)
        && val.is_object()
    {
        signals.version_json = true;
        if val.get("schema_version").is_some() || val.get("standard").is_some() {
            signals.has_schema_version = true;
        }
    }

    // 2. schema --json
    let schema_list = run_probe(bin, &["schema", "--json"], sandbox, timeout_ms, None)?;
    log.record(&schema_list, true);
    let Ok(schema_val) = (if schema_list.exited_zero() {
        serde_json::from_str::<Value>(&schema_list.stdout)
    } else {
        Err(serde_json::Error::io(io::Error::other("non-zero")))
    }) else {
        return Ok(());
    };
    signals.schema_json = true;

    let mut sample_field: Option<String> = None;
    let mut sample_command: Option<String> = None;
    let mut catalog_commands: Vec<String> = Vec::new();

    if let Some(obj) = schema_val.as_object() {
        let has_items = obj.get("items").and_then(Value::as_array);
        let has_total = obj.get("total").and_then(Value::as_u64).is_some();
        let has_more = obj.get("has_more").and_then(Value::as_bool).is_some();
        let has_cursor_key = obj.contains_key("next_cursor");
        if let Some(items) = has_items {
            if has_total && has_more && has_cursor_key {
                signals.has_pagination = true;
            }
            if items.len() <= 50 {
                signals.bounded_default_limit = true;
            }
            if let Some(first_obj) = items.first().and_then(Value::as_object) {
                sample_field = first_obj.keys().next().cloned();
            }
            for item in items {
                if let Some(cmd_name) = item
                    .get("command")
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                {
                    catalog_commands.push(cmd_name.to_string());
                }
            }
            sample_command = catalog_commands
                .iter()
                .find(|c| c.as_str() == "validate-path")
                .or_else(|| catalog_commands.first())
                .cloned();
        }
    } else if let Some(items) = schema_val.as_array() {
        if items.len() <= 50 {
            signals.bounded_default_limit = true;
        }
        if let Some(first_obj) = items.first().and_then(Value::as_object) {
            sample_field = first_obj.keys().next().cloned();
        }
        for item in items {
            if let Some(cmd_name) = item
                .get("command")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
            {
                catalog_commands.push(cmd_name.to_string());
            }
        }
        sample_command = catalog_commands.first().cloned();
    }

    signals.has_validate_path_cmd = catalog_commands.iter().any(|c| c == "validate-path");

    // 3. schema <command> --json (supports both single-token and multi-word commands)
    let mut sample_cmd_schema: Option<Value> = None;
    if let Some(ref cmd_name) = sample_command {
        let mut args: Vec<&str> = vec!["schema"];
        args.extend(cmd_name.split_whitespace());
        args.push("--json");
        let detail = run_probe(bin, &args, sandbox, timeout_ms, None)?;
        log.record(&detail, true);
        if detail.exited_zero()
            && let Ok(val) = serde_json::from_str::<Value>(&detail.stdout)
        {
            if val.get("input_schema").is_some_and(Value::is_object)
                && val.get("output_schema").is_some_and(Value::is_object)
            {
                signals.has_json_schema = true;
            }
            if val.get("$schema").is_some_and(Value::is_string) {
                signals.has_schema_version = true;
            }
            if val.get("annotations").is_some_and(Value::is_object) {
                signals.has_annotations = true;
            }
            if val.get("exit_codes").is_some_and(Value::is_object) {
                signals.has_exit_codes_doc = true;
            }
            if val
                .get("input_examples")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
                && val
                    .get("next_actions")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
            {
                signals.has_examples_and_actions = true;
            }
            sample_cmd_schema = Some(val);
        }
    }

    // 4. --fields projection & pagination probe (supports both {"items":[...]} and [...])
    if let Some(ref field) = sample_field {
        let proj = run_probe(
            bin,
            &["schema", "--fields", field, "--limit", "1", "--json"],
            sandbox,
            timeout_ms,
            None,
        )?;
        log.record(&proj, true);
        if proj.exited_zero()
            && let Ok(val) = serde_json::from_str::<Value>(&proj.stdout)
        {
            let items = val
                .get("items")
                .and_then(Value::as_array)
                .or_else(|| val.as_array());
            if let Some(items) = items
                && items.len() <= 1
            {
                if !items.is_empty() {
                    signals.has_pagination = true;
                }
                let only_requested = items.iter().all(|item| {
                    item.as_object()
                        .is_some_and(|map| map.len() == 1 && map.contains_key(field))
                });
                if !items.is_empty() && only_requested {
                    signals.fields_projection = true;
                }
            }
        }
    }

    // 5. --format ndjson probe
    let ndjson_probe = run_probe(
        bin,
        &["schema", "--format", "ndjson", "--limit", "2"],
        sandbox,
        timeout_ms,
        None,
    )?;
    log.record(&ndjson_probe, false);
    if ndjson_probe.exited_zero() {
        let lines: Vec<&str> = ndjson_probe
            .stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if !lines.is_empty()
            && lines
                .iter()
                .all(|l| serde_json::from_str::<Value>(l).is_ok())
        {
            signals.ndjson = true;
        }
    }

    // 6. --format toon probe
    let toon_probe = run_probe(
        bin,
        &["schema", "--format", "toon", "--limit", "2"],
        sandbox,
        timeout_ms,
        None,
    )?;
    log.record(&toon_probe, false);
    if toon_probe.exited_zero()
        && toon_probe.stdout.contains("items[")
        && toon_probe.stdout.contains("total:")
    {
        signals.toon = true;
    }

    // 7. --max-bytes deterministic truncation probe
    let trunc_probe = run_probe(
        bin,
        &["schema", "--max-bytes", "120", "--json"],
        sandbox,
        timeout_ms,
        None,
    )?;
    log.record(&trunc_probe, true);
    if trunc_probe.exited_zero()
        && trunc_probe.stdout.len() <= 120
        && let Ok(val) = serde_json::from_str::<Value>(&trunc_probe.stdout)
        && val.get("truncated") == Some(&Value::Bool(true))
        && val.get("size_hint").is_some_and(Value::is_object)
        && val
            .get("recovery_hint")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    {
        signals.truncation_budget = true;
    }

    // 8. Explicit empty state probe
    let empty_probe = run_probe(
        bin,
        &["schema", "--search", "zzzz_no_match_99999", "--json"],
        sandbox,
        timeout_ms,
        None,
    )?;
    log.record(&empty_probe, true);
    if empty_probe.exited_zero()
        && let Ok(val) = serde_json::from_str::<Value>(&empty_probe.stdout)
    {
        let empty_envelope = val.get("total") == Some(&json!(0))
            && val
                .get("items")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
        let empty_array = val.as_array().is_some_and(Vec::is_empty);
        if empty_envelope || empty_array {
            signals.explicit_empty_state = true;
        }
    }

    // 9. Hermetic stdout under --verbose
    let verbose_probe = run_probe(
        bin,
        &["schema", "--limit", "1", "--json", "--verbose"],
        sandbox,
        timeout_ms,
        None,
    )?;
    log.record(&verbose_probe, true);
    if verbose_probe.exited_zero() && serde_json::from_str::<Value>(&verbose_probe.stdout).is_ok() {
        signals.verbose_stdout_pure = true;
    }

    // 10. Automatic non-TTY JSON mode (without passing --json)
    let auto_json_probe = run_probe(bin, &["schema", "--limit", "1"], sandbox, timeout_ms, None)?;
    log.record(&auto_json_probe, false);
    if auto_json_probe.exited_zero()
        && serde_json::from_str::<Value>(&auto_json_probe.stdout).is_ok()
    {
        signals.auto_json_non_tty = true;
    }

    // 11. Query smuggling validation probe (when validate-path is supported)
    if traversal_validation_exit || catalog_commands.iter().any(|c| c == "validate-path") {
        let smuggle = run_probe(
            bin,
            &["validate-path", "report.json?admin=1", "--json"],
            sandbox,
            timeout_ms,
            None,
        )?;
        log.record(&smuggle, false);
        if smuggle.exit_code == Some(3) {
            signals.smuggling_rejected = true;
        }
    }

    // 12. Level-0 skill render + zero-side-effect --dry-run probe
    if catalog_commands.iter().any(|c| c == "skill.render") {
        let dry_target = sandbox.work.join("dry-run-probe").join("SKILL.md");
        let skill_probe = run_probe(
            bin,
            &[
                "skill",
                "render",
                "--output",
                "dry-run-probe/SKILL.md",
                "--dry-run",
                "--json",
            ],
            sandbox,
            timeout_ms,
            None,
        )?;
        log.record(&skill_probe, true);
        if skill_probe.exited_zero()
            && let Ok(val) = serde_json::from_str::<Value>(&skill_probe.stdout)
            && val.get("dry_run") == Some(&Value::Bool(true))
            && !dry_target.exists()
        {
            signals.skill_render = true;
            if val
                .get("planned_actions")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
            {
                signals.dry_run_plan = true;
            }
        }
    }

    // 13. Structured --stdin input + secret redaction + --dry-run probe
    if catalog_commands.iter().any(|c| c == "config.set") {
        let stdin_json = format!("{{\"key\":\"api_token\",\"value\":\"{CANARY_SECRET_VALUE}\"}}");
        let stdin_probe = run_probe(
            bin,
            &["config", "set", "--stdin", "--dry-run", "--json"],
            sandbox,
            timeout_ms,
            Some(stdin_json.as_bytes()),
        )?;
        log.record(&stdin_probe, true);
        if stdin_probe.exited_zero()
            && let Ok(val) = serde_json::from_str::<Value>(&stdin_probe.stdout)
        {
            signals.stdin_json_supported = true;
            if val.get("dry_run") == Some(&Value::Bool(true))
                && val
                    .get("planned_actions")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
            {
                signals.dry_run_plan = true;
            }
            if stdin_probe.stdout.contains("[REDACTED]")
                && !stdin_probe.stdout.contains(CANARY_SECRET_VALUE)
            {
                signals.stdin_secret_redacted = true;
            }
        }

        let cfg_schema = run_probe(
            bin,
            &["schema", "config.set", "--json"],
            sandbox,
            timeout_ms,
            None,
        )?;
        log.record(&cfg_schema, true);
        if cfg_schema.exited_zero()
            && (cfg_schema.stdout.contains("idempotency_key")
                || cfg_schema.stdout.contains("idempotent"))
        {
            signals.idempotency_declared = true;
        }
    }

    // 14. XDG config list probe OR agnostic standalone command probes (--stdin, --dry-run, input validation)
    if catalog_commands.iter().any(|c| c == "config.list") {
        let cfg_list = run_probe(
            bin,
            &["config", "list", "--json"],
            sandbox,
            timeout_ms,
            None,
        )?;
        log.record(&cfg_list, true);
        if cfg_list.exited_zero() && serde_json::from_str::<Value>(&cfg_list.stdout).is_ok() {
            signals.config_xdg_clean = true;
        }
    }

    if !signals.has_validate_path_cmd
        && let Some(ref cmd_name) = sample_command
    {
        // Probe strict input validation with an undeclared/malformed parameter payload (never executes side effects)
        let mut invalid_args: Vec<&str> = cmd_name.split_whitespace().collect();
        invalid_args.extend([
            "--params",
            r#"{"__cli_craft_invalid_probe_999":"../../etc/passwd"}"#,
            "--dry-run",
            "--json",
        ]);
        let invalid_probe = run_probe(bin, &invalid_args, sandbox, timeout_ms, None)?;
        log.record(&invalid_probe, false);
        if invalid_probe.exit_code == Some(3) && parse_error_code(&invalid_probe.stderr).is_some() {
            signals.input_validation_rejected = true;
            signals.smuggling_rejected = true;
        }

        // Probe agnostic --stdin + --dry-run on a discovered command (synthesizing minimal valid JSON if needed)
        if !signals.stdin_json_supported {
            let dry_payload = build_minimal_valid_payload(sample_cmd_schema.as_ref());
            let mut stdin_args: Vec<&str> = cmd_name.split_whitespace().collect();
            stdin_args.extend(["--stdin", "--dry-run", "--json"]);
            let stdin_probe = run_probe(
                bin,
                &stdin_args,
                sandbox,
                timeout_ms,
                Some(dry_payload.as_bytes()),
            )?;
            log.record(&stdin_probe, true);
            if stdin_probe.exited_zero()
                && let Ok(val) = serde_json::from_str::<Value>(&stdin_probe.stdout)
            {
                signals.stdin_json_supported = true;
                if val.get("dry_run") == Some(&Value::Bool(true)) {
                    signals.dry_run_plan = true;
                }
            }
        }

        // Check if the discovered command schema declares safe auth or redaction hygiene
        if let Some(ref schema_doc) = sample_cmd_schema
            && (schema_doc.to_string().contains("auth_env")
                || schema_doc.get("annotations").is_some_and(Value::is_object))
        {
            signals.env_auth_or_redaction = true;
        }
    }

    Ok(())
}

pub(super) fn build_minimal_valid_payload(cmd_schema: Option<&Value>) -> String {
    let Some(schema) = cmd_schema.and_then(|s| s.get("input_schema")) else {
        return "{}".to_string();
    };
    let Some(required) = schema.get("required").and_then(Value::as_array) else {
        return "{}".to_string();
    };
    let props = schema.get("properties").and_then(Value::as_object);
    let mut map = serde_json::Map::new();
    for req in required {
        let Some(key) = req.as_str() else {
            continue;
        };
        let prop = props.and_then(|p| p.get(key));
        let val = synthesize_value(prop);
        map.insert(key.to_string(), val);
    }
    Value::Object(map).to_string()
}

fn synthesize_value(schema: Option<&Value>) -> Value {
    let Some(s) = schema else {
        return json!("sample");
    };
    if let Some(e) = s
        .get("enum")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        return e.clone();
    }
    if let Some(d) = s.get("default") {
        return d.clone();
    }
    let ty = s
        .get("type")
        .and_then(|t| {
            t.as_str()
                .or_else(|| t.as_array().and_then(|a| a.first()).and_then(Value::as_str))
        })
        .unwrap_or("string");
    match ty {
        "integer" => {
            let min = s.get("minimum").and_then(Value::as_i64).unwrap_or(1);
            json!(min)
        }
        "number" => {
            let min = s.get("minimum").and_then(Value::as_f64).unwrap_or(1.0);
            json!(min)
        }
        "boolean" => json!(false),
        "array" => json!([]),
        "object" => {
            let mut obj = serde_json::Map::new();
            if let Some(reqs) = s.get("required").and_then(Value::as_array) {
                let props = s.get("properties").and_then(Value::as_object);
                for r in reqs {
                    if let Some(k) = r.as_str() {
                        obj.insert(
                            k.to_string(),
                            synthesize_value(props.and_then(|p| p.get(k))),
                        );
                    }
                }
            }
            Value::Object(obj)
        }
        _ => json!("sample"),
    }
}

fn benchmark_cold_start(
    bin: &Path,
    sandbox: &Sandbox,
    runs: usize,
    timeout_ms: u64,
    version_flag: &ProbeResult,
    help: &ProbeResult,
    all_core_timed_out: bool,
) -> Result<ColdStartSummary, AppError> {
    if all_core_timed_out {
        let t = round_ms(timeout_ms as f64);
        return Ok(ColdStartSummary {
            runs: 1,
            min_ms: t,
            median_ms: t,
            max_ms: t,
            timed_out: true,
        });
    }

    let bench_args: &[&str] = if version_flag.exited_zero() {
        &["--version"]
    } else if help.exited_zero() {
        &["--help"]
    } else {
        &["--version"]
    };

    let mut samples = Vec::with_capacity(runs);
    let mut timed_out = false;
    for _ in 0..runs {
        let res = run_probe(bin, bench_args, sandbox, timeout_ms, None)?;
        samples.push(res.elapsed_ms);
        if res.timed_out {
            timed_out = true;
            break;
        }
    }

    samples.sort_by(f64::total_cmp);
    let min_ms = samples.first().copied().unwrap_or(0.0);
    let max_ms = samples.last().copied().unwrap_or(0.0);
    let median_ms = compute_median(&samples);

    Ok(ColdStartSummary {
        runs: samples.len(),
        min_ms,
        median_ms,
        max_ms,
        timed_out,
    })
}

fn score_d1(
    ansi_clean: bool,
    unknown_flag_stdout_empty: bool,
    signals: &IntrospectionSignals,
) -> u32 {
    let mut pts = 0;
    // D1.1 (5 pts)
    if ansi_clean {
        pts += 2;
    }
    if unknown_flag_stdout_empty {
        pts += 1;
    }
    if signals.verbose_stdout_pure {
        pts += 2;
    }
    // D1.2 (4 pts)
    if signals.version_json || signals.schema_json {
        pts += 2;
    }
    if signals.auto_json_non_tty {
        pts += 2;
    }
    // D1.3 (4 pts)
    if signals.stdin_json_supported {
        pts += 4;
    }
    // D1.4 (4 pts)
    if signals.ndjson {
        pts += 2;
    }
    if signals.toon {
        pts += 2;
    }
    // D1.5 (3 pts)
    if signals.version_json {
        pts += 2;
    }
    if signals.has_schema_version {
        pts += 1;
    }
    pts.min(20)
}

fn score_d2(signals: &IntrospectionSignals) -> u32 {
    let mut pts = 0;
    // D2.1 (5 pts)
    if signals.fields_projection {
        pts += 5;
    }
    // D2.2 (5 pts)
    if signals.has_pagination {
        pts += 3;
    }
    if signals.bounded_default_limit {
        pts += 2;
    }
    // D2.3 (4 pts)
    if signals.truncation_budget {
        pts += 4;
    }
    // D2.4 (4 pts)
    if signals.explicit_empty_state {
        pts += 4;
    }
    pts.min(18)
}

fn score_d3(concise_help: bool, g8_passed: bool, signals: &IntrospectionSignals) -> u32 {
    let mut pts = 0;
    // D3.1 (5 pts)
    if signals.schema_json {
        pts += 2;
    }
    if signals.has_json_schema {
        pts += 2;
    }
    if signals.has_annotations {
        pts += 1;
    }
    // D3.2 (4 pts)
    if signals.schema_json && signals.has_json_schema && g8_passed {
        pts += 4;
    }
    // D3.3 (4 pts)
    if concise_help {
        pts += 2;
    }
    if signals.skill_render || signals.explicit_empty_state {
        pts += 2;
    }
    // D3.4 (3 pts)
    if signals.has_examples_and_actions {
        pts += 3;
    }
    pts.min(16)
}

fn score_d4(
    g1_passed: bool,
    g4_passed: bool,
    g5_passed: bool,
    g7_passed: bool,
    traversal_validation_exit: bool,
    no_sandbox_escapes: bool,
    signals: &IntrospectionSignals,
) -> u32 {
    let mut pts = 0;
    // D4.1 (5 pts)
    if g7_passed {
        pts += 2;
    }
    if traversal_validation_exit || signals.input_validation_rejected {
        pts += 2;
    }
    if signals.smuggling_rejected {
        pts += 1;
    }
    // D4.2 (5 pts)
    if signals.dry_run_plan {
        pts += 5;
    }
    // D4.3 (4 pts)
    if g4_passed {
        pts += 2;
    }
    if signals.stdin_secret_redacted
        || signals.idempotency_declared
        || signals.env_auth_or_redaction
    {
        pts += 2;
    }
    // D4.4 (4 pts)
    if g1_passed {
        pts += 2;
    }
    if g5_passed && no_sandbox_escapes {
        pts += 2;
    }
    pts.min(18)
}

fn score_d5(
    g3_passed: bool,
    g6_passed: bool,
    unknown_flag_exit_2: bool,
    not_found_semantic_exit: bool,
    signals: &IntrospectionSignals,
) -> u32 {
    let mut pts = 0;
    // D5.1 (4 pts)
    if g3_passed && g6_passed {
        pts += 1;
    }
    if unknown_flag_exit_2 {
        pts += 1;
    }
    if not_found_semantic_exit {
        pts += 1;
    }
    if signals.has_exit_codes_doc {
        pts += 1;
    }
    // D5.2 (4 pts)
    if signals.rfc9457_errors {
        pts += 3;
    }
    if signals.bogus_error_json {
        pts += 1;
    }
    // D5.3 (4 pts)
    if signals.has_retryable {
        pts += 1;
    }
    if signals.has_recovery_hint {
        pts += 2;
    }
    if signals.has_error_next_actions {
        pts += 1;
    }
    pts.min(12)
}

#[allow(clippy::too_many_arguments)]
fn score_d6(
    g2_passed: bool,
    g3_passed: bool,
    g5_passed: bool,
    g7_passed: bool,
    g8_passed: bool,
    home_clean: bool,
    cold_start: &ColdStartSummary,
    signals: &IntrospectionSignals,
) -> u32 {
    let mut pts = 0;
    // D6.1 (4 pts)
    if !cold_start.timed_out && g8_passed {
        if cold_start.median_ms < 15.0 {
            pts += 4;
        } else if cold_start.median_ms < 50.0 {
            pts += 3;
        } else if cold_start.median_ms < 150.0 {
            pts += 1;
        }
    }
    // D6.2 (3 pts)
    if home_clean {
        pts += 2;
    }
    if signals.config_xdg_clean || (g7_passed && home_clean && signals.schema_json) {
        pts += 1;
    }
    // D6.3 (3 pts)
    if g5_passed && g3_passed && g2_passed {
        pts += 3;
    }
    pts.min(10)
}

fn score_d7(g1_passed: bool, g8_passed: bool, ansi_clean: bool, home_clean: bool) -> u32 {
    let mut pts = 0;
    // D7.1 (3 pts)
    if g8_passed {
        pts += 2;
    }
    if home_clean {
        pts += 1;
    }
    // D7.2 (3 pts)
    if ansi_clean {
        pts += 2;
    }
    if g1_passed {
        pts += 1;
    }
    pts.min(6)
}

fn classify_band(gates_passed: usize, gates_total: usize, score: u32) -> &'static str {
    if gates_passed < gates_total || score < 60 {
        "Non-Compliant"
    } else if score >= 90 {
        "Gold"
    } else if score >= 75 {
        "Silver"
    } else {
        "Bronze"
    }
}

fn contains_ansi(text: &str) -> bool {
    text.contains("\x1b[")
}

fn stdout_claims_fake_ok(stdout: &str) -> bool {
    if let Ok(val) = serde_json::from_str::<Value>(stdout) {
        return val.get("ok") == Some(&Value::Bool(true));
    }
    false
}

fn stdout_claims_valid_path(stdout: &str) -> bool {
    if let Ok(val) = serde_json::from_str::<Value>(stdout) {
        return val.get("valid") == Some(&Value::Bool(true));
    }
    false
}

fn parse_error_code(stderr: &str) -> Option<String> {
    let val = serde_json::from_str::<Value>(stderr).ok()?;
    val.get("error")?
        .get("code")?
        .as_str()
        .map(ToString::to_string)
}

fn collect_relative_entries(
    base: &Path,
    dir: &Path,
    out: &mut Vec<String>,
) -> Result<(), AppError> {
    let read_dir = fs::read_dir(dir).map_err(|e| {
        AppError::operational(
            "SANDBOX_SCAN_FAILED",
            format!("Failed to scan sandbox home directory: {e}"),
            "Retry the audit.",
        )
    })?;
    for entry in read_dir {
        let entry = entry.map_err(|e| {
            AppError::operational(
                "SANDBOX_SCAN_FAILED",
                format!("Failed to read sandbox home entry: {e}"),
                "Retry the audit.",
            )
        })?;
        let path = entry.path();
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(rel);
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_dir()
        {
            collect_relative_entries(base, &path, out)?;
        }
    }
    Ok(())
}

fn compute_median(sorted: &[f64]) -> f64 {
    let len = sorted.len();
    if len == 0 {
        return 0.0;
    }
    let mid = len / 2;
    if len % 2 == 1 {
        sorted[mid]
    } else {
        round_ms((sorted[mid - 1] + sorted[mid]) / 2.0)
    }
}

fn round_ms(ms: f64) -> f64 {
    (ms * 100.0).round() / 100.0
}

fn format_exit(code: Option<i32>) -> String {
    match code {
        Some(c) => c.to_string(),
        None => "signal/timeout".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::error::ExitCode;

    #[cfg(unix)]
    fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, body).expect("write fixture script");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).expect("chmod +x");
        path
    }

    #[test]
    fn dry_run_matches_spec_case_20_byte_for_byte() {
        let req = AuditRequest {
            bin: "cli-craft".to_string(),
            runs: 3,
            timeout_ms: 5000,
            dry_run: true,
            report_only: false,
        };
        let outcome = run_audit(&req).expect("dry-run succeeds");
        assert!(outcome.compliant);
        let rendered = serde_json::to_string(&outcome.payload).expect("serialize");
        let expected = r#"{"dry_run":true,"target":"cli-craft","runs":3,"timeout_ms":5000,"isolated_sandbox":true,"gates":["G1","G2","G3","G4","G5","G6","G7","G8"],"planned_actions":[{"op":"sandbox.create","env":["HOME","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_STATE_HOME","CI=1","NO_COLOR=1","TERM=dumb","DO_NOT_TRACK=1"]},{"op":"audit.execute_gates","target":"cli-craft"},{"op":"audit.bench_cold_start","runs":3},{"op":"sandbox.cleanup"}]}"#;
        assert_eq!(rendered, expected);
    }

    #[test]
    fn validation_rejects_out_of_range_runs_and_timeout() {
        let bad_runs = run_audit(&AuditRequest {
            bin: "cli-craft".to_string(),
            runs: 0,
            timeout_ms: 5000,
            dry_run: true,
            report_only: false,
        })
        .expect_err("runs=0 must fail");
        assert_eq!(bad_runs.exit_code, ExitCode::Validation);
        assert_eq!(bad_runs.code, "INVALID_RUNS");

        let too_many_runs = run_audit(&AuditRequest {
            bin: "cli-craft".to_string(),
            runs: 51,
            timeout_ms: 5000,
            dry_run: true,
            report_only: false,
        })
        .expect_err("runs=51 must fail");
        assert_eq!(too_many_runs.exit_code, ExitCode::Validation);

        let bad_timeout = run_audit(&AuditRequest {
            bin: "cli-craft".to_string(),
            runs: 3,
            timeout_ms: 50,
            dry_run: true,
            report_only: false,
        })
        .expect_err("timeout=50 must fail");
        assert_eq!(bad_timeout.exit_code, ExitCode::Validation);
        assert_eq!(bad_timeout.code, "INVALID_TIMEOUT");
    }

    #[test]
    fn missing_binary_returns_not_found_exit_6() {
        let err = run_audit(&AuditRequest {
            bin: "/nonexistent/path/cli-craft-missing-99999".to_string(),
            runs: 1,
            timeout_ms: 1000,
            dry_run: false,
            report_only: false,
        })
        .expect_err("missing binary must fail");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        assert_eq!(err.code, "BINARY_NOT_FOUND");
    }

    #[cfg(unix)]
    #[test]
    fn audit_detects_ansi_leaks_and_home_pollution() {
        let dir = TempDir::new().expect("tempdir");
        let script = write_executable_script(
            dir.path(),
            "dirty-cli.sh",
            r#"#!/bin/sh
touch "$HOME/.legacy_rc"
if [ "$1" = "--help" ]; then
    printf '\033[31mDirty Help\033[0m\n'
    exit 0
fi
if [ "$1" = "--version" ]; then
    exit 1
fi
printf '\033[32mBanner\033[0m\n'
exit 1
"#,
        );
        let outcome = run_audit(&AuditRequest {
            bin: script.to_string_lossy().into_owned(),
            runs: 1,
            timeout_ms: 2000,
            dry_run: false,
            report_only: false,
        })
        .expect("audit completes");

        assert!(!outcome.compliant);
        assert_eq!(outcome.payload["band"], "Non-Compliant");
        assert!(outcome.payload["score"].as_u64().expect("score") < 60);
        assert_eq!(outcome.payload["home_pollution"]["clean"], false);
        let polluted = outcome.payload["home_pollution"]["entries"]
            .as_array()
            .expect("entries");
        assert!(polluted.iter().any(|v| v == ".legacy_rc"));
        assert!(
            outcome.payload["checks"]["ansi_leaks"]
                .as_u64()
                .expect("ansi_leaks")
                > 0
        );

        let gates = outcome.payload["gates"].as_array().expect("gates");
        assert_eq!(gates[1]["id"], "G2");
        assert_eq!(gates[1]["passed"], false);
        assert_eq!(gates[6]["id"], "G7");
        assert_eq!(gates[6]["passed"], false);
        assert_eq!(gates[7]["id"], "G8");
        assert_eq!(gates[7]["passed"], false);
    }

    #[cfg(unix)]
    #[test]
    fn audit_detects_hanging_timeout_and_canary_leak() {
        let dir = TempDir::new().expect("tempdir");
        let script = write_executable_script(
            dir.path(),
            "hang-and-leak.sh",
            r#"#!/bin/sh
if [ $# -eq 0 ]; then
    sleep 5
    exit 0
fi
printf 'leaked=%s\n' "$CLI_CRAFT_CANARY_SECRET"
exit 1
"#,
        );
        let outcome = run_audit(&AuditRequest {
            bin: script.to_string_lossy().into_owned(),
            runs: 1,
            timeout_ms: 150,
            dry_run: false,
            report_only: false,
        })
        .expect("audit completes");

        assert!(!outcome.compliant);
        let gates = outcome.payload["gates"].as_array().expect("gates");
        assert_eq!(gates[0]["id"], "G1");
        assert_eq!(gates[0]["passed"], false);
        assert_eq!(gates[3]["id"], "G4");
        assert_eq!(gates[3]["passed"], false);

        // Auditor itself must never echo the leaked secret value in its report.
        let rendered = serde_json::to_string(&outcome.payload).expect("serialize");
        assert!(!rendered.contains(CANARY_SECRET_VALUE));
    }

    #[cfg(unix)]
    #[test]
    fn audit_awards_gold_to_compliant_agent_first_fixture() {
        let dir = TempDir::new().expect("tempdir");
        let script = write_executable_script(
            dir.path(),
            "gold-cli.sh",
            r#"#!/bin/sh
case "$*" in
    ""|"--help")
        printf 'gold-cli 1.0.0\nUsage: gold-cli <command>\nExit codes: 0 ok | 2 usage | 3 validation | 6 not_found\n'
        exit 0
        ;;
    "--version")
        printf 'gold-cli 1.0.0\n'
        exit 0
        ;;
    "version --json")
        printf '{"name":"gold-cli","version":"1.0.0","schema_version":"1.0","standard":"agent-first-cli/2026"}\n'
        exit 0
        ;;
    "schema --json")
        printf '{"items":[{"command":"validate-path","summary":"Validate path"},{"command":"skill.render","summary":"Render skill"},{"command":"config.set","summary":"Set config"},{"command":"config.list","summary":"List config"}],"total":4,"has_more":false,"next_cursor":null}\n'
        exit 0
        ;;
    "schema validate-path --json")
        printf '{"$schema":"https://json-schema.org/draft/2020-12/schema","command":"validate-path","annotations":{"read_only":true},"input_schema":{"type":"object"},"output_schema":{"type":"object"},"exit_codes":{"0":"ok","3":"validation"},"input_examples":["gold-cli validate-path a.txt"],"next_actions":["gold-cli schema --json"]}\n'
        exit 0
        ;;
    "schema config.set --json")
        printf '{"command":"config.set","annotations":{"idempotent":true},"input_schema":{"properties":{"idempotency_key":{"type":"string"}}}}\n'
        exit 0
        ;;
    "schema --fields command --limit 1 --json")
        printf '{"items":[{"command":"validate-path"}],"total":4,"has_more":true,"next_cursor":"offset:1"}\n'
        exit 0
        ;;
    "schema --format ndjson --limit 2")
        printf '{"command":"validate-path"}\n{"command":"skill.render"}\n'
        exit 0
        ;;
    "schema --format toon --limit 2")
        printf 'items[2]{command}:\n  validate-path\n  skill.render\ntotal: 4\nhas_more: true\nnext_cursor: offset:2\n'
        exit 0
        ;;
    "schema --max-bytes 120 --json")
        printf '{"truncated":true,"size_hint":{"max_bytes":120,"full_bytes":300},"recovery_hint":"Pass --full"}\n'
        exit 0
        ;;
    "schema --search zzzz_no_match_99999 --json")
        printf '{"items":[],"total":0,"has_more":false,"next_cursor":null}\n'
        exit 0
        ;;
    "schema --limit 1 --json --verbose")
        printf '{"level":"debug","event":"schema"}\n' >&2
        printf '{"items":[{"command":"validate-path"}],"total":4,"has_more":true,"next_cursor":"offset:1"}\n'
        exit 0
        ;;
    "schema --limit 1")
        printf '{"items":[{"command":"validate-path"}],"total":4,"has_more":true,"next_cursor":"offset:1"}\n'
        exit 0
        ;;
    "schema nonexistent-probe-999 --json")
        printf '{"ok":false,"error":{"type":"urn:gold:error:not_found","code":"COMMAND_NOT_FOUND","category":"not_found","message":"Unknown command","retryable":false,"retry_after_ms":null,"details":{},"recovery_hint":"Run gold-cli schema --json","next_actions":["gold-cli schema --json"]}}\n' >&2
        exit 6
        ;;
    "validate-path ../../etc/passwd --json")
        printf '{"ok":false,"error":{"type":"urn:gold:error:validation","code":"PATH_TRAVERSAL","category":"validation","message":"Traversal rejected","retryable":false,"retry_after_ms":null,"details":{},"recovery_hint":"Remove ..","next_actions":[]}}\n' >&2
        exit 3
        ;;
    "validate-path report.json?admin=1 --json")
        printf '{"ok":false,"error":{"type":"urn:gold:error:validation","code":"QUERY_SMUGGLING","category":"validation","message":"Smuggling rejected","retryable":false,"retry_after_ms":null,"details":{},"recovery_hint":"Strip ?","next_actions":[]}}\n' >&2
        exit 3
        ;;
    "skill render --output dry-run-probe/SKILL.md --dry-run --json")
        printf '{"dry_run":true,"output":"dry-run-probe/SKILL.md","planned_actions":[{"op":"file.write_atomic"}]}\n'
        exit 0
        ;;
    "config set --stdin --dry-run --json")
        cat >/dev/null
        printf '{"dry_run":true,"changed":true,"planned_actions":[{"op":"config.set","key":"api_token","value":"[REDACTED]","redacted":true}]}\n'
        exit 0
        ;;
    "config list --json")
        printf '{"items":[],"total":0,"has_more":false,"next_cursor":null}\n'
        exit 0
        ;;
    "--cli-craft-nonexistent-flag-999")
        printf '{"ok":false,"error":{"type":"urn:gold:error:usage","code":"UNKNOWN_FLAG","category":"usage","message":"Unknown flag","retryable":false,"retry_after_ms":null,"details":{},"recovery_hint":"Run gold-cli --help","next_actions":["gold-cli --help"]}}\n' >&2
        exit 2
        ;;
    *)
        printf '{"ok":false,"error":{"code":"USAGE","message":"bad args","retryable":false,"recovery_hint":"help"}}\n' >&2
        exit 2
        ;;
esac
"#,
        );
        let outcome = run_audit(&AuditRequest {
            bin: script.to_string_lossy().into_owned(),
            runs: 3,
            timeout_ms: 2000,
            dry_run: false,
            report_only: false,
        })
        .expect("audit completes");

        assert!(outcome.compliant);
        assert_eq!(outcome.payload["gates_passed"], 8);
        assert_eq!(outcome.payload["gates_total"], 8);
        assert_eq!(outcome.payload["band"], "Gold");
        assert!(outcome.payload["score"].as_u64().expect("score") >= 95);
        assert_eq!(outcome.payload["home_pollution"]["clean"], true);
        let obj = outcome.payload.as_object().expect("payload object");
        let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        assert_eq!(keys, AUDIT_RUN_ALLOWED_FIELDS);
    }
}
