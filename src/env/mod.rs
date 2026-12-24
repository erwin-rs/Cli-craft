use std::env;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use serde_json::{Value, json};

use crate::core::error::AppError;
use crate::core::storage::{XdgPaths, default_bin_dir, default_projects_dir, local_tools_dir};

pub const REA_REPO_URL: &str = "https://github.com/morluto/rea";
/// Reviewed REA release. A pinned version keeps `npx` from running code published later.
pub const REA_PACKAGE: &str = "rea-agents@7.2.0";

/// Package that `npx` runs. Set CLI_CRAFT_REA_PACKAGE to choose another reviewed version.
#[must_use]
pub fn rea_package() -> String {
    env::var("CLI_CRAFT_REA_PACKAGE")
        .ok()
        .filter(|p| p.starts_with("rea-agents@") && !p.chars().any(char::is_whitespace))
        .unwrap_or_else(|| REA_PACKAGE.to_owned())
}
pub const CLI_CRAFT_RELEASES_URL: &str = "https://github.com/erwin-rs/Cli-craft/releases/latest";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum EnvScope {
    /// Inspect zero-install readiness plus all optional external tools
    #[default]
    All,
    /// Zero-compiler native binary packing (default, zero external dependencies)
    Pack,
    /// Compiling custom Rust source projects (--build-mode compile)
    Compile,
    /// Reverse engineering apps, websites, or binaries with REA (https://github.com/morluto/rea)
    Rea,
    /// Running Python script adapters
    Python,
    /// Running Node.js script adapters
    Node,
    /// Git repository fallback operations
    Git,
}

impl EnvScope {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Pack => "pack",
            Self::Compile => "compile",
            Self::Rea => "rea",
            Self::Python => "python",
            Self::Node => "node",
            Self::Git => "git",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaInvocation {
    /// Direct `rea` executable (`CLI_CRAFT_REA_BIN` or `rea` on PATH / local tools)
    Binary(PathBuf),
    /// Node.js `npx` runner invoking `npx -y rea-agents@7.2.0` on demand
    Npx(PathBuf),
}

impl ReaInvocation {
    #[must_use]
    pub fn display_mode(&self) -> &'static str {
        match self {
            Self::Binary(_) => "rea",
            Self::Npx(_) => "npx rea-agents",
        }
    }

    #[must_use]
    pub fn program_path(&self) -> &Path {
        match self {
            Self::Binary(p) | Self::Npx(p) => p,
        }
    }
}

/// Locate the precompiled `cli-craft-runtime` binary used for zero-compiler native CLI packing.
#[must_use]
pub fn find_runtime_binary() -> Option<(PathBuf, &'static str)> {
    let runtime_name = format!("cli-craft-runtime{}", env::consts::EXE_SUFFIX);

    if let Some(raw) = env::var_os("CLI_CRAFT_RUNTIME_BIN").filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Some((candidate, "env"));
        }
    }

    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&runtime_name);
        if sibling.is_file() {
            return Some((sibling, "sibling"));
        }
        // During `cargo test`, test binaries live under `target/debug/deps/`.
        if let Some(parent) = dir.parent() {
            let parent_candidate = parent.join(&runtime_name);
            if parent_candidate.is_file() {
                return Some((parent_candidate, "cargo_target"));
            }
        }
    }

    if let Some(bin_dir) = default_bin_dir() {
        let candidate = bin_dir.join(&runtime_name);
        if candidate.is_file() {
            return Some((candidate, "bin_dir"));
        }
    }

    let data_candidate = XdgPaths::resolve()
        .data_dir
        .join("runtime")
        .join(&runtime_name);
    if data_candidate.is_file() {
        return Some((data_candidate, "data_dir"));
    }

    let local_candidate = local_tools_dir().join(&runtime_name);
    if local_candidate.is_file() {
        return Some((local_candidate, "local_tools"));
    }

    find_on_path(&["cli-craft-runtime"]).map(|p| (p, "path"))
}

