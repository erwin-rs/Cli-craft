---
name: cli-craft
description: Cross-platform native-first CLI builder (Windows, macOS, Linux). Build, verify, and install standalone native CLIs from scratch for APIs, apps, websites, binaries (using REA reverse engineering when no CLI/API exists), games, repositories, and MCP servers without requiring compilers up front.
---

# Build a standalone native CLI from scratch

Work only on the user's authorized target. The deliverable is an independent standalone executable (plus its auditable source project, `SKILL.md`, `coverage.json`, and `NOTICE`) that runs cleanly after Cli-craft is removed.

## 0. Native-first, zero-install setup (Windows, macOS, Linux)

1. Check if `cli-craft` is already installed (`cli-craft --version`). If not, download the prebuilt release archive containing **both** `cli-craft` and `cli-craft-runtime` using built-in OS tools — **do NOT ask the user to install Rust, a C compiler, Git, Node.js, or Python first**:
   - Windows (PowerShell): `scripts/get-cli-craft.ps1` (supports global `%LOCALAPPDATA%\cli-craft\bin`, `-Local`, or `-Temp`)
   - Linux/macOS (`curl`/`tar`): `scripts/get-cli-craft.sh` (supports `CLI_CRAFT_INSTALL_DIR` for global, project-local, or temp)
   - Full bootstrap instructions: `https://erwin-rs.github.io/Cli-craft/get-started.md`
2. Run `cli-craft env check --json`. Confirm `zero_install_ready: true` (`default_build_mode: "pack"`).
3. **Strict dependency policy**: Only when the target strictly requires an external tool (e.g., Node.js to run REA reverse engineering, Python/Node for a specific adapter, or Rust/C toolchain for `--build-mode compile`), inform the user clearly *why* it is needed and offer **both** a global install and a temporary/project-local install inside `.cli-craft-tools/` or a temp directory (use the exact OS commands returned by `cli-craft env check --for <tool> --json`).

## 1. Investigate real behavior first (and use REA when no CLI/API exists)

- **Targets with an observable API**: Start with authorized real responses (`cli-craft research ROOT --get /known-path --output study` or reviewed `--observations observations.json`), then compare docs afterwards with `--docs spec.json`. Keep secrets out of arguments, logs, and artifacts.
- **Targets WITHOUT a CLI or public API (desktop apps, Electron apps, websites, binaries, games, proprietary protocols)**:
  - Apply reverse engineering using **[REA (Reverse Engineer Anything)](https://github.com/morluto/rea)** — never guess undocumented endpoints or fake functionality.
  - Check REA readiness with `cli-craft env check --for rea --json` (uses `rea` on PATH, local `.cli-craft-tools`, or `npx -y rea-agents@latest` on demand without copying REA's repo).
  - Run `cli-craft research <target> --rea <artifact|javascript|desktop|contract|dotnet|jvm|apk|sqlite> --output study`, OR invoke any REA subcommand with `--rea-cmd <subcmd> [--rea-arg ...]`, OR import existing REA JSON output via `--rea-evidence <file>`.
  - Combine REA evidence with live API observations (`--get`, `--observations`, `--docs`) in the same workspace (`--rea-target <local-path>` when `target` is a URL).
  - Read `study/AGENT.md`, `study/research.json`, `study/rea.json` (including `limitations` and `unknowns`), and reconcile `study/inventory.json`.

## 2. Build the CLI from scratch

- Choose the narrowest zero-dependency runtime possible:
  - **Discovered HTTP/REST/OpenAPI API**: `cli-craft generate <study-or-spec> --name <name> --install` (pure native HTTP/TLS client inside the executable, zero external runtime dependencies!). Map auth env var names with `--credential-env SCHEME=ENV`.
  - **Local app / OS-native automation**: `cli-craft generate --app manifest.json [--script adapter.ps1|.sh|.py|.js] --name <name> --install`. Prefer direct native `argv[]` manifests, `.ps1` on Windows, or `.sh` on Linux/macOS to avoid extra runtime dependencies.
  - **MCP server**: `cli-craft generate --mcp <profile> --name <name> --install`.
  - **GitHub repository**: `cli-craft generate https://github.com/owner/repo --name <name> --install` (fetched over HTTPS natively without `git`).
  - **Custom Rust source (only when strictly needed)**: edit the emitted project and pass `--build-mode compile` (notifies clearly if Rust/C toolchain must be installed globally or temporarily).
- Use `--bundle single` (default, one self-contained native binary) or `--bundle sidecar` (untouched runtime binary + `<name>.clicraft.json`).
- Use `--inventory FILE --verify --strict --install` when testing against a real backend. Report `gap_details`, `offline_checks`, and `verified` separately. Never overwrite existing user files; stage updates with `cli-craft generate --update OLD_DIR --output NEW_DIR`.

## 3. Verify independence outside the project

Run the installed command in a clean directory without `cli-craft` on `PATH`. Verify `schema`, `--dry-run`, real returned data/artifacts, and error behavior. Report executable path, project path, `SKILL.md`, `build_mode`, `runtime_dependencies`, checked workflows, coverage, and remaining gaps. For follow-up work, invoke the installed CLI directly.
