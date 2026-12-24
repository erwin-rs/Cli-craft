//! Build an independent package. Descriptors are data, never source fragments.
mod coverage;
mod research;
pub use research::{Research, research};
mod discover;
mod emit;
mod openapi;
pub mod pack;
mod swagger;
mod update;
pub(crate) mod yaml;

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
    let mut child = crate::core::tree::spawn(cmd)?;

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
            crate::core::tree::kill_tree(&mut child);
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
    /// OpenAPI 3 or Swagger 2.0 description, JSON or YAML, local file or HTTPS URL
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

    /// Fixed argument placed before every command of --cli, such as -m or a script path (repeatable)
    #[arg(long, requires = "cli", allow_hyphen_values = true, value_name = "ARG")]
    cli_arg: Vec<String>,
    /// Saved help text of --cli, for a program that cannot print it with an empty home directory
    #[arg(long, requires = "cli", value_name = "FILE")]
    cli_help: Option<PathBuf>,
    /// Refresh the engine of a generated project into a new directory. Edited engines are preserved.
    #[arg(long, requires="output", conflicts_with_all=["adapter","script"])]
    update: Option<String>,
    /// API root to use when the description has none, or a relative or wrong one
    #[arg(long, value_name = "URL")]
    base_url: Option<String>,
    /// Map a scheme or header to an environment variable NAME (repeatable). Without a declared scheme use bearer=ENV, basic=ENV, header:NAME=ENV or query:NAME=ENV
    #[arg(long, alias = "header-env", value_name = "SCHEME=ENV")]
    credential_env: Vec<String>,
    /// Exempt one reviewed read-only OpenAPI POST path from confirmation
    #[arg(long, value_name = "PATH")]
    read_only_post: Vec<String>,

    /// Private NAME=value file (mode 600) used when a mapped variable is not in the environment
    #[arg(long, value_name = "FILE")]
    secrets_file: Option<String>,
    /// Mark a reviewed command, tool or "METHOD /path" as read-only, so it needs no --yes (repeatable)
    #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
    read_only: Vec<String>,
    /// Require --yes for a command, tool or "METHOD /path" that spends, sends or publishes (repeatable)
    #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
    confirm: Vec<String>,

    /// Default deadline of a slow command or tool, in milliseconds (repeatable)
    #[arg(long, value_name = "NAME=MS")]
    timeout_ms: Vec<String>,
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
    /// Rebuild from scratch over an existing project and Cli-craft executable. Both go to a backup first.
    #[arg(long, conflicts_with = "update")]
    replace: bool,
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

const MAX_DOCUMENT: u64 = 64 * 1024 * 1024;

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
        path.is_file() && fs::metadata(path)?.len() <= MAX_DOCUMENT,
        "expected a regular file of at most 64 MiB: {}",
        path.display()
    );
    Ok(fs::read(path)?)
}
fn document(path: &Path) -> Result<Value> {
    let raw = read(path)?;
    let yaml = matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("yaml" | "yml")
    );
    parse_document(&raw, yaml).with_context(|| format!("cannot read {}", path.display()))
}
fn parse_document(raw: &[u8], yaml: bool) -> Result<Value> {
    let json = || serde_json::from_slice(raw).context("invalid JSON descriptor");
    let start = raw.iter().find(|b| !b.is_ascii_whitespace());
    if yaml && start != Some(&b'{') {
        yaml::parse(raw)
    } else {
        json()
    }
}
/// Download a public API description. Only HTTPS, or HTTP on this machine.
fn download(url: &str) -> Result<Value> {
    let host = url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', ':']).next().unwrap_or(""))
        .unwrap_or("");
    ensure!(
        !url.contains('@')
            && (url.starts_with("https://")
                || url.starts_with("http://") && matches!(host, "127.0.0.1" | "localhost")),
        "use an HTTPS URL without credentials"
    );
    let agent = crate::core::http::build_agent(Duration::from_secs(60), 5);
    let mut reply = agent
        .get(url)
        .header("Accept", "application/json, application/yaml, */*;q=0.5")
        .header(
            "User-Agent",
            concat!("cli-craft/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|e| {
            TypedError(AppError::transient(
                "DOWNLOAD_FAILED",
                format!("cannot download {url}: {e}"),
                "Check the URL and the connection, or download the file and pass its path.",
            ))
        })?;
    let status = reply.status().as_u16();
    ensure!(status == 200, "{url} answered HTTP {status}");
    let raw = reply
        .body_mut()
        .with_config()
        .limit(MAX_DOCUMENT)
        .read_to_vec()
        .context("cannot read the API description")?;
    // Servers often label YAML as plain text, so the content decides.
    parse_document(&raw, true).with_context(|| format!("cannot read {url}"))
}
fn is_url(source: &str) -> bool {
    source.starts_with("https://") || source.starts_with("http://")
}