/// Locate an executable across project-local/temporary tool folders first, then OS `PATH`.
#[must_use]
pub fn find_executable(names: &[&str]) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();

    // 1. Project-local tools, only when the user already runs Cli-craft from that directory.
    if let Some(dir) = project_tools_dir().filter(|d| is_trusted_tools_dir(d)) {
        push_tool_subdirs(&mut search_dirs, &dir);
    }

    // 2. User-configured or data-dir local tools directory
    let user_tools = local_tools_dir();
    push_tool_subdirs(&mut search_dirs, &user_tools);

    for dir in &search_dirs {
        if let Some(found) = find_in_dir(dir, names) {
            return Some(found);
        }
    }

    find_on_path(names)
}

fn project_tools_dir() -> Option<PathBuf> {
    env::current_dir().ok().map(|d| d.join(".cli-craft-tools"))
}

/// A repository can ship its own `.cli-craft-tools`. Running programs from it would let any
/// cloned project execute code, so presence alone is not enough.
fn is_trusted_tools_dir(dir: &Path) -> bool {
    let Ok(dir) = dir.canonicalize() else {
        return false;
    };
    let runs_from_here = env::current_exe()
        .and_then(|exe| exe.canonicalize())
        .is_ok_and(|exe| exe.starts_with(&dir));
    runs_from_here
        || env::var_os("CLI_CRAFT_TOOLS_DIR")
            .and_then(|v| PathBuf::from(v).canonicalize().ok())
            .is_some_and(|chosen| chosen.starts_with(&dir) || dir.starts_with(&chosen))
}

fn push_tool_subdirs(out: &mut Vec<PathBuf>, root: &Path) {
    if !root.is_dir() {
        return;
    }
    out.push(root.to_path_buf());
    for sub in [
        "bin",
        "node",
        "node/bin",
        "cargo/bin",
        "python",
        "python/Scripts",
        "rea/bin",
    ] {
        let d = root.join(sub);
        if d.is_dir() {
            out.push(d);
        }
    }
}

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        if let Some(found) = find_in_dir(&dir, names) {
            return Some(found);
        }
    }
    None
}

fn find_in_dir(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    #[cfg(windows)]
    let exts: Vec<String> = env::var("PATHEXT")
        .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string())
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();

    for name in names {
        let direct = dir.join(name);
        if is_runnable_file(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        {
            let lower = name.to_ascii_lowercase();
            let has_ext = exts.iter().any(|e| lower.ends_with(e));
            if !has_ext {
                for ext in &exts {
                    let with_ext = dir.join(format!("{name}{ext}"));
                    if is_runnable_file(&with_ext) {
                        return Some(with_ext);
                    }
                }
            }
        }
    }
    None
}

fn is_runnable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| (m.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Locate REA (`rea` binary directly, or `npx` to invoke `npx -y rea-agents@7.2.0`).
#[must_use]
pub fn find_rea_invocation() -> Option<ReaInvocation> {
    if let Some(raw) = env::var_os("CLI_CRAFT_REA_BIN").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(ReaInvocation::Binary(p));
        }
    }
    if let Some(rea) = find_executable(&["rea"]) {
        return Some(ReaInvocation::Binary(rea));
    }
    if let Some(npx) = find_executable(&["npx"]) {
        return Some(ReaInvocation::Npx(npx));
    }
    None
}

