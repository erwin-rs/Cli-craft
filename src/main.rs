#![forbid(unsafe_code)]

use std::env;
use std::io::{self, Read};
use std::path::Path;
use std::process;

use clap::{Args, Parser, Subcommand};
use serde_json::json;

use cli_forge::audit::rules::{ALLOWED_RULE_FIELDS, RuleKind, list_rules};
use cli_forge::audit::runner::{AUDIT_RUN_ALLOWED_FIELDS, AuditRequest, run_audit};
use cli_forge::config::{CONFIG_LIST_ALLOWED_FIELDS, cmd_get, cmd_list, cmd_path, cmd_set};
use cli_forge::core::error::{AppError, ExitCode, from_clap_error};
use cli_forge::core::output::{
    OutputFormat, OutputOptions, diag, parse_fields, render_paginated_list, render_value,
    resolve_format,
};
use cli_forge::core::security::validate_safe_path;
use cli_forge::introspect::registry::{
    SCHEMA_LIST_ALLOWED_FIELDS, find_command_spec, list_command_summaries,
};
use cli_forge::introspect::skill::render_skill;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const BARE_HELP: &str = "\
cli-forge 0.1.0 — Agent-First CLI Runtime, Introspection & Conformance Auditor

Usage: cli-forge [OPTIONS] <COMMAND>

Examples:
  cli-forge schema --json
  cli-forge audit list-rules --kind gate --fields id,code --json
  cli-forge audit run --bin ./my-cli --json

Commands:
  version        Show version and contract metadata
  schema         Inspect JSON Schema Draft 2020-12 descriptors (Level 2)
  skill          Render Level-0 SKILL.md from compiled registry
  config         Manage XDG v0.8 config with atomic writes and secret redaction
  validate-path  Validate paths against traversal, control chars, and smuggling
  audit          List 2026 conformance rules or audit any CLI binary in a sandbox

Exit codes: 0 ok | 1 op | 2 usage | 3 validation/fail | 4 auth | 5 transient | 6 not_found | 130 sigint
Run 'cli-forge <command> --help' or 'cli-forge schema <command>' for details.";

#[derive(Debug, Parser)]
#[command(
    name = "cli-forge",
    version = VERSION,
    about = "Agent-First CLI Runtime, Introspection & Conformance Auditor",
    disable_version_flag = true
)]
struct Cli {
    #[command(flatten)]
    global: GlobalFlags,

    /// Print version (plain by default, or structured JSON with --json)
    #[arg(short = 'V', long = "version", global = true)]
    version_flag: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Args, Clone)]
struct GlobalFlags {
    /// Force compact machine-readable JSON output on stdout
    #[arg(long = "json", global = true)]
    json: bool,

    /// Explicit output encoding (json, ndjson, toon, plain)
    #[arg(long = "format", value_enum, global = true)]
    format: Option<OutputFormat>,

    /// Comma-separated field projection mask
    #[arg(long = "fields", global = true)]
    fields: Option<String>,

    /// Maximum items per page for list commands (1..=200)
    #[arg(long = "limit", default_value_t = 25, global = true)]
    limit: usize,

    /// Opaque pagination cursor (offset:<N>)
    #[arg(long = "cursor", global = true)]
    cursor: Option<String>,

    /// Deterministic payload byte budget with size_hint truncation
    #[arg(long = "max-bytes", global = true)]
    max_bytes: Option<usize>,

    /// Bypass --max-bytes truncation budget
    #[arg(long = "full", global = true)]
    full: bool,

    /// Never mutate disk or external state; emit structured JSON plan
    #[arg(long = "dry-run", global = true)]
    dry_run: bool,

    /// Deduplicate mutating commands via XDG state ledger
    #[arg(long = "idempotency-key", global = true)]
    idempotency_key: Option<String>,

    /// Strictly forbid any interactive prompt (auto-enabled in non-TTY / CI=1)
    #[arg(long = "no-input", global = true)]
    no_input: bool,

    /// Suppress non-essential stderr diagnostics
    #[arg(short = 'q', long = "quiet", global = true)]
    quiet: bool,

    /// Emit structured diagnostics strictly to stderr
    #[arg(short = 'v', long = "verbose", global = true)]
    verbose: bool,

