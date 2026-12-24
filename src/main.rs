#![forbid(unsafe_code)]

use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};

use cli_craft::app::{cmd_run as app_run, cmd_validate as app_validate};
use cli_craft::audit::rules::{ALLOWED_RULE_FIELDS, RuleKind, list_rules};
use cli_craft::audit::runner::{AUDIT_RUN_ALLOWED_FIELDS, AuditRequest, run_audit};
use cli_craft::config::{CONFIG_LIST_ALLOWED_FIELDS, cmd_get, cmd_list, cmd_path, cmd_set};
use cli_craft::core::error::{AppError, ExitCode, from_clap_error};
use cli_craft::core::output::{
    OutputFormat, OutputOptions, diag, parse_fields, render_paginated_list, render_value,
    resolve_format,
};
use cli_craft::core::security::validate_safe_path;
use cli_craft::env::{EnvScope, cmd_check as env_check};
use cli_craft::introspect::registry::{
    SCHEMA_LIST_ALLOWED_FIELDS, find_command_spec, list_command_summaries,
};
use cli_craft::introspect::skill::render_skill;
use cli_craft::matrix::{
    MATRIX_CAN_ALLOWED_FIELDS, cmd_can as matrix_can, cmd_preflight as matrix_preflight,
};
use cli_craft::mcp::{
    MCP_LIST_ALLOWED_FIELDS, MCP_TOOLS_ALLOWED_FIELDS, McpRegisterRequest, McpTransport,
    cmd_call as mcp_call, cmd_daemon_status, cmd_daemon_stop, cmd_list as mcp_list,
    cmd_register as mcp_register, cmd_tools as mcp_tools, serve_daemon_blocking,
};
use cli_craft::openapi::{
    OPENAPI_INSPECT_ALLOWED_FIELDS, OpenApiCallRequest, cmd_call as openapi_call,
    cmd_inspect as openapi_inspect,
};
use cli_craft::preview::{
    PreviewCaptureRequest, cmd_capture as preview_capture, cmd_inspect as preview_inspect,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const BARE_HELP: &str = "\
cli-craft 0.6.0 — Native-first CLI builder for APIs, apps, websites, binaries (with REA), and MCP

Usage: cli-craft [OPTIONS] <COMMAND>

Examples:
  cli-craft env check --json
  cli-craft research https://api.example.com --get /items --output study
  cli-craft research ./app --rea artifact --output study
  cli-craft generate --openapi api.json --name pets --install

Commands:
  env            Check zero-install native readiness and optional tool dependencies (REA, Rust, Node, Python)
  research       Observe live APIs and reverse-engineer apps/binaries with REA (https://github.com/morluto/rea)
  generate       Build, verify and install a standalone native CLI (zero-compiler pack by default, or Rust compile)
  version        Show version and contract metadata
  schema         Inspect JSON Schema Draft 2020-12 descriptors (Level 2)
  skill          Render Level-0 SKILL.md from compiled registry
  config         Manage OS-native config with atomic writes and secret redaction
  validate-path  Validate paths against traversal, control chars, and smuggling
  audit          List 2026 conformance rules or audit a CLI with a clean environment (no OS isolation)
  mcp            Discover and call MCP tools (persistent daemon on Unix, direct on Windows)
  openapi        Project OpenAPI 3.x specs into validated Agent-First commands
  app            Validate and run declarative local App Manifests (zero shell=True)
  preview        Publish and inspect preview-bundle/v1 visual checkpoints
  matrix         Route intents across providers and run environment preflight

Exit codes: 0 ok | 1 op | 2 usage | 3 validation/partial | 4 auth | 5 transient | 6 not_found | 130 sigint
Run 'cli-craft <command> --help' or 'cli-craft schema <command>' for details.";

#[derive(Debug, Parser)]
#[command(
    name = "cli-craft",
    version = VERSION,
    about = "Native-first CLI builder for APIs, apps, websites, binaries (with REA), and MCP",
    disable_version_flag = true
)]
struct Cli {
    #[command(flatten)]
    global: GlobalFlags,

    /// Print version (plain by default, or structured JSON with --json)
    #[arg(short = 'V', long = "version", global = true)]
    version_flag: bool,

    /// Internal hidden entrypoint for spawning a persistent MCP Unix socket daemon
    #[arg(long = "mcp-daemon-serve", hide = true)]
    mcp_daemon_serve: Option<String>,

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