/// Build OS-tailored global and temporary/project-local installation instructions for a tool.
#[must_use]
pub fn install_guidance(tool: &str) -> Value {
    let os = env::consts::OS;
    match (tool, os) {
        ("runtime", "windows") => json!({
            "reference_url": CLI_CRAFT_RELEASES_URL,
            "global": "Download the matching cli-craft Windows .zip release (which includes both cli-craft.exe and cli-craft-runtime.exe) and run: pwsh -File install.ps1",
            "local_or_temp": "Extract cli-craft.exe and cli-craft-runtime.exe together into any project folder or %TEMP%\\cli-craft (or set CLI_CRAFT_RUNTIME_BIN=<path>\\cli-craft-runtime.exe).",
        }),
        ("runtime", _) => json!({
            "reference_url": CLI_CRAFT_RELEASES_URL,
            "global": "Download the matching cli-craft release archive (which includes both cli-craft and cli-craft-runtime) and run: sh install-local.sh",
            "local_or_temp": "Keep cli-craft and cli-craft-runtime side by side in any project folder or /tmp/cli-craft (or set CLI_CRAFT_RUNTIME_BIN=/path/to/cli-craft-runtime). When developing from source, run: cargo build --release --locked --bins",
        }),
        ("rea", "windows") => json!({
            "reference_url": REA_REPO_URL,
            "global": "winget install OpenJS.NodeJS.LTS  # then run REA on demand with: npx -y rea-agents@7.2.0 inspect-artifact <target> --json (or link https://github.com/morluto/rea)",
            "local_or_temp": "Download the official Node.js Windows x64 portable .zip from https://nodejs.org/dist/ into .cli-craft-tools\\node (or %TEMP%\\cli-craft-tools\\node), set CLI_CRAFT_TOOLS_DIR to that folder, and Cli-craft will auto-detect npx to run REA without any global install. Delete the folder when finished.",
        }),
        ("rea", "macos") => json!({
            "reference_url": REA_REPO_URL,
            "global": "brew install node  # then run REA on demand with: npx -y rea-agents@7.2.0 inspect-artifact <target> --json (https://github.com/morluto/rea)",
            "local_or_temp": "Extract an official Node.js tarball from https://nodejs.org/dist/ into ./.cli-craft-tools/node (or /tmp/cli-craft-tools/node) and set CLI_CRAFT_TOOLS_DIR to that folder. Cli-craft auto-detects npx there with zero global changes.",
        }),
        ("rea", _) => json!({
            "reference_url": REA_REPO_URL,
            "global": "Install Node.js LTS (e.g. via your package manager or nvm), then REA runs on demand via: npx -y rea-agents@7.2.0 inspect-artifact <target> --json (https://github.com/morluto/rea)",
            "local_or_temp": "Extract an official Node.js Linux tarball from https://nodejs.org/dist/ into ./.cli-craft-tools/node (or /tmp/cli-craft-tools/node) and set CLI_CRAFT_TOOLS_DIR to that folder. Cli-craft auto-detects npx there; remove the folder afterwards.",
        }),
        ("rust", "windows") => json!({
            "reference_url": "https://rustup.rs",
            "global": "winget install Rustlang.Rustup  # plus Visual Studio C++ Build Tools (Desktop development with C++)",
            "local_or_temp": "Set RUSTUP_HOME=.cli-craft-tools\\rustup and CARGO_HOME=.cli-craft-tools\\cargo (or under %TEMP%\\cli-craft-tools), run rustup-init.exe -y --no-modify-path, and delete that folder after building. Note: zero-compiler --build-mode pack avoids installing Rust completely.",
        }),
        ("rust", _) => json!({
            "reference_url": "https://rustup.rs",
            "global": "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y",
            "local_or_temp": "RUSTUP_HOME=\"$PWD/.cli-craft-tools/rustup\" CARGO_HOME=\"$PWD/.cli-craft-tools/cargo\" curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path  # remove .cli-craft-tools afterwards. Note: zero-compiler --build-mode pack avoids installing Rust completely.",
        }),
        ("c_compiler", "windows") => json!({
            "reference_url": "https://visualstudio.microsoft.com/visual-cpp-build-tools/",
            "global": "winget install Microsoft.VisualStudio.2022.BuildTools --override \"--quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended\"",
            "local_or_temp": "Use --build-mode pack (default) with precompiled cli-craft-runtime.exe so no C compiler or Visual Studio Build Tools are required at all.",
        }),
        ("c_compiler", "macos") => json!({
            "reference_url": "https://developer.apple.com/xcode/",
            "global": "xcode-select --install",
            "local_or_temp": "Use --build-mode pack (default) with precompiled cli-craft-runtime so no C compiler is required.",
        }),
        ("c_compiler", _) => json!({
            "reference_url": "https://gcc.gnu.org/",
            "global": "Install build-essential (Debian/Ubuntu), gcc (Fedora), or base-devel (Arch).",
            "local_or_temp": "Use --build-mode pack (default) with precompiled cli-craft-runtime so no C compiler is required.",
        }),
        ("node", "windows") => json!({
            "reference_url": "https://nodejs.org/",
            "global": "winget install OpenJS.NodeJS.LTS",
            "local_or_temp": "Extract the official Node.js Windows portable .zip into ./.cli-craft-tools/node (or %TEMP%\\cli-craft-tools\\node) and set CLI_CRAFT_TOOLS_DIR.",
        }),
        ("node", _) => json!({
            "reference_url": "https://nodejs.org/",
            "global": "Install Node.js LTS via brew, nvm, or your OS package manager.",
            "local_or_temp": "Extract the official Node.js tarball into ./.cli-craft-tools/node (or /tmp/cli-craft-tools/node) and set CLI_CRAFT_TOOLS_DIR.",
        }),
        ("python", "windows") => json!({
            "reference_url": "https://www.python.org/downloads/",
            "global": "winget install Python.Python.3.12",
            "local_or_temp": "Extract the official Python embeddable .zip into ./.cli-craft-tools/python (or %TEMP%\\cli-craft-tools\\python) and set CLI_CRAFT_TOOLS_DIR. Alternatively use a built-in PowerShell (.ps1) adapter with zero installs on Windows.",
        }),
        ("python", _) => json!({
            "reference_url": "https://www.python.org/downloads/",
            "global": "Install Python 3 via brew or your OS package manager.",
            "local_or_temp": "Use uv or a standalone python-build-standalone archive under ./.cli-craft-tools/python (or use a built-in .sh adapter with zero installs).",
        }),
        ("git", "windows") => json!({
            "reference_url": "https://git-scm.com/downloads/win",
            "global": "winget install Git.Git",
            "local_or_temp": "Public GitHub URLs work without Git via Cli-craft's built-in HTTPS tarball fetcher. If Git is strictly required (e.g. private SSH repos), extract PortableGit into ./.cli-craft-tools/bin.",
        }),
        ("git", _) => json!({
            "reference_url": "https://git-scm.com/",
            "global": "Install git via your OS package manager or xcode-select --install.",
            "local_or_temp": "Public GitHub URLs work without Git via Cli-craft's built-in HTTPS tarball fetcher.",
        }),
        _ => json!({
            "reference_url": CLI_CRAFT_RELEASES_URL,
            "global": format!("Install {tool} using your OS package manager."),
            "local_or_temp": format!("Place a portable {tool} binary in ./.cli-craft-tools/bin or set CLI_CRAFT_TOOLS_DIR."),
        }),
    }
}

