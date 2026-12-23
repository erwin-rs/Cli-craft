//! Build an independent package. Descriptors are data, never source fragments.
mod coverage;
mod research;
pub use research::{Research, research};
mod discover;
mod emit;
mod openapi;
pub mod pack;
mod update;

use crate::core::error::AppError;
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use heck::ToKebabCase;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fmt, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct TypedError(pub(super) AppError);

impl fmt::Display for TypedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for TypedError {}

pub(super) fn map_error(err: anyhow::Error, default_code: &str, default_hint: &str) -> AppError {
    if let Some(typed) = err.downcast_ref::<TypedError>() {
        return typed.0.clone();
    }
    if let Some(io_err) = err.downcast_ref::<std::io::Error>() {
        match io_err.kind() {
            std::io::ErrorKind::NotFound => {
                return AppError::not_found("SOURCE_NOT_FOUND", format!("{err:#}"), default_hint);
            }
            std::io::ErrorKind::PermissionDenied => {
                return AppError::auth("PERMISSION_DENIED", format!("{err:#}"), default_hint);
            }
            std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe => {
                return AppError::transient("TRANSIENT_IO_ERROR", format!("{err:#}"), default_hint);
            }
            _ => {}
        }
    }
    AppError::validation(default_code, format!("{err:#}"), default_hint)
}

pub(super) struct CommandCapture {
    pub(super) status: ExitStatus,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    pub(super) timed_out: bool,
}

pub(super) fn run_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
    max_stdout: usize,
    max_stderr: usize,
) -> Result<CommandCapture> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;

    fn spawn_drain<R: Read + Send + 'static>(
        pipe: Option<R>,
        limit: usize,
    ) -> mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        if let Some(mut reader) = pipe {
            thread::spawn(move || {
                let mut out = Vec::new();
                let mut buf = [0_u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let rem = (limit + 1).saturating_sub(out.len());
                    if rem > 0 {
                        out.extend_from_slice(&buf[..n.min(rem)]);
                    }
                }
                let _ = tx.send(out);
            });
        } else {
            let _ = tx.send(Vec::new());
        }
        rx
    }

    let out_rx = spawn_drain(child.stdout.take(), max_stdout);
    let err_rx = spawn_drain(child.stderr.take(), max_stderr);

    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        let elapsed = start.elapsed();
        if elapsed >= timeout {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        let step = if elapsed < Duration::from_millis(50) {
            Duration::from_millis(2)
        } else {
            Duration::from_millis(15)
        };
        thread::sleep(step.min(timeout.saturating_sub(elapsed)));
    };

    let drain_wait = if timed_out {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(2)
    };
    let drain = |rx: mpsc::Receiver<Vec<u8>>| {
        if timed_out {
            Ok(Vec::new())
        } else {
            rx.recv_timeout(drain_wait)
                .context("incomplete capture, backend left streams open")
        }
    };
    let stdout = drain(out_rx)?;
    let stderr = drain(err_rx)?;

    Ok(CommandCapture {
        status,
        stdout,
        stderr,
        timed_out,
    })
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq)]
pub enum Kind {
    Openapi,
    Mcp,
    App,
    Cli,
    Repo,
    Update,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq, Default)]
pub enum BuildMode {
    /// Pack a standalone native executable with zero compiler when cli-craft-runtime is present, falling back to Rust compilation
    #[default]
    Auto,
    /// Pack a standalone native executable from precompiled cli-craft-runtime (zero Rust/C compiler required)
    Pack,
    /// Compile the emitted standalone Rust source package with Cargo and a C toolchain
    Compile,
}

impl BuildMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Pack => "pack",
            Self::Compile => "compile",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq, Default)]
pub enum BundleFormat {
    /// Single self-contained executable with integrity-checked embedded trailer
    #[default]
    Single,
    /// Unmodified runtime executable plus sibling <name>.clicraft.json bundle
    Sidecar,
}

impl BundleFormat {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Sidecar => "sidecar",
        }
    }
}

