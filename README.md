# Cli-craft

**Build standalone, native CLIs from scratch for any API, app, website, binary, game, or MCP server — on Windows, macOS, and Linux, without installing compilers or runtimes first.**

[Interactive site](https://erwin-rs.github.io/Cli-craft/) · [Quickstart (Zero-Install)](https://erwin-rs.github.io/Cli-craft/get-started.md) · [Builder skill](skills/cli-craft/SKILL.md) · [Generation reference](guides/generation.md) · [Guía en español](guides/01-empezar-desde-cero.md) · [Command reference](SKILL.md)

Cli-craft (`0.6.0`) is a **cross-platform, native-first CLI builder** for AI agents and developers. Give your coding agent this repository URL on a fresh Windows, macOS, or Linux machine:

1. **Zero-install native start**: Prebuilt release archives ship `cli-craft` together with `cli-craft-runtime` for Windows, macOS, and Linux. You can download, verify, build, test, and install standalone native CLIs **without installing Rust, a C compiler, Git, Node.js, or Python**.
2. **Build CLIs from scratch — even when no CLI or public API exists**: Observe real responses directly for APIs, or use **[REA (Reverse Engineer Anything)](https://github.com/morluto/rea)** to reverse-engineer apps, websites, Electron bundles, desktop programs, games, and binaries, uncover their endpoints/protocols/exports, and build a brand-new standalone CLI from that evidence.
3. **Explicit, honest dependency policy**: External tools (Node.js for REA reverse engineering, Rust + C toolchain for optional custom Rust compilation, Python/Node for specific adapters) are **never required up front**. When a specific target strictly requires one, `cli-craft env check` notifies you and offers both **global** and **temporary / project-local** installation (`.cli-craft-tools/` or temp dir).
4. **Independent output**: Every built CLI runs on its own after you remove Cli-craft — with typed flags, JSON / NDJSON output, RFC 9457 JSON errors, semantic exit codes (`0`–`6`), `--dry-run`, `--yes` write gates, `--fields`, `--max-bytes`, `--result-file`, `SKILL.md`, `coverage.json`, and an editable standalone Rust source project.

---

## Start in 30 seconds (no Rust, no C compiler, no Git)

### Windows (built-in PowerShell — Windows 10/11 out of the box)

```powershell
# Download verified prebuilt cli-craft.exe + cli-craft-runtime.exe
irm https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.ps1 -OutFile get-cli-craft.ps1
.\get-cli-craft.ps1 -AddToPath
# Prefer no global changes? Use: .\get-cli-craft.ps1 -Local  (or -Temp)

cli-craft env check --json
```

### Linux & macOS (built-in `curl` + `tar`)

```sh
curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.sh | sh
# For a project-local install, use this command instead
# curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.sh | CLI_CRAFT_INSTALL_DIR="$PWD/.cli-craft-tools/bin" sh

cli-craft env check --json
```

> Or pass this prompt directly to any terminal-capable AI agent (Antigravity, Claude, Codex, Cursor, ChatGPT):
>
> **Read https://erwin-rs.github.io/Cli-craft/get-started.md and set up Cli-craft natively on this OS without installing unnecessary dependencies. Then build and verify a standalone CLI for my target.**

---

## How Cli-craft builds a CLI from scratch

```text
  Target (API / Website / Desktop App / Binary / Game / MCP / Repo)
                                ↓
  Has observable API? ──Yes──▶  cli-craft research URL --get /path
         │
        No (closed app, undocumented web/desktop/binary)
         ↓
  Reverse-engineer with REA (https://github.com/morluto/rea)
  cli-craft research ./target --rea artifact|javascript|desktop|--rea-cmd ...
                                ↓
  Combine evidence + live observations → reconcile inventory.json
                                ↓
  cli-craft generate ... --install
    • Default (--build-mode auto/pack): packs standalone native executable
      in <100 ms with ZERO compiler + runs built-in contract checks
    • Optional (--build-mode compile): compiles custom edited Rust source
                                ↓
  Independent CLI (runs without Cli-craft) → real backend
```

### Example 1: Build a standalone CLI with zero compiler

```sh
cli-craft generate --openapi examples/petstore.json --name petstore --install
petstore schema --fields command
petstore pets list --limit 3 --dry-run
```

```json
{"dry_run":true,"command":"pets list","backend":"openapi","params":{"limit":3},"method":"GET","path":"/pets","url":"https://api.example.com/v1/pets?limit=3","auth":{"ready":true,"sent":false},"requires_confirmation":false,"native":false,"planned_actions":[{"op":"openapi","command":"pets list","method":"GET","path":"/pets"}]}
```

- **Default project directory**: `~/cli-projects/petstore` (Windows: `%USERPROFILE%\cli-projects\petstore`)
- **Default executable directory**: `~/.local/bin/petstore` (Windows: `%LOCALAPPDATA%\cli-craft\bin\petstore.exe`)
- **Zero-compiler pack formats**: `--bundle single` (default, one self-contained native binary with SHA-256 verified `CLICRAFT_PACK_V1` trailer) or `--bundle sidecar` (untouched runtime binary + sibling `<name>.clicraft.json`).
- **Real APIs**: `--openapi` takes a file or an HTTPS URL, in OpenAPI 3 or Swagger 2.0. A test builds the complete public descriptions of GitHub, Stripe, OpenAI, Discord, Twilio, Box, Asana, Spotify and Sentry on every change.
- **Writes ask first**: `POST`, `PUT`, `PATCH`, `DELETE` and MCP tools that do not declare themselves safe need `--yes`.

### Example 2: Discover an undocumented API from real responses first

```sh
cli-craft research https://api.example.com/v1 \
  --observations examples/observations.json \
  --docs examples/petstore.json --output study
cli-craft generate study --inventory study/inventory.json \
  --name observed-api --install
observed-api schema --fields command
```

Only operations confirmed by real 2xx responses enter the generated HTTP draft; docs-only and failing endpoints remain visible as gaps in `coverage.json`.

### Example 3: Reverse-engineer an app or binary with REA (`morluto/rea`)

When a program, website, Electron app, desktop software, game, or binary does not expose a CLI or public API, Cli-craft integrates directly with **[REA](https://github.com/morluto/rea)** — without bundling REA's codebase:

```sh
# Check if REA (`rea` or a pinned `npx rea-agents`) is ready; prints global & temp install options if missing
cli-craft env check --for rea --json

# Run any REA preset (artifact, javascript, desktop, contract, dotnet, jvm, apk, sqlite)
cli-craft research ./my-app --rea artifact --output study

# Or invoke ANY REA subcommand directly, or import REA JSON evidence from MCP/CLI
cli-craft research ./my-app --rea-cmd inspect-artifact --output study
cli-craft research https://api.app.local --rea-evidence ./rea-capture.json --observations ./obs.json --output study
```

REA is kept decoupled so you never pay for it unless reverse engineering is actually needed. If Node.js/REA is missing when you invoke `--rea`, Cli-craft notifies you transparently and provides both a **global** and a **temporary / project-local** (`.cli-craft-tools/`) setup path.

---

## Supported targets and built-in capabilities

| Target | How to build from scratch | Zero-install runtime? |
|---|---|---|
| **Undocumented app / binary / web / game** | `research <target> --rea <preset>\|--rea-cmd ...` → build HTTP contract or adapter → `generate --install` | Builder: yes · REA analysis notifies if Node.js is needed |
| **Observed / REST / OpenAPI 3 / Swagger 2 API** | `research URL --get /path` or `generate --openapi api.yaml --install` | **100% zero external deps** |
| **Local app / OS automation** | `generate --app manifest.json [--script adapter.ps1\|.sh\|.py\|.js] --install` | **Yes** with native binary, `.ps1` (Windows), or `.sh` (Linux/macOS) |
| **MCP server (stdio or HTTP)** | `generate --mcp profile.json --install` | Built-in MCP client (keeps target MCP server) |
| **GitHub repository** | `generate https://github.com/owner/repo --install` | **Yes** — fetches HTTPS tarball natively without `git` |
| **Blender** | `generate --app blender --install` | Built-in adapter (requires Blender) |
| **Existing CLI** | `generate --cli <bin> --install` | Wraps existing binary with JSON/schema contract |

All existing Cli-craft utilities remain available and cross-platform: `env check`, `research`, `generate`, `audit` (interface conformance, plus behavior checks for HTTP clients), `mcp` (Unix daemon + automatic direct fallback on Windows), `openapi`, `app`, `preview` (+ optional `viewer-go`), `matrix`, `config`, `schema`, `skill`, and `validate-path`.

---

## Optional: build from source (developers & custom Rust compilation)

You only need Rust (1.89+) and a C toolchain if you want to build Cli-craft itself from source or compile customized Rust source in a generated project (`cli-craft generate ... --build-mode compile`):

```sh
git clone https://github.com/erwin-rs/Cli-craft.git
cd Cli-craft
cargo build --release --locked --bins
```

Both `target/release/cli-craft` and `target/release/cli-craft-runtime` are produced with zero CMake or external TLS C libraries (`ring` TLS and pure-Rust archive extraction are built in).

[Builder skill](skills/cli-craft/SKILL.md) · [Generation guide](guides/generation.md) · [Testing](tests/TEST.md) · [Security](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Apache 2.0](LICENSE)