/// Find commands by name, tool name or "METHOD /path".
fn select<'a>(commands: &'a mut [Value], name: &str) -> Result<&'a mut Value> {
    let wanted = |op: &Value| {
        op["command"] == name
            || op["id"] == name
            || op["method"].as_str().is_some_and(|m| {
                op["path"].as_str().is_some_and(|p| {
                    name.split_once(' ')
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(m) && b == p)
                })
            })
    };

    // "run" names the original command when the program has one, not the forwarder.
    let original = commands.iter().position(|op| op["backend_command"] == name);
    let found = original.or_else(|| commands.iter().position(wanted));
    found
        .and_then(|i| commands.get_mut(i))
        .with_context(|| format!("no command, tool or operation is called '{name}'"))
}

/// A credential for an API whose description forgets to declare one.
fn custom_scheme(key: &str) -> Option<Value> {
    let (kind, location, name) = match key.split_once(':') {
        None if key == "bearer" => ("bearer", "header", "Authorization"),
        None if key == "basic" => ("basic", "header", "Authorization"),
        Some(("header", name)) => ("apiKey", "header", name),
        Some(("query", name)) => ("apiKey", "query", name),
        Some(("cookie", name)) => ("apiKey", "cookie", name),
        _ => return None,
    };
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    valid.then(|| json!({"scheme": key, "kind": kind, "in": location, "name": name}))
}