/// Construct a transparent, actionable RFC 9457 error when a strictly required tool is missing.
#[must_use]
pub fn missing_dependency_error(tool: &str, code: &str, strictly_required_for: &str) -> AppError {
    let guidance = install_guidance(tool);
    let global_cmd = guidance["global"].as_str().unwrap_or_default();
    let local_cmd = guidance["local_or_temp"].as_str().unwrap_or_default();
    AppError::not_found(
        code,
        format!("Missing required tool '{tool}' for: {strictly_required_for}"),
        format!(
            "Notify the user that '{tool}' is strictly required for this task. Offer either (1) global install: {global_cmd} OR (2) temporary/project-local install: {local_cmd}"
        ),
    )
    .with_details(json!({
        "missing_tool": tool,
        "platform": env::consts::OS,
        "arch": env::consts::ARCH,
        "strictly_required_for": strictly_required_for,
        "install_options": guidance,
        "local_tools_dir": local_tools_dir().to_string_lossy(),
    }))
    .with_next_actions(vec![format!("cli-craft env check --for {tool} --json")])
}

pub(crate) fn dir_is_on_path(target: &Path) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    let target_canon = target
        .canonicalize()
        .unwrap_or_else(|_| target.to_path_buf());
    env::split_paths(&path_var).any(|entry| {
        let entry_canon = entry.canonicalize().unwrap_or(entry);
        #[cfg(windows)]
        {
            entry_canon
                .to_string_lossy()
                .eq_ignore_ascii_case(&target_canon.to_string_lossy())
        }
        #[cfg(not(windows))]
        {
            entry_canon == target_canon
        }
    })
}