#[derive(Args, Debug)]
pub struct Generate {
    /// Repository directory, GitHub HTTPS URL or descriptor file
    target: Option<String>,
    /// Input kind for --source
    #[arg(long, value_enum, requires = "source")]
    from: Option<Kind>,
    /// Explicit input (use with --from)
    #[arg(long, requires = "from")]
    source: Option<String>,
    /// OpenAPI 3 JSON or YAML
    #[arg(long)]
    openapi: Option<String>,
    /// Trusted MCP profile file or registered server name. Starts a session.
    #[arg(long)]
    mcp: Option<String>,
    /// Local app manifest, Blender or trusted executable
    #[arg(long)]
    app: Option<String>,
    /// Trusted executable. Probes --help.
    #[arg(long)]
    cli: Option<String>,
    /// Refresh a trusted embedded contract in a new project. Review local source changes separately.
    #[arg(long, requires="output", conflicts_with_all=["install","adapter","script"])]
    update: Option<String>,
    /// Map an OpenAPI header or scheme to an environment variable NAME (repeatable)
    #[arg(long, alias = "header-env", value_name = "SCHEME=ENV")]
    credential_env: Vec<String>,
    /// Exempt one reviewed read-only OpenAPI POST path from confirmation
    #[arg(long, value_name = "PATH")]
    read_only_post: Vec<String>,
    /// Output package and command name
    #[arg(long)]
    name: Option<String>,
    /// New project directory (defaults to ~/cli-projects/NAME)
    #[arg(long, alias = "out")]
    output: Option<PathBuf>,
    /// Build and run generated contract tests
    #[arg(long)]
    check: bool,
    /// Test, build and install an independent executable
    #[arg(long)]
    install: bool,
    /// Installation directory (defaults to ~/.local/bin on Unix or %LOCALAPPDATA%\cli-craft\bin on Windows)
    #[arg(long, requires = "install")]
    bin_dir: Option<PathBuf>,
    /// How to build the executable: auto (zero-compiler pack when available), pack, or compile (Rust/Cargo)
    #[arg(long, value_enum, default_value_t = BuildMode::Auto)]
    build_mode: BuildMode,
    /// Native pack output format: single (one self-contained binary) or sidecar (untouched runtime + .clicraft.json)
    #[arg(long, value_enum, default_value_t = BundleFormat::Single)]
    bundle: BundleFormat,
    /// Reviewed app adapter for a repository or app
    #[arg(long)]
    adapter: Option<PathBuf>,
    /// Capability inventory with mappings and optional safe test cases
    #[arg(long)]
    inventory: Option<PathBuf>,
    /// Run the reviewed inventory checks against the backend before installation
    #[arg(long, requires = "inventory")]
    verify: bool,
    /// Require a successful check for every inventoried capability
    #[arg(long, requires = "verify")]
    strict: bool,
    /// Embed a reviewed script adapter (.ps1, .sh, .py, or .js) for an app manifest
    #[arg(long)]
    script: Option<PathBuf>,
    /// Record the SHA-256 of local research evidence alongside a reviewed adapter
    #[arg(long)]
    evidence: Option<PathBuf>,
}

fn read(path: &Path) -> Result<Vec<u8>> {
    if !path.exists() {
        return Err(TypedError(AppError::not_found(
            "SOURCE_NOT_FOUND",
            format!("File not found: {}", path.display()),
            "Verify the file path and try again.",
        ))
        .into());
    }
    ensure!(
        path.is_file() && fs::metadata(path)?.len() <= 16 * 1024 * 1024,
        "expected a regular file of at most 16 MiB: {}",
        path.display()
    );
    Ok(fs::read(path)?)
}
fn document(path: &Path) -> Result<Value> {
    let raw = read(path)?;
    if matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("yaml" | "yml")
    ) {
        serde_yaml_ng::from_slice(&raw).map_err(|_| anyhow::anyhow!("invalid YAML descriptor"))
    } else {
        serde_json::from_slice(&raw).context("invalid JSON descriptor")
    }
}
fn valid_name(s: &str) -> bool {
    s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !matches!(
            s,
            "cli-craft"
                | "build"
                | "test"
                | "deps"
                | "examples"
                | "incremental"
                | "cargo"
                | "rustc"
        )
}