/// The previous project and executable, moved aside until the new ones are in place.
#[derive(Default)]
struct Backup {
    dir: Option<PathBuf>,
    project: Option<(PathBuf, PathBuf)>,
}
impl Backup {
    fn dir(&mut self, output: &Path, name: &str) -> Result<PathBuf> {
        if let Some(dir) = &self.dir {
            return Ok(dir.clone());
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = parent
            .join(".cli-craft-backups")
            .join(format!("{name}-{stamp}"));
        crate::core::storage::ensure_private_dir(&dir).map_err(TypedError)?;
        self.dir = Some(dir.clone());
        Ok(dir)
    }
    fn undo(&mut self) {
        if let Some((original, saved)) = self.project.take() {
            // The new directory was created by this run and did not pass its checks.
            let _ = fs::remove_dir_all(&original);
            let _ = fs::rename(saved, original);
        }
    }
}

/// Only replace programs that Cli-craft generated.
fn is_generated_client(path: &Path) -> bool {
    if pack::load_bundle_for_exe(path).is_ok_and(|b| b.is_some()) {
        return true;
    }
    run_with_timeout(
        Command::new(path).arg("version"),
        Duration::from_secs(10),
        64 * 1024,
        64 * 1024,
    )
    .ok()
    .filter(|r| !r.timed_out && r.status.success())
    .and_then(|r| serde_json::from_slice::<Value>(&r.stdout).ok())
    .is_some_and(|v| v["generator_version"].is_string())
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
                && req.base_url.is_none()
                && req.secrets_file.is_none()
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
    let output_exists = output.try_exists()? || output.is_symlink();
    ensure!(
        !output_exists || req.replace,
        "project already exists: {}. Use --replace to rebuild it with a backup, or --update PROJECT --output NEW_DIR for a staged refresh",
        output.display()
    );
    ensure!(
        !output_exists || (!output.is_symlink() && output.join("commands.json").is_file()),
        "--replace only applies to a generated project: {}",
        output.display()
    );
    let bin = if req.install {
        let dir = match &req.bin_dir {
            Some(d) => d.clone(),
            None => crate::core::storage::default_bin_dir()
                .context("set HOME/USERPROFILE/LOCALAPPDATA or --bin-dir")?,
        };
        let dest = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let taken = dest.try_exists()? || dest.is_symlink();
        ensure!(
            !taken || req.replace,
            "executable already exists: {}. Use --replace to swap it with a backup",
            dest.display()
        );
        ensure!(
            !dest.is_symlink(),
            "{} is a link. Pass --bin-dir with the directory of the real file",
            dest.display()
        );
        ensure!(
            !taken || is_generated_client(&dest),
            "{} was not generated by Cli-craft, so it stays untouched",
            dest.display()
        );
        if req.bundle == BundleFormat::Sidecar {
            let sidecar = pack::sidecar_path_for(&dest)?;
            ensure!(
                req.replace || !sidecar.try_exists()? && !sidecar.is_symlink(),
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

    if let Some(file) = &req.secrets_file {
        ensure!(
            crate::core::secrets::expand(file).is_file(),
            "secrets file not found: {file}"
        );
        if kind == Kind::Mcp {
            let names = discover::header_variables(source)?;
            crate::core::secrets::configure(file, names);
            crate::mcp::client::use_secret_lookup(crate::core::secrets::lookup);
        }
    }
    let origin = openapi::Origin {
        base_url: req.base_url.as_deref(),
        source_url: None,
    };
    if let Some(base) = &req.base_url {
        ensure!(
            matches!(kind, Kind::Openapi | Kind::Repo)
                && is_url(base)
                && !base.contains(['@', '?', '#', '{', ' ']),
            "--base-url needs an absolute API root without credentials or query, and an OpenAPI source"
        );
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
            Kind::Openapi if is_url(source) => openapi::compile(
                &download(source)?,
                &openapi::Origin {
                    source_url: Some(source),
                    ..origin
                },
            )?,
            Kind::Openapi => openapi::compile(&document(Path::new(source))?, &origin)?,
            Kind::Mcp => discover::mcp(source)?,
            Kind::Cli => discover::cli(source, &req.cli_arg, req.cli_help.as_deref())?,
            Kind::App if source == "blender" => discover::blender()?,
            Kind::App
                if source.ends_with(".json")
                    || source.ends_with(".yaml")
                    || source.ends_with(".yml") =>
            {
                discover::app(document(Path::new(source))?)?
            }
            Kind::App => discover::cli(source, &req.cli_arg, req.cli_help.as_deref())?,
            Kind::Repo => discover::repository(source, &origin)?,
        }
    };
    let mut warnings: Vec<Value> = catalog
        .as_object_mut()
        .and_then(|map| map.shift_remove("warnings"))
        .and_then(|w| w.as_array().cloned())
        .unwrap_or_default();
    let commands = catalog["commands"]
        .as_array_mut()
        .context("missing commands")?;
    for path in &req.read_only_post {
        let op = commands
            .iter_mut()
            .find(|op| op["method"] == "POST" && op["path"] == *path)
            .context("unknown read-only POST path")?;
        op["destructive"] = json!(false);
        op["annotations"] = json!({"readOnlyHint":true});
    }

    // Programs behind a passthrough client have subcommands of their own: "network ls".
    let wrapped = catalog["backend"] == "cli";

    let mut effects = catalog["effects"].as_object().cloned().unwrap_or_default();
    let commands = catalog["commands"]
        .as_array_mut()
        .context("missing commands")?;
    let mut by_path = |commands: &mut [Value], name: &str, confirm: bool| -> bool {
        if !wrapped {
            return false;
        }
        effects.insert(
            name.split_whitespace().collect::<Vec<_>>().join(" "),
            json!(confirm),
        );
        select(commands, name).is_err()
    };
    for name in &req.read_only {
        if by_path(commands, name, false) {
            continue;
        }
        if by_parameter(commands, name, "read_with")? {
            continue;
        }
        let op = select(commands, name)?;
        ensure!(
            !matches!(op["method"].as_str(), Some("DELETE")),
            "{name} deletes data and cannot be read-only"
        );
        op["destructive"] = json!(false);
        op["annotations"]["readOnlyHint"] = json!(true);
        op["annotations"]["reviewed"] = json!(true);
    }
    for name in &req.confirm {
        ensure!(
            !req.read_only.contains(name),
            "{name} cannot be read-only and need confirmation"
        );
        if by_path(commands, name, true) {
            continue;
        }
        // "*": everything that is not declared or reviewed as a read.
        if name == "*" {
            for op in commands.iter_mut() {
                if op["annotations"]["readOnlyHint"] != true
                    && !matches!(op["method"].as_str(), Some("GET" | "HEAD" | "OPTIONS"))
                {
                    op["destructive"] = json!(true);
                    op["annotations"]["reviewed"] = json!(true);
                }
            }
            continue;
        }
        if by_parameter(commands, name, "confirm_with")? {
            continue;
        }
        let op = select(commands, name)?;
        op["destructive"] = json!(true);
        op["annotations"]["readOnlyHint"] = json!(false);
        op["annotations"]["reviewed"] = json!(true);
    }

    let backend = catalog["backend"].clone();
    let commands = catalog["commands"]
        .as_array_mut()
        .context("missing commands")?;
    let undeclared = commands
        .iter()
        .filter(|op| {
            let hints = &op["annotations"];
            let silent = match backend.as_str() {
                Some("mcp") => hints["readOnlyHint"] != true && hints["destructiveHint"].is_null(),
                Some("app") => op["destructive"].is_null(),
                _ => false,
            };
            silent && hints["reviewed"] != true
        })
        .count();
    // A server may call "not destructive" a tool that publishes or synchronizes.
    let trusted: Vec<&str> = commands
        .iter()
        .filter(|op| {
            let hints = &op["annotations"];
            backend == "mcp"
                && hints["destructiveHint"] == false
                && hints["readOnlyHint"] != true
                && hints["reviewed"] != true
                && op["builtin"].is_null()
        })
        .filter_map(|op| op["command"].as_str())
        .collect();
    if !trusted.is_empty() {
        warnings.push(json!(format!(
            "{} tool(s) change something without --yes, because the server calls them not destructive: {}{}. Pass --confirm NAME for the ones that spend, send or publish",
            trusted.len(),
            trusted[..trusted.len().min(12)].join(", "),
            if trusted.len() > 12 { "…" } else { "" }
        )));
    }
    if undeclared > 0 {
        warnings.push(json!(if backend == "mcp" {
            format!(
                "{undeclared} tool(s) do not declare their effect, so they need --yes. Review them and pass --read-only NAME for the ones that only read"
            )
        } else {
            format!(
                "{undeclared} command(s) do not declare their effect. Set \"read_only\": true or \"destructive\": true|false in the manifest"
            )
        }));
    }

    for rule in &req.timeout_ms {
        let (name, ms) = rule
            .rsplit_once('=')
            .context("expected --timeout-ms NAME=MS")?;
        let ms: u64 = ms
            .parse()
            .ok()
            .filter(|ms| (1..=86_400_000).contains(ms))
            .context("expected --timeout-ms NAME=1..86400000")?;
        select(commands, name)?["timeout_ms"] = json!(ms);
        // `run` is also the forwarder, which has no other name.
        if name == "run"
            && let Some(op) = commands.iter_mut().find(|op| op["command"] == "run")
        {
            op["timeout_ms"] = json!(ms);
        }
    }

    for path in effects.keys() {
        let first = path.split(' ').next().unwrap_or("");
        if backend != "cli" || first.starts_with('-') || matches!(first, "*" | "help" | "version") {
            continue;
        }
        let known = commands
            .iter()
            .any(|op| op["command"] == first || op["backend_command"] == first);
        if !known {
            warnings.push(json!(format!(
                "the help of the program does not list '{first}'. Check the spelling of the effect '{path}'"
            )));
        }
    }
    if !effects.is_empty() {
        catalog["effects"] = Value::Object(effects);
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
        if !found && let Some(mut spec) = custom_scheme(key) {
            spec["env"] = json!(var);
            for op in catalog["commands"].as_array_mut().into_iter().flatten() {
                if op["security"].as_array().is_some_and(Vec::is_empty) {
                    op["security"] = json!([[spec.clone()], []]);
                    found = true;
                }
            }
        }
        ensure!(
            found,
            "unknown authentication scheme or header '{key}'. If the API declares none, use bearer=ENV, basic=ENV or header:NAME=ENV"
        );
    }

    if let Some(file) = &req.secrets_file {
        ensure!(
            matches!(catalog["backend"].as_str(), Some("openapi" | "mcp")),
            "--secrets-file applies to HTTP and MCP clients"
        );
        // Store a path relative to the home directory, so the contract names no user.
        let full = fs::canonicalize(crate::core::secrets::expand(file))?;
        let home = crate::core::storage::user_home_dir().and_then(|h| h.canonicalize().ok());
        catalog["secrets_file"] = match home.as_deref().and_then(|h| full.strip_prefix(h).ok()) {
            Some(rest) => json!(format!("~/{}", rest.to_string_lossy().replace('\\', "/"))),
            None => json!(full),
        };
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
    if let Some(file) = &req.evidence {
        use sha2::{Digest, Sha256};
        catalog["evidence_sha256"] = json!(format!("{:x}", Sha256::digest(read(file)?)));
    }
    catalog["name"] = json!(name);

    ensure!(
        kind == Kind::Update || catalog["binary"] != name && catalog["profile"]["command"] != name,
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
        let mut flags = serde_json::Map::new();
        let mut add = |name: &str, target: String, nested: bool| {
            let ascii: String = name
                .replace('<', " lt ")
                .replace('>', " gt ")
                .chars()
                .map(|c| if c.is_ascii() { c } else { ' ' })
                .collect();
            let mut flag = ascii.to_kebab_case();
            if flag.is_empty() {
                flag = "param".into();
            }
            if RESERVED_FLAGS.contains(&flag.as_str()) {
                flag = format!("arg-{flag}");
            }
            if nested && flags.contains_key(&flag) {
                flag = format!("body-{flag}");
            }
            let base = flag.clone();
            let mut n = 2;
            while flags.contains_key(&flag) {
                flag = format!("{base}-{n}");
                n += 1;
            }
            flags.insert(flag, json!(target));
        };
        let props = op["input_schema"]["properties"].as_object();
        for param in props.into_iter().flatten().map(|(k, _)| k) {
            add(param, param.clone(), false);
        }
        // Expose the fields of a JSON body as flags of their own.
        if op["locations"]["body"] == "body" {
            let mut fields = vec![];
            body_fields(
                &op["input_schema"],
                &op["input_schema"]["properties"]["body"],
                0,
                &mut fields,
            );
            for field in fields.into_iter().take(60) {
                let escaped = field.replace('~', "~0").replace('/', "~1");
                add(field, format!("/body/{escaped}"), true);
            }
        }
        for list in ["confirm_with", "read_with"] {
            for rule in op[list].as_array_mut().into_iter().flatten() {
                let Some(flag) = rule["flag"].as_str() else {
                    continue; // An update keeps rules that are already resolved.
                };
                let param = flags
                    .get(flag)
                    .cloned()
                    .with_context(|| format!("no option is called --{flag}"))?;
                *rule = match rule["value"].as_str() {
                    Some(value) => json!({"param": param, "value": value}),
                    None => param,
                };
            }
        }
        op["flags"] = Value::Object(flags);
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
    if let Some(dir) = bin.as_deref().and_then(Path::parent)
        && !crate::env::dir_is_on_path(dir)
    {
        warnings.push(json!(format!(
            "{} is not on PATH, so call the executable by its full path or add the directory",
            dir.display()
        )));
    }
    let mut backup = Backup::default();
    let build = Build {
        req: &req,
        kind,
        name: &name,
        source,
        output: &output,
        bin: bin.as_deref(),
    };
    let outcome = build.finish(catalog, script, report, &mut backup, &mut result);
    if outcome.is_err() {
        backup.undo();
    }
    outcome?;
    if let Some(dir) = &backup.dir {
        result["backup"] = json!(dir);
    }
    if !warnings.is_empty() {
        result["warnings"] = json!(warnings);
    }
    Ok(result)
}

struct Build<'a> {
    req: &'a Generate,
    kind: Kind,
    name: &'a str,
    source: &'a str,
    output: &'a Path,
    bin: Option<&'a Path>,
}

impl Build<'_> {
    fn mode(&self) -> Result<BuildMode> {
        match self.req.build_mode {
            BuildMode::Auto if crate::env::find_runtime_binary().is_some() => Ok(BuildMode::Pack),
            BuildMode::Auto if crate::env::find_executable(&["cargo"]).is_some() => {
                Ok(BuildMode::Compile)
            }
            BuildMode::Auto => Err(TypedError(crate::env::missing_dependency_error(
                "runtime",
                "RUNTIME_AND_COMPILER_MISSING",
                "building a standalone native CLI executable (neither precompiled cli-craft-runtime nor Rust/Cargo was found)",
            ))
            .into()),
            chosen => Ok(chosen),
        }
    }

    /// Pack and check in a temporary directory. Nothing is published until this passes.
    fn pack(
        &self,
        stage: &Path,
        catalog: &Value,
        script: Option<String>,
        result: &mut Value,
    ) -> Result<PathBuf> {
        let (runtime, found_in) = crate::env::find_runtime_binary().ok_or_else(|| {
            TypedError(crate::env::missing_dependency_error(
                "runtime",
                "RUNTIME_NOT_FOUND",
                "packing a standalone native CLI without Rust (--build-mode pack)",
            ))
        })?;
        result["runtime_source"] = json!(found_in);
        let adapter = if catalog["backend"] == "blender" {
            Some(include_str!("../../templates/native/blender.py").to_string())
        } else {
            script
        };

        let version = if self.kind == Kind::Update {
            update::package_version(Path::new(self.source))
        } else if self.req.replace {
            update::package_version(self.output)
        } else {
            None
        };
        let bundle =
            pack::PackedBundle::new(self.name, catalog.clone(), adapter).with_version(version);
        let staged = stage.join(format!("{}{}", self.name, std::env::consts::EXE_SUFFIX));
        match self.req.bundle {
            BundleFormat::Single => pack::write_single_binary(&runtime, &staged, &bundle)?,
            BundleFormat::Sidecar => {
                pack::write_sidecar_bundle(&runtime, &staged, &bundle)?;
            }
        }
        emit::verify_packed_binary(&staged, self.name, catalog)?;
        Ok(staged)
    }

    fn finish(
        &self,
        mut catalog: Value,
        script: Option<String>,
        report: Value,
        backup: &mut Backup,
        result: &mut Value,
    ) -> Result<()> {
        let req = self.req;
        let wants_binary = req.check || req.install || req.verify;
        let stage = tempfile::tempdir()?;
        let mut artifact = None;
        if self.kind == Kind::Update {
            let staged = update::stage(
                Path::new(self.source),
                self.output,
                &mut catalog,
                req.inventory.as_ref().map(|_| &report),
                result,
            )?;
            if wants_binary {
                let mut mode = self.mode()?;
                if staged.customized && mode == BuildMode::Pack {
                    // A packed runtime would ignore the edits and approve code that never ran.
                    ensure!(
                        req.build_mode == BuildMode::Auto
                            && crate::env::find_executable(&["cargo"]).is_some(),
                        "this project has edited engine files ({}). Only --build-mode compile includes them, and it needs Rust. The staged copy is in {}",
                        result["customized_files"],
                        self.output.display()
                    );
                    mode = BuildMode::Compile;
                }
                if mode == BuildMode::Pack {
                    let adapter = self.output.join("src/adapter.txt");
                    let adapter = adapter
                        .is_file()
                        .then(|| fs::read_to_string(adapter))
                        .transpose()?;
                    artifact = Some((mode, self.pack(stage.path(), &catalog, adapter, result)?));
                } else {
                    artifact = Some((mode, self.compile()?));
                }
            }
        } else {
            let mode = wants_binary.then(|| self.mode()).transpose()?;
            if mode == Some(BuildMode::Pack) {
                let staged = self.pack(stage.path(), &catalog, script.clone(), result)?;
                artifact = Some((BuildMode::Pack, staged));
            }
            let mut private = None;
            if self.output.exists() {
                let saved = backup.dir(self.output, self.name)?.join("project");
                fs::rename(self.output, &saved)
                    .context("cannot move the previous project to the backup")?;
                private = fs::metadata(&saved).ok().map(|m| m.permissions());
                backup.project = Some((self.output.to_path_buf(), saved));
            }

            emit::publish(self.output, self.name, &catalog, script, &report)?;
            if let Some(mode) = private {
                let _ = fs::set_permissions(self.output, mode);
            }
            if let Some((_, old)) = &backup.project {
                let kept = update::carry_over(old, self.output)?;

                if !kept.is_empty() {
                    result["kept_files"] = json!(kept);
                }
                if update::predates_guide_records(old) {
                    result["review_required"] = json!([
                        "SKILL.md, README.md and TEST.md come from an earlier version and were kept. Update what they say about --yes, destructive and schema"
                    ]);
                }
            }
            if mode == Some(BuildMode::Compile) {
                artifact = Some((BuildMode::Compile, self.compile()?));
            }
        }
        let Some((mode, artifact)) = artifact else {
            return Ok(());
        };
        result["build_mode"] = json!(mode.as_str());
        result["zero_install"] = json!(mode == BuildMode::Pack);
        result["offline_checks"] = json!(true);
        result["checked"] = json!(true);
        if req.verify {
            result["verified"] = json!(coverage::verify(
                &artifact,
                self.output,
                req.inventory.as_deref().context("missing inventory")?,
                report,
                req.strict
            )?);
        }
        if let Some(dest) = self.bin {
            self.install(&artifact, dest, mode, backup, result)?;
        }
        Ok(())
    }

    fn compile(&self) -> Result<PathBuf> {
        if crate::env::find_executable(&["cargo"]).is_none() {
            return Err(TypedError(crate::env::missing_dependency_error(
                "rust",
                "RUST_NOT_FOUND",
                "compiling custom Rust source (--build-mode compile)",
            ))
            .into());
        }
        emit::build(self.output, self.name)
            .with_context(|| format!("project saved in {}", self.output.display()))
    }

    fn install(
        &self,
        artifact: &Path,
        dest: &Path,
        mode: BuildMode,
        backup: &mut Backup,
        result: &mut Value,
    ) -> Result<()> {
        let old_sidecar = pack::sidecar_path_for(dest)?;
        if self.req.replace && dest.is_file() {
            let dir = backup.dir(self.output, self.name)?;
            for file in [dest, &old_sidecar] {
                if file.is_file() {
                    fs::copy(
                        file,
                        dir.join(file.file_name().context("missing file name")?),
                    )?;
                }
            }
        }
        if mode == BuildMode::Pack && self.req.bundle == BundleFormat::Sidecar {
            emit::install_data(
                &pack::sidecar_path_for(artifact)?,
                &old_sidecar,
                self.req.replace,
            )?;
            result["sidecar_bundle"] = json!(old_sidecar);
        }
        emit::install(artifact, dest, self.req.replace)?;
        if self.req.replace && self.req.bundle == BundleFormat::Single && old_sidecar.is_file() {
            fs::remove_file(&old_sidecar)?;
        }
        Ok(())
    }
}

/// Top-level fields of a JSON body, through shared types and `allOf`.
fn body_fields<'a>(root: &'a Value, node: &'a Value, depth: u8, out: &mut Vec<&'a String>) {
    if depth > 6 {
        return;
    }
    for name in node["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
    {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    if let Some(name) = node["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix("#/$defs/"))
    {
        body_fields(root, &root["$defs"][name], depth + 1, out);
    }
    for part in node["allOf"].as_array().into_iter().flatten() {
        body_fields(root, part, depth + 1, out);
    }
}

/// Options of the generated program itself. A parameter with the same name gets a prefix.
const RESERVED_FLAGS: &[&str] = &[
    "json",
    "format",
    "help",
    "version",
    "verbose",
    "quiet",
    "full",
    "fields",
    "max-bytes",
    "dry-run",
    "describe",
    "params",
    "base-url",
    "auth-env",
    "allow-insecure-http",
    "stdin",
    "no-input",
    "page-size",
    "offset",
    "yes",
    "native",
    "deadline-ms",
    "capture-bytes",
    "items-path",
    "credential-env",
    "result-file",
    "http-header",
    "trust-base-url",
    "show-secrets",
    "unwrap",
    "keep-session",
];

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

/// Record a rule such as "job --cancel" or "sitemaps --action=get". The options get their final
/// names later, so keep the flag for now. False when the name has no option.
fn by_parameter(commands: &mut [Value], name: &str, list: &str) -> Result<bool> {
    let Some((command, option)) = name.split_once(" --") else {
        return Ok(false);
    };
    let op = select(commands, command)?;
    let rule = match option.split_once('=') {
        Some((flag, value)) => json!({"flag": flag, "value": value}),
        None => json!({ "flag": option }),
    };
    let mut rules = op[list].as_array().cloned().unwrap_or_default();
    rules.push(rule);
    op[list] = json!(rules);
    Ok(true)
}

/// One line of at most 160 characters, cut between words.
fn summary(value: &Value) -> String {
    let text = value.as_str().unwrap_or("");
    let line = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= 160 {
        return line;
    }
    let head: String = line.chars().take(159).collect();
    let cut = head.rfind(' ').filter(|n| *n > 80).unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end_matches([' ', ',', ';', ':']))
}

/// Keep the complete text when the summary leaves something out.
fn describe(entry: &mut Value, text: &Value) {
    let text = text.as_str().unwrap_or("").trim();
    let words = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    if words(text) != words(entry["summary"].as_str().unwrap_or("")) {
        let kept: String = text
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .take(4000)
            .collect();
        entry["description"] = json!(kept);
    }
}