/// Inspect native-first readiness and optional external tools for the requested scope.
pub fn cmd_check(scope: EnvScope, strict: bool) -> Result<Value, AppError> {
    let paths = XdgPaths::resolve();
    let bin_dir = default_bin_dir();
    let projects_dir = default_projects_dir();
    let tools_dir = local_tools_dir();

    let runtime = find_runtime_binary();
    let rea = find_rea_invocation();
    let node = find_executable(&["node"]);
    let cargo = find_executable(&["cargo"]);
    let rustc = find_executable(&["rustc"]);
    let c_compiler = find_executable(&["cc", "clang", "gcc", "cl", "lld-link"]);
    let python = find_executable(&["python3", "python", "py"]);
    let git = find_executable(&["git"]);
    let native_shell = if cfg!(windows) {
        find_executable(&["pwsh", "powershell"])
    } else {
        find_executable(&["sh"])
    };

    let runtime_available = runtime.is_some();
    let rust_available = cargo.is_some() && rustc.is_some();
    let rea_available = rea.is_some();

    let default_build_mode = if runtime_available {
        "pack"
    } else if rust_available {
        "compile"
    } else {
        "missing_runtime"
    };

    let mut tools = vec![
        json!({
            "id": "runtime",
            "available": runtime_available,
            "source": runtime.as_ref().map(|(_, src)| *src),
            "resolved_path": runtime.as_ref().map(|(p, _)| p.to_string_lossy().into_owned()),
            "required_for": "Zero-compiler native CLI packing (--build-mode pack, default). Shipped inside Cli-craft release archives alongside cli-craft.",
            "install_options": install_guidance("runtime"),
        }),
        json!({
            "id": "native_shell",
            "available": native_shell.is_some(),
            "resolved_path": native_shell.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "required_for": "Built-in OS scripting adapters (.ps1 on Windows, .sh on Linux/macOS) with zero external installs.",
        }),
        json!({
            "id": "rea",
            "available": rea_available,
            "invocation": rea.as_ref().map(ReaInvocation::display_mode),
            "resolved_path": rea.as_ref().map(|r| r.program_path().to_string_lossy().into_owned()),
            "required_for": "Optional. Strictly required ONLY when reverse engineering apps, websites, or binaries without a public CLI or API via REA (https://github.com/morluto/rea).",
            "install_options": install_guidance("rea"),
        }),
        json!({
            "id": "rust",
            "available": rust_available,
            "resolved_path": cargo.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "required_for": "Optional. Not needed for zero-compiler native packing. Strictly required ONLY when compiling custom Rust source projects (--build-mode compile).",
            "install_options": install_guidance("rust"),
        }),
        json!({
            "id": "c_compiler",
            "available": c_compiler.is_some(),
            "resolved_path": c_compiler.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "required_for": "Optional. Strictly required ONLY alongside Rust when compiling native TLS (`ring`) from source (--build-mode compile).",
            "install_options": install_guidance("c_compiler"),
        }),
        json!({
            "id": "node",
            "available": node.is_some(),
            "resolved_path": node.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "required_for": "Optional. Strictly required ONLY for Node (.js) script adapters or invoking REA via `npx -y rea-agents@7.2.0`.",
            "install_options": install_guidance("node"),
        }),
        json!({
            "id": "python",
            "available": python.is_some(),
            "resolved_path": python.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "required_for": "Optional. Strictly required ONLY for Python (.py) script adapters or Python-based MCP servers.",
            "install_options": install_guidance("python"),
        }),
        json!({
            "id": "git",
            "available": git.is_some(),
            "resolved_path": git.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "required_for": "Optional. Public GitHub repositories are fetched natively over HTTPS without Git. Required only for private/SSH clones or wrapping `git` itself.",
            "install_options": install_guidance("git"),
        }),
    ];

    let required_ids: &[&str] = match scope {
        EnvScope::All => &["runtime"],
        EnvScope::Pack => &["runtime"],
        EnvScope::Compile => &["rust", "c_compiler"],
        EnvScope::Rea => &["rea"],
        EnvScope::Python => &["python"],
        EnvScope::Node => &["node"],
        EnvScope::Git => &["git"],
    };

    let missing_required: Vec<Value> = required_ids
        .iter()
        .filter_map(|id| {
            tools
                .iter()
                .find(|t| t["id"] == *id && t["available"] == false)
                .cloned()
        })
        .collect();

    if scope != EnvScope::All {
        tools.retain(|t| {
            let id = t["id"].as_str().unwrap_or_default();
            required_ids.contains(&id)
                || (scope == EnvScope::Rea && id == "node")
                || (scope == EnvScope::Compile && id == "runtime")
        });
    }

    let ready = missing_required.is_empty()
        || (scope == EnvScope::All && (runtime_available || rust_available));

    if strict && !ready {
        let first = missing_required
            .first()
            .and_then(|t| t["id"].as_str())
            .unwrap_or("runtime");
        let reason = missing_required
            .first()
            .and_then(|t| t["required_for"].as_str())
            .unwrap_or("requested workflow");
        return Err(missing_dependency_error(
            first,
            "MISSING_REQUIRED_DEPENDENCY",
            reason,
        ));
    }

    let ignored_tools = project_tools_dir()
        .filter(|d| d.is_dir() && !is_trusted_tools_dir(d))
        .map(|d| {
            json!({
                "path": d.to_string_lossy(),
                "reason": "Programs inside the current directory are not trusted by default. Set CLI_CRAFT_TOOLS_DIR to this path if you put them there.",
            })
        });
    let bin_in_path = bin_dir.as_deref().is_some_and(dir_is_on_path);

    Ok(json!({
        "platform": env::consts::OS,
        "arch": env::consts::ARCH,
        "scope": scope.as_str(),
        "ready": ready,
        "zero_install_ready": runtime_available,
        "default_build_mode": default_build_mode,
        "rea_repo": REA_REPO_URL,
        "paths": {
            "bin_dir": bin_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "bin_dir_in_path": bin_in_path,
            "projects_dir": projects_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "local_tools_dir": tools_dir.to_string_lossy().into_owned(),
            "config_dir": paths.config_dir.to_string_lossy().into_owned(),
            "data_dir": paths.data_dir.to_string_lossy().into_owned(),
            "state_dir": paths.state_dir.to_string_lossy().into_owned(),
            "cache_dir": paths.cache_dir.to_string_lossy().into_owned(),
            "runtime_dir": paths.runtime_dir.to_string_lossy().into_owned(),
        },
        "missing_required": missing_required,
        "ignored_tools_dir": ignored_tools,
        "rea_package": rea_package(),
        "tools": tools,
        "dependency_policy": "Cli-craft builds standalone native CLIs without installing Rust, C compilers, Git, Node, or Python when cli-craft-runtime is present. External tools are requested only when strictly required (e.g. Node.js for REA reverse engineering, or Rust for custom compiled Rust source) and may be installed globally or temporarily inside a project-local/temp folder.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_check_returns_structured_cross_platform_report() {
        let report = cmd_check(EnvScope::All, false).expect("env check succeeds");
        assert_eq!(report["platform"], env::consts::OS);
        assert_eq!(report["arch"], env::consts::ARCH);
        assert_eq!(report["rea_repo"], REA_REPO_URL);
        assert!(report["tools"].as_array().is_some_and(|t| t.len() >= 6));
        assert!(report["paths"]["local_tools_dir"].is_string());
    }

    #[test]
    fn install_guidance_provides_both_global_and_local_or_temp() {
        for tool in [
            "runtime",
            "rea",
            "rust",
            "c_compiler",
            "node",
            "python",
            "git",
        ] {
            let g = install_guidance(tool);
            assert!(
                g["global"].as_str().is_some_and(|s| !s.is_empty()),
                "missing global guidance for {tool}"
            );
            assert!(
                g["local_or_temp"].as_str().is_some_and(|s| !s.is_empty()),
                "missing local_or_temp guidance for {tool}"
            );
            assert!(
                g["reference_url"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("https://")),
                "missing reference_url for {tool}"
            );
        }
    }

    #[test]
    fn missing_dependency_error_includes_install_options() {
        let err = missing_dependency_error("rea", "REA_NOT_FOUND", "reverse engineering");
        assert_eq!(err.code, "REA_NOT_FOUND");
        assert_eq!(err.exit_code.as_i32(), 6);
        assert_eq!(err.details["missing_tool"], "rea");
        assert_eq!(
            err.details["install_options"]["reference_url"],
            REA_REPO_URL
        );
    }
}
