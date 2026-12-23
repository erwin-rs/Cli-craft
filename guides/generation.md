# Generation & Reverse-Engineering Reference (Cli-craft 0.5)

This guide covers Cli-craft `0.5.0` across **Windows, macOS, and Linux**.

By default, Cli-craft uses **zero-compiler native packing** (`--build-mode auto` / `pack`) powered by the prebuilt `cli-craft-runtime` binary shipped alongside `cli-craft`. You do **not** need Rust, a C compiler, Git, Node.js, or Python installed to build, test, and install standalone native CLIs. External tools are requested only when strictly required for a specific workflow — and `cli-craft env check --for <tool> --json` gives both **global** and **temporary / project-local** (`.cli-craft-tools/` or temp folder) install options.

## Check your environment

```sh
cli-craft env check --json
cli-craft env check --for rea --json      # only needed for REA reverse engineering
cli-craft env check --for compile --json  # only needed when compiling custom Rust source
```

## The standalone output boundary

```text
~/cli-projects/NAME/                (%USERPROFILE%\cli-projects\NAME on Windows)
  commands.json                     editable CLI contract
  SKILL.md                          target-specific agent instructions
  coverage.json                     mapped, verified, failed and gap capabilities
  Cargo.toml, Cargo.lock, src/      auditable standalone Rust source (for optional --build-mode compile)
  README.md, TEST.md, LICENSE, NOTICE

~/.local/bin/NAME                   (%LOCALAPPDATA%\cli-craft\bin\NAME.exe on Windows)
```

### Build modes & bundle formats

- **`--build-mode auto` (default)**: Packs a standalone native executable from `cli-craft-runtime` in `<100 ms` with zero compiler, runs built-in contract verification (`schema`, `--version`, `--help`, unknown-flag exit `2` + RFC 9457 stderr, descriptor checks) directly against the packed binary, and falls back to Rust compilation only if `cli-craft-runtime` is absent and `cargo` is installed.
- **`--build-mode pack`**: Strictly requires `cli-craft-runtime` (never invokes `cargo`).
  - **`--bundle single` (default)**: Single self-contained executable with a SHA-256 verified `CLICRAFT_PACK_V1` trailer (ad-hoc signed on macOS when `codesign` is present).
  - **`--bundle sidecar`**: Keeps the `cli-craft-runtime` executable byte-for-byte unmodified and writes `<name>.clicraft.json` right beside it (useful for strict Windows SmartScreen/AV policies or signed-binary environments).
- **`--build-mode compile`**: Compiles the emitted standalone Rust package using `cargo test --release --locked` and `cargo build --release --locked`. Use this when you have customized `src/main.rs` or `src/backend.rs` directly. If Rust/C toolchain is missing, Cli-craft notifies with global and temporary/project-local install instructions.

In every mode, the installed CLI runs completely independently after Cli-craft is removed. Existing output directories and installed executables are never overwritten.

## Research first & reverse engineering with REA (`morluto/rea`)

### 1. APIs: observe real behavior before reading docs

```sh
cli-craft research https://api.example.com/v1 \
  --observations examples/observations.json \
  --docs examples/petstore.json --output api-study
cli-craft generate api-study --inventory api-study/inventory.json \
  --name observed-pets --install
```

`research` supports authorized literal `--get /path` sampling (with `--auth-env`), imported sanitized `--observations`, and post-observation comparison against `--docs`. Only 2xx observed operations enter the HTTP draft; failed or docs-only operations remain visible as gaps.

### 2. Apps, websites, binaries, and games with NO CLI or public API (REA)

