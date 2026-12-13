//! Build an independent package. Descriptors are data, never source fragments.
mod coverage;
mod research;
pub use research::{Research, research};
mod discover;
mod emit;
mod openapi;

use crate::core::error::AppError;
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use heck::ToKebabCase;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq)]
pub enum Kind {
    Openapi,
    Mcp,
    App,
    Cli,
    Repo,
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
    /// Installation directory (defaults to ~/.local/bin)
    #[arg(long, requires = "install")]
    bin_dir: Option<PathBuf>,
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
    /// Embed a reviewed Python or Node adapter for an app manifest
    #[arg(long)]
    script: Option<PathBuf>,
    /// Record the SHA-256 of local research evidence alongside a reviewed adapter
    #[arg(long)]
    evidence: Option<PathBuf>,
}

fn read(path: &Path) -> Result<Vec<u8>> {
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
        AppError::validation(
            "GENERATION_FAILED",
            format!("{e:#}"),
            "Check the input, choose unused output paths and consult cli-craft generate --help.",
        )
    })
}

fn generate(req: Generate, dry: bool) -> Result<Value> {
    let inputs = [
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
    let name = req.name.clone().unwrap_or_else(|| format!("{stem}-cli"));
    ensure!(
        valid_name(&name),
        "invalid executable name, use lowercase ASCII letters, digits and hyphens starting with a letter"
    );
    let output = match &req.output {
        Some(path) => path.clone(),
        None => PathBuf::from(std::env::var_os("HOME").context("set HOME or --output")?)
            .join("cli-projects")
            .join(&name),
    };
    ensure!(
        !output.try_exists()? && !output.is_symlink(),
        "project already exists: {}",
        output.display()
    );
    let bin = if req.install {
        let dir = match &req.bin_dir {
            Some(d) => d.clone(),
            None => PathBuf::from(std::env::var_os("HOME").context("set HOME or --bin-dir")?)
                .join(".local/bin"),
        };
        let dest = dir.join(&name);
        ensure!(
            !dest.try_exists()? && !dest.is_symlink(),
            "executable already exists: {}",
            dest.display()
        );
        Some(dest)
    } else {
        None
    };
    let mut result =
        json!({"name":name,"project":output,"executable":bin,"dry_run":dry,"checked":false});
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
    let mut catalog = if let Some(path) = &req.adapter {
        discover::app(document(path)?)?
    } else {
        match kind {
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
    let script = if let Some(path) = &req.script {
        ensure!(
            catalog["backend"] == "app",
            "--script requires a local app manifest"
        );
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .context("expected .py or .js")?;
        ensure!(
            (ext == "py" && catalog["binary"] == "python3")
                || (ext == "js" && catalog["binary"] == "node"),
            "use python3 with .py or node with .js"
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
                        | "help"
                        | "version"
                        | "fields"
                        | "max-bytes"
                        | "dry-run"
                        | "describe"
                        | "params"
                        | "base-url"
                        | "auth-env"
                        | "stdin"
                        | "no-input"
                        | "page-size"
                        | "offset"
                        | "yes"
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
    let report = coverage::plan(&catalog, req.inventory.as_deref())?;
    result["gaps"] = json!(
        report["capabilities"]
            .as_array()
            .context("coverage")?
            .iter()
            .filter(|r| r["status"] == "gap")
            .count()
    );
    result["verified"] = json!(0);
    emit::publish(&output, &name, &catalog, script, &report)?;
    if req.check || req.install || req.verify {
        let artifact = emit::build(&output, &name)
            .with_context(|| format!("project saved in {}", output.display()))?;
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
    Ok(result)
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