    /// Never mutate disk, network, or external state; emit structured JSON plan
    #[arg(long = "dry-run", global = true)]
    dry_run: bool,

    /// Deduplicate config set and mcp register via XDG state ledger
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
    /// Inspect zero-install native readiness and optional external tools (REA, Rust, Node, Python)
    Env {
        #[command(subcommand)]
        action: EnvCommands,
    },
    /// Build an evidence-first research workspace (live APIs + REA reverse engineering)
    Research(Box<cli_craft::generate::Research>),
    /// Build, verify and install a standalone native CLI from an API, app, MCP, or repository
    Generate(Box<cli_craft::generate::Generate>),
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

    /// Discover and call MCP tools through a persistent session
    Mcp {
        #[command(subcommand)]
        action: McpCommands,
    },

    /// Project OpenAPI 3.x specs into validated Agent-First commands
    Openapi {
        #[command(subcommand)]
        action: OpenapiCommands,
    },

    /// Validate and run declarative local App Manifests (zero shell=True)
    App {
        #[command(subcommand)]
        action: AppCommands,
    },

    /// Publish and inspect preview-bundle/v1 visual checkpoints
    Preview {
        #[command(subcommand)]
        action: PreviewCommands,
    },

    /// Route intents across providers and run environment preflight
    Matrix {
        #[command(subcommand)]
        action: MatrixCommands,
    },
}