    /// Emit JSON Schema Draft 2020-12 descriptor for this command
    #[arg(long = "describe", global = true)]
    describe: bool,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Show version and contract metadata
    Version,

    /// Inspect JSON Schema Draft 2020-12 descriptors (Level 2)
    Schema {
        /// Optional command path (e.g. validate-path or audit.run)
        command: Option<String>,

        /// Filter command list by substring
        #[arg(long = "search")]
        search: Option<String>,
    },

    /// Render Level-0 SKILL.md from compiled registry
    Skill {
        #[command(subcommand)]
        action: SkillCommands,
    },

    /// Manage XDG v0.8 config with atomic writes and secret redaction
    Config {
        #[command(subcommand)]
        action: ConfigCommands,
    },

    /// Validate paths against traversal, control chars, and smuggling
    ValidatePath {
        /// Path to validate
        path: String,

        /// Workspace boundary directory (default: current directory)
        #[arg(long = "root", default_value = ".")]
        root: String,
    },

    /// List 2026 conformance rules or audit any CLI binary in a sandbox
    Audit {
        #[command(subcommand)]
        action: AuditCommands,
    },
}

#[derive(Debug, Subcommand)]
enum SkillCommands {
    /// Render compact SKILL.md directly from runtime command descriptors
    Render {
        /// Optional output path (validated with SafePath, written atomically)
        #[arg(long = "output", short = 'o')]
        output: Option<String>,

        /// Approximate token budget (default: 1500)
        #[arg(long = "max-tokens", default_value_t = 1500)]
        max_tokens: usize,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigCommands {
    /// Show resolved XDG Base Directory v0.8 paths
    Path,

    /// List stored configuration entries with automatic secret redaction
    List {
        /// Filter keys by substring
        #[arg(long = "search")]
        search: Option<String>,
    },

    /// Retrieve a single configuration entry (redacted if secret)
    Get {
        /// Configuration key name
        key: String,
    },

    /// Set a configuration entry via flags and/or raw JSON payload
    Set {
        /// Configuration key name
        #[arg(long = "key")]
        key: Option<String>,

        /// Configuration value
        #[arg(long = "value")]
        value: Option<String>,

        /// Read JSON object payload {"key": "...", "value": "..."} from stdin
        #[arg(long = "stdin")]
        stdin: bool,

        /// Inline JSON object payload {"key": "...", "value": "..."}
        #[arg(long = "json-input")]
        json_input: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum AuditCommands {
    /// List the 33 normative 2026 Agent-First Standard gates and rubric criteria
    ListRules {
        /// Filter by kind (all, gate, criterion)
        #[arg(long = "kind", value_enum, default_value_t = RuleKind::All)]
        kind: RuleKind,

        /// Substring filter across id, code, title, and dimension
        #[arg(long = "search")]
        search: Option<String>,
    },

    /// Run isolated black-box G1-G8 conformance probes against any CLI binary
    Run {
        /// Target binary path or executable name on PATH
        #[arg(long = "bin")]
        bin: String,

        /// Number of cold-start benchmark iterations (1..=50)
        #[arg(long = "runs", default_value_t = 5)]
        runs: usize,

        /// Per-probe wall-clock timeout in milliseconds (100..=60000)
        #[arg(long = "timeout-ms", default_value_t = 5000)]
        timeout_ms: u64,

        /// Always exit 0 on completed audit report even if target is non-compliant
        #[arg(long = "report-only")]
        report_only: bool,
    },
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();

    let cli = match Cli::try_parse_from(&raw_args) {
        Ok(c) => c,
        Err(err) => {
            use clap::error::ErrorKind;
            match err.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    print!("{err}");
                    process::exit(ExitCode::Ok.as_i32());
                }
                _ => {
                    let force_json = raw_args.iter().any(|a| a == "--json");
                    let fmt = resolve_format(force_json, None);
                    let app_err = from_clap_error(&err, &raw_args);
                    emit_error(&app_err, fmt);
                    process::exit(app_err.exit_code.as_i32());
                }
            }
        }
    };

    let format = resolve_format(cli.global.json, cli.global.format);
    let opts = OutputOptions {
        format,
        fields: parse_fields(cli.global.fields.as_deref()),
        limit: cli.global.limit,
        cursor: cli.global.cursor.clone(),
        max_bytes: cli.global.max_bytes,
        full: cli.global.full,
        quiet: cli.global.quiet,
        verbose: cli.global.verbose,
    };

    if cli.version_flag {
        if cli.global.json || matches!(cli.global.format, Some(OutputFormat::Json)) {
            match render_value(&version_payload(), None, "cli-forge schema version", &opts) {
                Ok(out) => {
                    println!("{out}");
                    process::exit(ExitCode::Ok.as_i32());
                }
                Err(err) => {
                    emit_error(&err, format);
                    process::exit(err.exit_code.as_i32());
                }
            }
        }
        println!("cli-forge {VERSION}");
        process::exit(ExitCode::Ok.as_i32());
    }

    if cli.global.describe {
        let target = command_name_for_describe(cli.command.as_ref());
        let res = match target {
            Some(name) => find_command_spec(name)
                .and_then(|spec| render_value(&spec, None, "cli-forge schema --json", &opts)),
            None => {
                let items = list_command_summaries(None);
                render_paginated_list(
                    &items,
                    SCHEMA_LIST_ALLOWED_FIELDS,
                    "cli-forge schema --json",
                    &opts,
                )
            }
        };
        finish(res, ExitCode::Ok, format);
    }

    let Some(command) = cli.command else {
        println!("{BARE_HELP}");
        process::exit(ExitCode::Ok.as_i32());
    };

    match dispatch(command, &cli.global, &opts) {
        Ok((output, code)) => {
            if !output.is_empty() {
                println!("{output}");
            }
            process::exit(code.as_i32());
        }
        Err(err) => {
            emit_error(&err, format);
            process::exit(err.exit_code.as_i32());
        }
    }
}

fn dispatch(
    command: Commands,
    global: &GlobalFlags,
    opts: &OutputOptions,
) -> Result<(String, ExitCode), AppError> {
    match command {
        Commands::Version => {
            diag(opts, "dispatch", "version");
            let out = render_value(&version_payload(), None, "cli-forge schema version", opts)?;
            Ok((out, ExitCode::Ok))
        }
        Commands::Schema { command, search } => {
            diag(opts, "dispatch", "schema");
            if let Some(cmd) = command {
                let spec = find_command_spec(&cmd)?;
                let out = render_value(&spec, None, "cli-forge schema --json", opts)?;
                Ok((out, ExitCode::Ok))
            } else {
                let items = list_command_summaries(search.as_deref());
                let out = render_paginated_list(
                    &items,
                    SCHEMA_LIST_ALLOWED_FIELDS,
                    "cli-forge schema --json",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
        }
        Commands::Skill { action } => match action {
            SkillCommands::Render { output, max_tokens } => {
                diag(opts, "dispatch", "skill.render");
                let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
                let payload = render_skill(output.as_deref(), max_tokens, global.dry_run, &cwd)?;
                if output.is_none()
                    && opts.format == OutputFormat::Plain
                    && let Some(md) = payload.get("skill_markdown").and_then(|v| v.as_str())
                {
                    return Ok((md.to_string(), ExitCode::Ok));
                }
                let out = render_value(&payload, None, "cli-forge schema skill.render", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::Config { action } => match action {
            ConfigCommands::Path => {
                diag(opts, "dispatch", "config.path");
                let out = render_value(&cmd_path(), None, "cli-forge schema config.path", opts)?;
                Ok((out, ExitCode::Ok))
            }
            ConfigCommands::List { search } => {
                diag(opts, "dispatch", "config.list");
                let items = cmd_list(search.as_deref())?;
                let out = render_paginated_list(
                    &items,
                    CONFIG_LIST_ALLOWED_FIELDS,
                    "cli-forge schema config.list",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            ConfigCommands::Get { key } => {
                diag(opts, "dispatch", "config.get");
                let val = cmd_get(&key)?;
                let out = render_value(
                    &val,
                    Some(CONFIG_LIST_ALLOWED_FIELDS),
                    "cli-forge schema config.get",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            ConfigCommands::Set {
                key,
                value,
                stdin,
                json_input,
            } => {
                diag(opts, "dispatch", "config.set");
                let stdin_raw = if stdin {
                    let mut buf = String::new();
                    io::stdin().read_to_string(&mut buf).map_err(|e| {
                        AppError::operational(
                            "STDIN_READ_FAILED",
                            format!("Failed to read JSON payload from stdin: {e}"),
                            "Pipe valid UTF-8 JSON into stdin or use --key/--value flags.",
                        )
                    })?;
                    Some(buf)
                } else {
                    None
                };
                let payload = cmd_set(
                    key.as_deref(),
                    value.as_deref(),
                    stdin_raw.as_deref(),
                    json_input.as_deref(),
                    global.dry_run,
                    global.idempotency_key.as_deref(),
                )?;
                let out = render_value(&payload, None, "cli-forge schema config.set", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::ValidatePath { path, root } => {
            diag(opts, "dispatch", "validate-path");
            let validated = validate_safe_path(&path, Path::new(&root))?;
            let payload = serde_json::to_value(&validated).map_err(|e| {
                AppError::operational(
                    "SERIALIZATION_FAILED",
                    format!("Failed to serialize path validation result: {e}"),
                    "Retry the command.",
                )
            })?;
            let out = render_value(&payload, None, "cli-forge schema validate-path", opts)?;
            Ok((out, ExitCode::Ok))
        }
        Commands::Audit { action } => match action {
            AuditCommands::ListRules { kind, search } => {
                diag(opts, "dispatch", "audit.list-rules");
                let items = list_rules(kind, search.as_deref());
                let out = render_paginated_list(
                    &items,
                    ALLOWED_RULE_FIELDS,
                    "cli-forge schema audit.list-rules",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            AuditCommands::Run {
                bin,
                runs,
                timeout_ms,
                report_only,
            } => {
                diag(opts, "dispatch", "audit.run");
                let req = AuditRequest {
                    bin,
                    runs,
                    timeout_ms,
                    dry_run: global.dry_run,
                    report_only,
                };
                let outcome = run_audit(&req)?;
                let allowed = if global.dry_run {
                    None
                } else {
                    Some(AUDIT_RUN_ALLOWED_FIELDS)
                };
                let out = render_value(
                    &outcome.payload,
                    allowed,
                    "cli-forge schema audit.run",
                    opts,
                )?;
                let code = if outcome.compliant || report_only || global.dry_run {
                    ExitCode::Ok
                } else {
                    ExitCode::Validation
                };
                Ok((out, code))
            }
        },
    }
}

fn version_payload() -> serde_json::Value {
    json!({
        "name": "cli-forge",
        "version": VERSION,
        "schema_version": "1.0",
        "standard": "agent-first-cli/2026",
        "milestones": ["m1-core-introspect-audit"],
    })
}

fn command_name_for_describe(cmd: Option<&Commands>) -> Option<&'static str> {
    match cmd? {
        Commands::Version => Some("version"),
        Commands::Schema { .. } => Some("schema"),
        Commands::Skill {
            action: SkillCommands::Render { .. },
        } => Some("skill.render"),
        Commands::Config { action } => match action {
            ConfigCommands::Path => Some("config.path"),
            ConfigCommands::List { .. } => Some("config.list"),
            ConfigCommands::Get { .. } => Some("config.get"),
            ConfigCommands::Set { .. } => Some("config.set"),
        },
        Commands::ValidatePath { .. } => Some("validate-path"),
        Commands::Audit { action } => match action {
            AuditCommands::ListRules { .. } => Some("audit.list-rules"),
            AuditCommands::Run { .. } => Some("audit.run"),
        },
    }
}

fn emit_error(err: &AppError, format: OutputFormat) {
    match format {
        OutputFormat::Plain => eprintln!("{}", err.render_plain()),
        OutputFormat::Json | OutputFormat::Ndjson | OutputFormat::Toon => {
            eprintln!("{}", err.render_json());
        }
    }
}

fn finish(res: Result<String, AppError>, ok_code: ExitCode, format: OutputFormat) -> ! {
    match res {
        Ok(out) => {
            if !out.is_empty() {
                println!("{out}");
            }
            process::exit(ok_code.as_i32());
        }
        Err(err) => {
            emit_error(&err, format);
            process::exit(err.exit_code.as_i32());
        }
    }
}