pub fn run(req: Generate, dry: bool) -> Result<Value, AppError> {
    generate(req, dry).map_err(|e| {
        map_error(
            e,
            "GENERATION_FAILED",
            "Check the input, choose unused output paths and consult cli-craft generate --help.",
        )
    })
}

fn generate(req: Generate, dry: bool) -> Result<Value> {
    let inputs = [
        (Kind::Update, req.update.as_ref()),
        (Kind::Repo, req.target.as_ref()),
        (Kind::Openapi, req.openapi.as_ref()),
        (Kind::Mcp, req.mcp.as_ref()),
        (Kind::App, req.app.as_ref()),
        (Kind::Cli, req.cli.as_ref()),
        (req.from.unwrap_or(Kind::Repo), req.source.as_ref()),
    ];
    let mut selected = inputs
        .into_iter()
        .filter_map(|(k, v)| v.map(|s| (k, s.as_str())));
    let (kind, source) = selected
        .next()
        .context("supply one target or source flag")?;
    ensure!(
        selected.next().is_none() && !source.is_empty(),
        "select exactly one source"
    );
    ensure!(
        req.adapter.is_none() || matches!(kind, Kind::App | Kind::Repo),
        "--adapter requires an app or repository"
    );
    let stem = Path::new(source)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tool")
        .to_kebab_case();
    ensure!(
        kind != Kind::Update || req.update.is_some(),
        "use --update PROJECT --output NEW_DIR"
    );
    let previous = if kind == Kind::Update {
        ensure!(
            req.credential_env.is_empty()
                && req.read_only_post.is_empty()
                && req.evidence.is_none(),
            "update preserves the original contract. Use a fresh source for contract changes"
        );
        let doc = document(&Path::new(source).join("commands.json"))?;
        let current = doc["name"]
            .as_str()
            .context("missing original project name")?;
        ensure!(
            req.name.as_deref().is_none_or(|s| s == current),
            "update preserves the project name"
        );
        Some(doc)
    } else {
        None
    };
    let name = previous
        .as_ref()
        .and_then(|d| d["name"].as_str())
        .map(str::to_owned)
        .or_else(|| req.name.clone())
        .unwrap_or_else(|| format!("{stem}-cli"));
    ensure!(
        valid_name(&name),
        "invalid executable name, use lowercase ASCII letters, digits and hyphens starting with a letter"
    );
    let output = match &req.output {
        Some(path) => path.clone(),
        None => crate::core::storage::default_projects_dir()
            .context("set HOME/USERPROFILE or --output")?
            .join(&name),
    };
    ensure!(
        !output.try_exists()? && !output.is_symlink(),
        "project already exists: {}. Use --update PROJECT --output NEW_DIR for a staged refresh",
        output.display()
    );
    let bin = if req.install {
        let dir = match &req.bin_dir {
            Some(d) => d.clone(),
            None => crate::core::storage::default_bin_dir()
                .context("set HOME/USERPROFILE/LOCALAPPDATA or --bin-dir")?,
        };
        let dest = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        ensure!(
            !dest.try_exists()? && !dest.is_symlink(),
            "executable already exists: {}",
            dest.display()
        );
        if req.bundle == BundleFormat::Sidecar {
            let sidecar = pack::sidecar_path_for(&dest)?;
            ensure!(
                !sidecar.try_exists()? && !sidecar.is_symlink(),
                "sidecar bundle already exists: {}",
                sidecar.display()
            );
        }
        Some(dest)
    } else {
        None
    };
    let mut result = json!({
        "name": name,
        "project": output,
        "executable": bin,
        "dry_run": dry,
        "build_mode": req.build_mode.as_str(),
        "bundle_format": req.bundle.as_str(),
        "offline_checks": false,
        "checked": false
    });
    if dry {
        result["planned_actions"] = json!([{"op":"discover"},{"op":"generate","path":output}]);
        if req.check || req.install || req.verify {
            result["planned_actions"]
                .as_array_mut()
                .context("plan")?
                .push(json!({"op":"test_and_build"}));
        }
        if req.verify {
            result["planned_actions"]
                .as_array_mut()
                .context("plan")?
                .push(json!({"op":"verify_against_backend","strict":req.strict}));
        }
        if req.install {
            result["planned_actions"]
                .as_array_mut()
                .context("plan")?
                .push(json!({"op":"install","path":bin}));
        }
        return Ok(result);
    }
    let mut catalog = if let Some(old) = previous {
        result["previous_sdk"] = old["generator_version"].clone();
        result["review_required"] = json!([
            "preserved local source",
            "prior verification evidence",
            "backend drift"
        ]);
        old
    } else if let Some(path) = &req.adapter {
        discover::app(document(path)?)?
    } else {
        match kind {
            Kind::Update => bail!("missing update project"),
            Kind::Openapi => openapi::compile(&document(Path::new(source))?)?,
            Kind::Mcp => discover::mcp(source)?,
            Kind::Cli => discover::cli(source)?,
            Kind::App if source == "blender" => discover::blender()?,
            Kind::App
                if source.ends_with(".json")
                    || source.ends_with(".yaml")
                    || source.ends_with(".yml") =>
            {
                discover::app(document(Path::new(source))?)?
            }
            Kind::App => discover::cli(source)?,
            Kind::Repo => discover::repository(source)?,
        }
    };
    for path in &req.read_only_post {
        let op = catalog["commands"]
            .as_array_mut()
            .context("missing commands")?
            .iter_mut()
            .find(|op| op["method"] == "POST" && op["path"] == *path)
            .context("unknown read-only POST path")?;
        op["destructive"] = json!(false);
        op["annotations"] = json!({"readOnlyHint":true});
    }
    for mapping in &req.credential_env {
        let (key, var) = mapping.split_once('=').context("expected SCHEME=ENV")?;
        ensure!(
            !key.is_empty()
                && var.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "expected environment variable name"
        );
        let mut found = false;
        for op in catalog["commands"]
            .as_array_mut()
            .context("missing commands")?
        {
            if let Some(groups) = op.get_mut("security").and_then(Value::as_array_mut) {
                for auth in groups.iter_mut().filter_map(Value::as_array_mut).flatten() {
                    if auth["scheme"] == key
                        || (auth["in"] == "header"
                            && auth["name"]
                                .as_str()
                                .is_some_and(|s| s.eq_ignore_ascii_case(key)))
                    {
                        ensure!(auth.get("env").is_none(), "duplicate credential mapping");
                        auth["env"] = json!(var);
                        found = true;
                    }
                }
            }
        }
        ensure!(found, "unknown authentication scheme or header");
    }
    catalog["generator_version"] = json!(env!("CARGO_PKG_VERSION"));
    let script = if let Some(path) = &req.script {
        ensure!(
            catalog["backend"] == "app",
            "--script requires a local app manifest"
        );
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .context("expected .ps1, .sh, .py or .js")?;
        let binary = catalog["binary"].as_str().unwrap_or("");
        ensure!(
            (ext == "py" && matches!(binary, "python3" | "python" | "py"))
                || (ext == "js" && binary == "node")
                || (ext == "ps1" && matches!(binary, "powershell" | "pwsh"))
                || (ext == "sh" && binary == "sh"),
            "match script extension with binary: .ps1 (powershell/pwsh), .sh (sh), .py (python3/python/py), or .js (node)"
        );
        catalog["backend"] = json!("script");
        Some(String::from_utf8(read(path)?)?)
    } else {
        None
    };
    if let Some(file) = req.evidence {
        use sha2::{Digest, Sha256};
        catalog["evidence_sha256"] = json!(format!("{:x}", Sha256::digest(read(&file)?)));
    }
    catalog["name"] = json!(name);
    ensure!(
        catalog["binary"] != name && catalog["profile"]["command"] != name,
        "choose a different name from the backend"
    );
    let commands = catalog["commands"]
        .as_array_mut()
        .context("missing catalog")?;
    ensure!(!commands.is_empty(), "no callable commands found");
    let mut names = BTreeSet::new();
    for op in commands.iter_mut() {
        let cmd = op["command"].as_str().context("missing command")?;
        ensure!(
            !cmd.is_empty()
                && cmd.split(' ').all(|w| !w.is_empty()
                    && !w.starts_with('-')
                    && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                && !matches!(cmd.split(' ').next(), Some("schema" | "version" | "help")),
            "invalid or reserved command: {cmd}"
        );
        ensure!(names.insert(cmd.to_owned()), "ambiguous command: {cmd}");
        if kind == Kind::Update {
            continue;
        }
        let mut flags = json!({});
        if let Some(params) = op["input_schema"]["properties"].as_object() {
            for param in params.keys() {
                let mut flag = param.to_kebab_case();
                ensure!(
                    !flag.is_empty() && flag.is_ascii(),
                    "unsupported flag name in {cmd}"
                );
                if matches!(
                    flag.as_str(),
                    "json"
                        | "format"
                        | "help"
                        | "version"
                        | "verbose"
                        | "quiet"
                        | "full"
                        | "fields"
                        | "max-bytes"
                        | "dry-run"
                        | "describe"
                        | "params"
                        | "base-url"
                        | "auth-env"
                        | "allow-insecure-http"
                        | "stdin"
                        | "no-input"
                        | "page-size"
                        | "offset"
                        | "yes"
                        | "native"
                        | "deadline-ms"
                        | "capture-bytes"
                        | "items-path"
                        | "credential-env"
                        | "result-file"
                ) {
                    flag = format!("arg-{flag}");
                }
                ensure!(
                    flags.get(&flag).is_none(),
                    "conflicting flag --{flag} in {cmd}"
                );
                flags[flag] = json!(param);
            }
        }
        op["flags"] = flags;
    }
    result["command_count"] = json!(commands.len());
    result["backend"] = catalog["backend"].clone();
    let report = if kind == Kind::Update && req.inventory.is_none() {
        let old = document(&Path::new(source).join("coverage.json"))?;
        let rows = old["capabilities"]
            .as_array()
            .context("invalid prior coverage")?;
        result["previously_verified"] =
            json!(rows.iter().filter(|r| r["status"] == "verified").count());
        old
    } else {
        coverage::plan(&catalog, req.inventory.as_deref())?
    };
    result["gaps"] = json!(
        report["capabilities"]
            .as_array()
            .context("coverage")?
            .iter()
            .filter(|r| r["status"] == "gap")
            .count()
    );
    result["gap_details"] = json!(
        report["capabilities"]
            .as_array()
            .context("coverage")?
            .iter()
            .filter(|r| r["status"] == "gap")
            .collect::<Vec<_>>()
    );
    result["verified"] = json!(0);
    let runtime_deps = runtime_dependencies(&catalog);
    result["runtime_dependencies"] = json!(runtime_deps);
    if kind == Kind::Update {
        update::stage(
            Path::new(source),
            &output,
            &catalog,
            req.inventory.as_ref().map(|_| &report),
            &mut result,
        )?;
    } else {
        emit::publish(&output, &name, &catalog, script.clone(), &report)?;
    }
    if req.check || req.install || req.verify {
        let chosen_mode = match req.build_mode {
            BuildMode::Pack => BuildMode::Pack,
            BuildMode::Compile => BuildMode::Compile,
            BuildMode::Auto => {
                if crate::env::find_runtime_binary().is_some() {
                    BuildMode::Pack
                } else if crate::env::find_executable(&["cargo"]).is_some() {
                    BuildMode::Compile
                } else {
                    return Err(TypedError(crate::env::missing_dependency_error(
                        "runtime",
                        "RUNTIME_AND_COMPILER_MISSING",
                        "building a standalone native CLI executable (neither precompiled cli-craft-runtime nor Rust/Cargo was found)",
                    ))
                    .into());
                }
            }
        };
        result["build_mode"] = json!(chosen_mode.as_str());
        result["zero_install"] = json!(chosen_mode == BuildMode::Pack);

        match chosen_mode {
            BuildMode::Pack => {
                let (runtime_bin, runtime_src) =
                    crate::env::find_runtime_binary().ok_or_else(|| {
                        TypedError(crate::env::missing_dependency_error(
                            "runtime",
                            "RUNTIME_NOT_FOUND",
                            "packing a standalone native CLI without Rust (--build-mode pack)",
                        ))
                    })?;
                result["runtime_source"] = json!(runtime_src);
                let adapter_text = if catalog["backend"] == "blender" {
                    Some(include_str!("../../templates/native/blender.py").to_string())
                } else if script.is_some() {
                    script
                } else if kind == Kind::Update && catalog["backend"] == "script" {
                    let existing = output.join("src/adapter.txt");
                    existing
                        .is_file()
                        .then(|| fs::read_to_string(existing))
                        .transpose()?
                } else {
                    None
                };
                let bundle = pack::PackedBundle::new(&name, catalog.clone(), adapter_text);
                let stage = tempfile::tempdir()?;
                let staged_bin = stage
                    .path()
                    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
                match req.bundle {
                    BundleFormat::Single => {
                        pack::write_single_binary(&runtime_bin, &staged_bin, &bundle)?;
                    }
                    BundleFormat::Sidecar => {
                        pack::write_sidecar_bundle(&runtime_bin, &staged_bin, &bundle)?;
                    }
                }
                emit::verify_packed_binary(&staged_bin, &name, &catalog)
                    .with_context(|| format!("project saved in {}", output.display()))?;
                result["offline_checks"] = json!(true);
                result["checked"] = json!(true);
                if req.verify {
                    result["verified"] = json!(coverage::verify(
                        &staged_bin,
                        &output,
                        req.inventory.as_deref().context("missing inventory")?,
                        report,
                        req.strict
                    )?);
                }
                if let Some(dest) = bin {
                    match req.bundle {
                        BundleFormat::Single => {
                            pack::write_single_binary(&runtime_bin, &dest, &bundle)?;
                        }
                        BundleFormat::Sidecar => {
                            let sidecar = pack::write_sidecar_bundle(&runtime_bin, &dest, &bundle)?;
                            result["sidecar_bundle"] = json!(sidecar);
                        }
                    }
                }
            }
            BuildMode::Compile => {
                if crate::env::find_executable(&["cargo"]).is_none() {
                    return Err(TypedError(crate::env::missing_dependency_error(
                        "rust",
                        "RUST_NOT_FOUND",
                        "compiling custom Rust source (--build-mode compile)",
                    ))
                    .into());
                }
                let artifact = emit::build(&output, &name)
                    .with_context(|| format!("project saved in {}", output.display()))?;
                result["offline_checks"] = json!(true);
                result["checked"] = json!(true);
                if req.verify {
                    result["verified"] = json!(coverage::verify(
                        &artifact,
                        &output,
                        req.inventory.as_deref().context("missing inventory")?,
                        report,
                        req.strict
                    )?);
                }
                if let Some(dest) = bin {
                    emit::install(&artifact, &dest)?;
                }
            }
            BuildMode::Auto => unreachable!("Auto resolves to Pack or Compile above"),
        }
    }
    Ok(result)
}

fn runtime_dependencies(catalog: &Value) -> Vec<String> {
    match catalog["backend"].as_str().unwrap_or("") {
        "openapi" => vec![],
        "mcp" => {
            if let Some(cmd) = catalog["profile"]["command"].as_str() {
                vec![cmd.to_string()]
            } else {
                vec![]
            }
        }
        "blender" => vec!["blender".to_string()],
        "app" | "cli" | "script" => catalog["binary"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| vec![s.to_string()])
            .unwrap_or_default(),
        _ => vec![],
    }
}

fn summary(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect()
}