#[derive(Debug, Subcommand)]
enum EnvCommands {
    /// Report OS-native paths, zero-install runtime status, and install guidance for optional tools
    Check {
        /// Scope to inspect (all, pack, compile, rea, python, node, git)
        #[arg(long = "for", value_enum, default_value_t = EnvScope::All)]
        scope: EnvScope,

        /// Exit with MISSING_REQUIRED_DEPENDENCY (code 6) if a strictly required tool for --for is missing
        #[arg(long = "strict")]
        strict: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SkillCommands {
    /// Render compact SKILL.md directly from runtime command descriptors
    Render {
        /// Optional output path (validated with SafePath, written atomically)
        #[arg(long = "output", short = 'o')]
        output: Option<String>,

        /// Approximate token budget (default: 2400)
        #[arg(long = "max-tokens", default_value_t = 2400)]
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DaemonAction {
    Status,
    Stop,
}

#[derive(Debug, Subcommand)]
enum McpCommands {
    /// Register an MCP server profile under XDG config (never stores raw secrets)
    Register {
        #[arg(long = "name")]
        name: String,

        #[arg(long = "transport", value_enum)]
        transport: McpTransport,

        #[arg(long = "command")]
        command: Option<String>,

        /// Comma-separated argument list for stdio servers
        #[arg(long = "args", value_delimiter = ',', allow_hyphen_values = true)]
        args: Vec<String>,

        #[arg(long = "url")]
        url: Option<String>,

        /// Header-to-env mapping (e.g. Authorization=GITHUB_TOKEN)
        #[arg(long = "header-env")]
        header_env: Vec<String>,

        /// Persistent daemon idle timeout in seconds
        #[arg(long = "idle-secs", default_value_t = 300)]
        idle_secs: u64,
    },

    /// List registered MCP servers and daemon state
    List {
        #[arg(long = "search")]
        search: Option<String>,
    },

    /// Dynamically discover MCP tools via JSON-RPC 2.0 and cache schemas
    Tools {
        #[arg(long = "server")]
        server: String,

        #[arg(long = "refresh")]
        refresh: bool,

        #[arg(long = "search")]
        search: Option<String>,
    },

    /// Invoke an MCP tool via persistent 0700 Unix socket daemon or Streamable HTTP
    Call {
        #[arg(long = "server")]
        server: String,

        #[arg(long = "tool")]
        tool: String,

        /// JSON object arguments for the tool
        #[arg(long = "params")]
        params: Option<String>,

        /// Read JSON object arguments from stdin
        #[arg(long = "stdin")]
        stdin: bool,

        /// Authorize a tool that is not declared read-only or non-destructive
        #[arg(long = "yes")]
        yes: bool,
    },

    /// Inspect or stop persistent MCP Unix socket daemons
    Daemon {
        #[arg(value_enum)]
        action: DaemonAction,

        #[arg(long = "server")]
        server: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum OpenapiCommands {
    /// Parse an OpenAPI 3.x JSON spec into paginated Agent-First descriptors
    Inspect {
        #[arg(long = "spec")]
        spec: String,

        #[arg(long = "search")]
        search: Option<String>,

        #[arg(long = "tag")]
        tag: Option<String>,
    },

    /// Validate parameters and invoke (or dry-run plan) an OpenAPI operation
    Call {
        #[arg(long = "spec")]
        spec: String,

        #[arg(long = "operation")]
        operation: String,

        #[arg(long = "params")]
        params: Option<String>,

        #[arg(long = "stdin")]
        stdin: bool,

        #[arg(long = "base-url")]
        base_url: Option<String>,

        /// Env var holding bearer auth token (always redacted in output)
        #[arg(long = "auth-env")]
        auth_env: Option<String>,

        /// Authorize an operation that may change data (POST, PUT, PATCH, DELETE)
        #[arg(long = "yes")]
        yes: bool,

        /// Allow credentials over http:// to another machine on a trusted network
        #[arg(long = "allow-insecure-http")]
        allow_insecure_http: bool,

        #[arg(long = "timeout-ms", default_value_t = 15000)]
        timeout_ms: u64,
    },
}

#[derive(Debug, Subcommand)]
enum AppCommands {
    /// Validate a declarative local App Manifest (rejecting shell=true)
    Validate {
        #[arg(long = "manifest")]
        manifest: String,
    },

    /// Execute a declared local app command via direct argv[] with magic-byte checks
    Run {
        #[arg(long = "manifest")]
        manifest: String,

        #[arg(long = "command")]
        command: String,

        #[arg(long = "params")]
        params: Option<String>,

        #[arg(long = "stdin")]
        stdin: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PreviewCommands {
    /// Publish an immutable preview-bundle/v1 checkpoint for a real rendered artifact
    Capture {
        #[arg(long = "app")]
        app: String,

        #[arg(long = "recipe")]
        recipe: String,

        #[arg(long = "artifact")]
        artifact: String,

        #[arg(long = "summary")]
        summary: Option<String>,

        #[arg(long = "session")]
        session: Option<String>,

        #[arg(long = "out-root")]
        out_root: Option<String>,
    },

    /// Inspect a preview-bundle/v1 directory or live session cheaply
    Inspect {
        #[arg(long = "target")]
        target: String,
    },
}

#[derive(Debug, Subcommand)]
enum MatrixCommands {
    /// Route a capability intent query across available providers
    Can {
        #[arg(long = "registry")]
        registry: String,

        #[arg(long = "query")]
        query: String,

        #[arg(long = "offline")]
        offline: bool,
    },

    /// Audit environment coverage for a capability matrix (exits 3 on gaps)
    Preflight {
        #[arg(long = "registry")]
        registry: String,

        #[arg(long = "matrix")]
        matrix: Option<String>,

        #[arg(long = "offline")]
        offline: bool,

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
                    let _ = write!(io::stdout().lock(), "{err}");
                    process::exit(ExitCode::Ok.as_i32());
                }
                _ => {
                    let force_json = raw_args.iter().any(|a| a == "--json");
                    let explicit_fmt = parse_explicit_format_flag(&raw_args);
                    let fmt = resolve_format(force_json, explicit_fmt);
                    let app_err = from_clap_error(&err, &raw_args);
                    emit_error(&app_err, fmt);
                    process::exit(app_err.exit_code.as_i32());
                }
            }
        }
    };

    if let Some(ref server_name) = cli.mcp_daemon_serve {
        if let Err(err) = serve_daemon_blocking(server_name) {
            emit_error(&err, OutputFormat::Json);
            process::exit(err.exit_code.as_i32());
        }
        process::exit(ExitCode::Ok.as_i32());
    }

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

    if let Err(err) = opts.validate_budget() {
        emit_error(&err, format);
        process::exit(err.exit_code.as_i32());
    }
    if cli.version_flag {
        if cli.global.json || matches!(cli.global.format, Some(OutputFormat::Json)) {
            match render_value(&version_payload(), None, "cli-craft schema version", &opts) {
                Ok(out) => {
                    println!("{}", opts.bounded(out));
                    process::exit(ExitCode::Ok.as_i32());
                }
                Err(err) => {
                    emit_error(&err, format);
                    process::exit(err.exit_code.as_i32());
                }
            }
        }
        println!("{}", opts.bounded(format!("cli-craft {VERSION}")));
        process::exit(ExitCode::Ok.as_i32());
    }

    if cli.global.describe {
        let target = command_name_for_describe(cli.command.as_ref());
        let res = match target {
            Some(name) => find_command_spec(name)
                .and_then(|spec| render_value(&spec, None, "cli-craft schema --json", &opts)),
            None => {
                let items = list_command_summaries(None);
                render_paginated_list(
                    &items,
                    SCHEMA_LIST_ALLOWED_FIELDS,
                    "cli-craft schema --json",
                    &opts,
                )
            }
        };
        finish(res.map(|s| opts.bounded(s)), ExitCode::Ok, format);
    }

    let Some(command) = cli.command else {
        let _ = writeln!(
            io::stdout().lock(),
            "{}",
            opts.bounded(BARE_HELP.to_owned())
        );
        process::exit(ExitCode::Ok.as_i32());
    };

    // Accepting this flag and ignoring it would let a caller repeat a write in good faith.
    if cli.global.idempotency_key.is_some()
        && !matches!(
            command,
            Commands::Config {
                action: ConfigCommands::Set { .. }
            } | Commands::Mcp {
                action: McpCommands::Register { .. }
            }
        )
    {
        let err = AppError::usage(
            "IDEMPOTENCY_UNSUPPORTED",
            "--idempotency-key only applies to 'config set' and 'mcp register'",
            "Remove the flag. For API writes, use the idempotency header of that API.",
        );
        emit_error(&err, format);
        process::exit(err.exit_code.as_i32());
    }

    match dispatch(command, &cli.global, &opts) {
        Ok((output, code)) => {
            if !output.is_empty() {
                let _ = writeln!(io::stdout().lock(), "{}", opts.bounded(output));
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
    let cwd = env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());

    match command {
        Commands::Env { action } => match action {
            EnvCommands::Check { scope, strict } => {
                diag(opts, "dispatch", "env.check");
                let payload = env_check(scope, strict)?;
                Ok((
                    render_value(&payload, None, "cli-craft schema env.check", opts)?,
                    ExitCode::Ok,
                ))
            }
        },
        Commands::Research(req) => {
            let payload = cli_craft::generate::research(*req, global.dry_run)?;
            Ok((
                render_value(&payload, None, "cli-craft schema research", opts)?,
                ExitCode::Ok,
            ))
        }
        Commands::Generate(req) => {
            let payload = cli_craft::generate::run(*req, global.dry_run)?;
            Ok((
                render_value(&payload, None, "cli-craft schema generate", opts)?,
                ExitCode::Ok,
            ))
        }
        Commands::Version => {
            diag(opts, "dispatch", "version");
            let out = render_value(&version_payload(), None, "cli-craft schema version", opts)?;
            Ok((out, ExitCode::Ok))
        }
        Commands::Schema { command, search } => {
            diag(opts, "dispatch", "schema");
            if let Some(cmd) = command {
                let spec = find_command_spec(&cmd)?;
                let out = render_value(&spec, None, "cli-craft schema --json", opts)?;
                Ok((out, ExitCode::Ok))
            } else {
                let items = list_command_summaries(search.as_deref());
                let out = render_paginated_list(
                    &items,
                    SCHEMA_LIST_ALLOWED_FIELDS,
                    "cli-craft schema --json",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
        }
        Commands::Skill { action } => match action {
            SkillCommands::Render { output, max_tokens } => {
                diag(opts, "dispatch", "skill.render");
                let payload = render_skill(output.as_deref(), max_tokens, global.dry_run, &cwd)?;
                if output.is_none()
                    && opts.format == OutputFormat::Plain
                    && let Some(md) = payload.get("skill_markdown").and_then(Value::as_str)
                {
                    return Ok((md.to_string(), ExitCode::Ok));
                }
                let out = render_value(&payload, None, "cli-craft schema skill.render", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::Config { action } => match action {
            ConfigCommands::Path => {
                diag(opts, "dispatch", "config.path");
                let out = render_value(&cmd_path(), None, "cli-craft schema config.path", opts)?;
                Ok((out, ExitCode::Ok))
            }
            ConfigCommands::List { search } => {
                diag(opts, "dispatch", "config.list");
                let items = cmd_list(search.as_deref())?;
                let out = render_paginated_list(
                    &items,
                    CONFIG_LIST_ALLOWED_FIELDS,
                    "cli-craft schema config.list",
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
                    "cli-craft schema config.get",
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
                let stdin_raw = read_optional_stdin(stdin)?;
                let payload = cmd_set(
                    key.as_deref(),
                    value.as_deref(),
                    stdin_raw.as_deref(),
                    json_input.as_deref(),
                    global.dry_run,
                    global.idempotency_key.as_deref(),
                )?;
                let out = render_value(&payload, None, "cli-craft schema config.set", opts)?;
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
            let out = render_value(&payload, None, "cli-craft schema validate-path", opts)?;
            Ok((out, ExitCode::Ok))
        }
        Commands::Audit { action } => match action {
            AuditCommands::ListRules { kind, search } => {
                diag(opts, "dispatch", "audit.list-rules");
                let items = list_rules(kind, search.as_deref());
                let out = render_paginated_list(
                    &items,
                    ALLOWED_RULE_FIELDS,
                    "cli-craft schema audit.list-rules",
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
                    "cli-craft schema audit.run",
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
        Commands::Mcp { action } => match action {
            McpCommands::Register {
                name,
                transport,
                command,
                args,
                url,
                header_env,
                idle_secs,
            } => {
                diag(opts, "dispatch", "mcp.register");
                let req = McpRegisterRequest {
                    name,
                    transport,
                    command,
                    args,
                    url,
                    header_env,
                    idle_secs,
                    dry_run: global.dry_run,
                    idempotency_key: global.idempotency_key.clone(),
                };
                let payload = mcp_register(&req)?;
                let out = render_value(&payload, None, "cli-craft schema mcp.register", opts)?;
                Ok((out, ExitCode::Ok))
            }
            McpCommands::List { search } => {
                diag(opts, "dispatch", "mcp.list");
                let items = mcp_list(search.as_deref())?;
                let out = render_paginated_list(
                    &items,
                    MCP_LIST_ALLOWED_FIELDS,
                    "cli-craft schema mcp.list",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            McpCommands::Tools {
                server,
                refresh,
                search,
            } => {
                diag(opts, "dispatch", "mcp.tools");
                let (items, meta) = mcp_tools(&server, refresh, search.as_deref(), global.dry_run)?;
                if opts.verbose && !opts.quiet {
                    diag(opts, "mcp.token_savings", &meta.to_string());
                }
                let out = render_paginated_list(
                    &items,
                    MCP_TOOLS_ALLOWED_FIELDS,
                    "cli-craft schema mcp.tools",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            McpCommands::Call {
                server,
                tool,
                params,
                stdin,
                yes,
            } => {
                diag(opts, "dispatch", "mcp.call");
                let parsed = parse_json_params(params.as_deref(), stdin)?;
                let payload = mcp_call(&server, &tool, parsed, global.dry_run, yes)?;
                let out = render_value(&payload, None, "cli-craft schema mcp.call", opts)?;
                Ok((out, ExitCode::Ok))
            }
            McpCommands::Daemon { action, server } => {
                diag(opts, "dispatch", "mcp.daemon");
                let payload = match action {
                    DaemonAction::Status => cmd_daemon_status(server.as_deref())?,
                    DaemonAction::Stop => cmd_daemon_stop(server.as_deref(), global.dry_run)?,
                };
                let out = render_value(&payload, None, "cli-craft schema mcp.daemon", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::Openapi { action } => match action {
            OpenapiCommands::Inspect { spec, search, tag } => {
                diag(opts, "dispatch", "openapi.inspect");
                let items = openapi_inspect(&spec, search.as_deref(), tag.as_deref(), &cwd)?;
                let out = render_paginated_list(
                    &items,
                    OPENAPI_INSPECT_ALLOWED_FIELDS,
                    "cli-craft schema openapi.inspect",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            OpenapiCommands::Call {
                spec,
                operation,
                params,
                stdin,
                base_url,
                auth_env,
                yes,
                allow_insecure_http,
                timeout_ms,
            } => {
                diag(opts, "dispatch", "openapi.call");
                let parsed = parse_json_params(params.as_deref(), stdin)?;
                let req = OpenApiCallRequest {
                    spec_path: spec,
                    operation,
                    params: parsed,
                    base_url,
                    auth_env,
                    dry_run: global.dry_run,
                    confirmed: yes,
                    allow_insecure_http,
                    timeout_ms,
                };
                let payload = openapi_call(&req, &cwd)?;
                let out = render_value(&payload, None, "cli-craft schema openapi.call", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::App { action } => match action {
            AppCommands::Validate { manifest } => {
                diag(opts, "dispatch", "app.validate");
                let payload = app_validate(&manifest, &cwd)?;
                let out = render_value(&payload, None, "cli-craft schema app.validate", opts)?;
                Ok((out, ExitCode::Ok))
            }
            AppCommands::Run {
                manifest,
                command,
                params,
                stdin,
            } => {
                diag(opts, "dispatch", "app.run");
                let parsed = parse_json_params(params.as_deref(), stdin)?;
                let payload = app_run(&manifest, &command, parsed, global.dry_run, &cwd)?;
                let out = render_value(&payload, None, "cli-craft schema app.run", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::Preview { action } => match action {
            PreviewCommands::Capture {
                app,
                recipe,
                artifact,
                summary,
                session,
                out_root,
            } => {
                diag(opts, "dispatch", "preview.capture");
                let req = PreviewCaptureRequest {
                    app,
                    recipe,
                    artifact,
                    summary,
                    session_dir: session,
                    out_root,
                    dry_run: global.dry_run,
                };
                let payload = preview_capture(&req, &cwd)?;
                let out = render_value(&payload, None, "cli-craft schema preview.capture", opts)?;
                Ok((out, ExitCode::Ok))
            }
            PreviewCommands::Inspect { target } => {
                diag(opts, "dispatch", "preview.inspect");
                let payload = preview_inspect(&target, &cwd)?;
                let out = render_value(&payload, None, "cli-craft schema preview.inspect", opts)?;
                Ok((out, ExitCode::Ok))
            }
        },
        Commands::Matrix { action } => match action {
            MatrixCommands::Can {
                registry,
                query,
                offline,
            } => {
                diag(opts, "dispatch", "matrix.can");
                let items = matrix_can(&registry, &query, offline, &cwd)?;
                let out = render_paginated_list(
                    &items,
                    MATRIX_CAN_ALLOWED_FIELDS,
                    "cli-craft schema matrix.can",
                    opts,
                )?;
                Ok((out, ExitCode::Ok))
            }
            MatrixCommands::Preflight {
                registry,
                matrix,
                offline,
                report_only,
            } => {
                diag(opts, "dispatch", "matrix.preflight");
                let outcome = matrix_preflight(&registry, matrix.as_deref(), offline, &cwd)?;
                let out = render_value(
                    &outcome.payload,
                    None,
                    "cli-craft schema matrix.preflight",
                    opts,
                )?;
                let code = if outcome.all_covered || report_only {
                    ExitCode::Ok
                } else {
                    ExitCode::Validation
                };
                Ok((out, code))
            }
        },
    }
}

fn read_optional_stdin(enabled: bool) -> Result<Option<String>, AppError> {
    if !enabled {
        return Ok(None);
    }
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf).map_err(|e| {
        AppError::operational(
            "STDIN_READ_FAILED",
            format!("Failed to read JSON payload from stdin: {e}"),
            "Pipe valid UTF-8 JSON into stdin or pass --params '<json>'.",
        )
    })?;
    Ok(Some(buf))
}

fn parse_json_params(params: Option<&str>, stdin: bool) -> Result<Value, AppError> {
    let raw = match (params, stdin) {
        (Some(_), true) => {
            return Err(AppError::usage(
                "INPUT_CONFLICT",
                "Provide either --params or --stdin, not both",
                "Use either --params '{...}' or pipe JSON via --stdin.",
            ));
        }
        (Some(p), false) => p.to_string(),
        (None, true) => read_optional_stdin(true)?.unwrap_or_default(),
        (None, false) => return Ok(json!({})),
    };
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    let val: Value = serde_json::from_str(&raw).map_err(|e| {
        AppError::validation(
            "INVALID_JSON_PARAMS",
            format!("Invalid JSON parameters: {e}"),
            "Provide a valid JSON object via --params or --stdin.",
        )
    })?;
    if !val.is_object() {
        return Err(AppError::validation(
            "INVALID_JSON_PARAMS",
            "Parameters payload must be a JSON object",
            "Pass a JSON object such as '{\"id\":\"123\"}'.",
        ));
    }
    Ok(val)
}

fn version_payload() -> Value {
    json!({
        "name": "cli-craft",
        "version": VERSION,
        "schema_version": "1.0",
        "standard": "agent-first-cli/2026",
        "milestones": [
            "m1-core-introspect-audit",
            "m2-mcp-daemon",
            "m3-openapi-app-manifests",
            "m4-preview-matrix",
            "m5-generation",
            "m6-native-pack-and-rea",
        ],
    })
}

fn command_name_for_describe(cmd: Option<&Commands>) -> Option<&'static str> {
    match cmd? {
        Commands::Env {
            action: EnvCommands::Check { .. },
        } => Some("env.check"),
        Commands::Research(_) => Some("research"),
        Commands::Generate(_) => Some("generate"),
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
        Commands::Mcp { action } => match action {
            McpCommands::Register { .. } => Some("mcp.register"),
            McpCommands::List { .. } => Some("mcp.list"),
            McpCommands::Tools { .. } => Some("mcp.tools"),
            McpCommands::Call { .. } => Some("mcp.call"),
            McpCommands::Daemon { .. } => Some("mcp.daemon"),
        },
        Commands::Openapi { action } => match action {
            OpenapiCommands::Inspect { .. } => Some("openapi.inspect"),
            OpenapiCommands::Call { .. } => Some("openapi.call"),
        },
        Commands::App { action } => match action {
            AppCommands::Validate { .. } => Some("app.validate"),
            AppCommands::Run { .. } => Some("app.run"),
        },
        Commands::Preview { action } => match action {
            PreviewCommands::Capture { .. } => Some("preview.capture"),
            PreviewCommands::Inspect { .. } => Some("preview.inspect"),
        },
        Commands::Matrix { action } => match action {
            MatrixCommands::Can { .. } => Some("matrix.can"),
            MatrixCommands::Preflight { .. } => Some("matrix.preflight"),
        },
    }
}

fn parse_explicit_format_flag(raw_args: &[String]) -> Option<OutputFormat> {
    let mut iter = raw_args.iter().skip(1);
    while let Some(arg) = iter.next() {
        let val = if arg == "--format" {
            iter.next().map(String::as_str)
        } else {
            arg.strip_prefix("--format=")
        };
        if let Some(raw) = val {
            return match raw.trim().to_ascii_lowercase().as_str() {
                "json" => Some(OutputFormat::Json),
                "ndjson" | "jsonl" => Some(OutputFormat::Ndjson),
                "toon" => Some(OutputFormat::Toon),
                "plain" => Some(OutputFormat::Plain),
                _ => None,
            };
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use std::collections::BTreeSet;

    #[test]
    fn registry_stays_in_sync_with_clap_commands_and_flags() {
        const GLOBAL_ARG_IDS: &[&str] = &[
            "json",
            "format",
            "fields",
            "limit",
            "cursor",
            "max_bytes",
            "full",
            "dry_run",
            "idempotency_key",
            "no_input",
            "quiet",
            "verbose",
            "describe",
            "version_flag",
            "mcp_daemon_serve",
            "help",
            "version",
        ];

        fn collect_leaves(
            cmd: &clap::Command,
            prefix: &[String],
            out: &mut Vec<(String, Vec<String>)>,
        ) {
            let subs: Vec<&clap::Command> = cmd
                .get_subcommands()
                .filter(|s| s.get_name() != "help")
                .collect();
            if subs.is_empty() {
                let mut args = Vec::new();
                for arg in cmd.get_arguments() {
                    let id = arg.get_id().as_str().replace('-', "_");
                    if !GLOBAL_ARG_IDS.contains(&id.as_str()) {
                        args.push(id);
                    }
                }
                out.push((prefix.join("."), args));
                return;
            }
            for sub in subs {
                let mut next = prefix.to_vec();
                next.push(sub.get_name().to_string());
                collect_leaves(sub, &next, out);
            }
        }

        let root = Cli::command();
        let mut clap_leaves = Vec::new();
        collect_leaves(&root, &[], &mut clap_leaves);

        let specs = cli_craft::introspect::registry::all_command_specs();
        let spec_names: BTreeSet<String> = specs
            .iter()
            .filter_map(|s| s["command"].as_str().map(ToString::to_string))
            .collect();
        let clap_names: BTreeSet<String> = clap_leaves.iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(
            clap_names, spec_names,
            "clap subcommands and introspect registry diverged"
        );

        for (cmd_name, clap_args) in clap_leaves {
            let spec = find_command_spec(&cmd_name).expect("spec exists for clap command");
            let props = spec["input_schema"]["properties"]
                .as_object()
                .expect("input_schema.properties object");
            for arg in clap_args {
                assert!(
                    props.contains_key(&arg),
                    "clap arg '{arg}' on '{cmd_name}' is missing from introspect::registry"
                );
            }
        }
    }
}