When a target has no CLI and no documented API, Cli-craft integrates with **[REA (Reverse Engineer Anything)](https://github.com/morluto/rea)** without copying or bundling REA's codebase:

```sh
# Built-in presets: artifact, javascript, desktop, contract, dotnet, jvm, apk, sqlite
cli-craft research ./my-app --rea artifact --output app-study
cli-craft research examples/scoreboard --rea javascript --output game-study

# Invoke ANY REA subcommand from https://github.com/morluto/rea
cli-craft research ./binary.exe --rea-cmd inspect-artifact --rea-arg --detail --rea-arg complete --output bin-study

# Combine REA analysis with live API observations in the SAME workspace
cli-craft research https://api.example.com \
  --rea-target ./desktop-app \
  --rea javascript \
  --observations ./captured.json \
  --output combined-study

# Or import REA JSON evidence already captured via REA MCP or `npx -y rea-agents@latest ... --json`
cli-craft research https://api.example.com --rea-evidence ./rea-output.json --output imported-study
```

Cli-craft automatically resolves REA in this order:
1. `CLI_CRAFT_REA_BIN`
2. `rea` in `.cli-craft-tools/`, `CLI_CRAFT_TOOLS_DIR`, or `PATH`
3. `npx -y rea-agents@latest` (uses Node.js on demand — no need to clone `morluto/rea`)

If neither `rea` nor `npx` is installed, Cli-craft returns `REA_NOT_FOUND` with OS-specific **global** and **temporary / project-local** Node.js setup instructions plus a link to `https://github.com/morluto/rea`.

## Integrations & adapters

### OpenAPI 3 & discovered HTTP APIs (zero external runtime dependencies)

```sh
cli-craft generate --openapi examples/petstore.json --name pet-demo --install
pet-demo pets list --limit 3 --dry-run
```

Supports path, query, header, and JSON body inputs, `securitySchemes`/`security` mapping (`--credential-env SCHEME=ENV` or `--header-env HEADER=ENV`), single-scheme `--auth-env NAME`, write confirmation gates (`POST`/`PUT`/`PATCH`/`DELETE` require `--yes` unless exempted with `--read-only-post`), cleartext HTTP guards, and tolerant skipping of unsupported operations (recorded as `gap` entries in `coverage.json`).

### Local apps & cross-platform script adapters

```sh
# Built-in OS scripts (ZERO external runtime installs!):
#   Windows: binary = "powershell" or "pwsh", --script adapter.ps1
#   Linux/macOS: binary = "sh", --script adapter.sh
# Cross-platform scripts (notified if interpreter is missing):
#   Python: binary = "python3" / "python" / "py", --script adapter.py (auto-falls back python3 -> python -> py -3)
#   Node.js: binary = "node", --script adapter.js

cli-craft generate --app examples/page-app.json --script examples/page-adapter.py --name web-reader --install
```

In script mode, JSON parameters are passed over `stdin` (avoiding OS argv length limits) and the command name is passed as the first argument (`sys.argv[1]` in Python, `process.argv[2]` in Node, `$args[0]` in PowerShell, `$1` in `sh`). Print JSON to `stdout` and exit non-zero on errors (codes `2/3/4/5/6` map to semantic exit codes).

### GitHub repositories (no `git` required)

```sh
cli-craft generate https://github.com/owner/repo --name my-tool --install
```

Public GitHub repositories are downloaded natively over HTTPS (`tar.gz` extracted in pure Rust with strict size and path-traversal guards) — **no `git` installation required**. Falls back to `git` only if HTTPS archive fetch fails and `git` is present.

### MCP servers, Blender, and existing CLIs

- **MCP**: `cli-craft generate --mcp profile.json --name notes --install` (independent stdio or Streamable HTTP client; `cli-craft mcp tools/call` also falls back cleanly to direct invocation on Windows).
- **Blender**: `cli-craft generate --app blender --install` (five typed scene/object/material/render commands).
- **Existing CLI**: `cli-craft generate --cli <exe> --name <name> --install` (subcommand discovery + `run --native -- ARGS` passthrough).

## Coverage, verification, and staged updates

- `--inventory FILE`: Reconciles emitted commands against every discovered/observed capability in `coverage.json`.
- `--verify`: Executes inventory checks against the real backend before installation.
- `--strict`: Blocks installation unless 100% of inventory entries pass verification.
- `--update OLD_DIR --output NEW_DIR`: Stages an update for a `0.4.x` or `0.5.0` project outside the original directory while preserving local adapters, version, and customizations.

Generated CLIs always support `--json`, `--format json|ndjson`, `--fields`, `--page-size`, `--offset`, `--items-path`, `--max-bytes`, `--capture-bytes`, `--result-file`, `--deadline-ms`, `--dry-run`, `--yes`, `OUTPUT_AFTER_SUCCESS` protection, automatic secret redaction, and RFC 9457 JSON errors on `stderr`.
