# Cli-craft 0.5.0

The primary deliverable is an independently runnable native CLI (packed with zero compiler by default via `cli-craft-runtime`, or optionally compiled from the emitted standalone Rust project) plus its auditable source directory, `SKILL.md`, and `coverage.json`. The original service, program or SDK remains the backend. When a target has no CLI or public API, `research` integrates with REA (`https://github.com/morluto/rea`) across all REA commands and evidence imports. All existing bridge, preview, routing and audit commands are retained and work cross-platform across Windows, macOS, and Linux.

An optional decoupled Go HTTP preview viewer (`viewer-go/`, verified with `go-anything`) may accompany the core Rust binary for human browser inspection of `preview-bundle/v1` directories without touching the core CLI hot path.

## Inputs

### Global Flags (Position-Independent — accepted before or after any subcommand)
- `--json`: Force compact single-line JSON output on `stdout` (overrides `--format`; also automatic default when `!isatty(stdout)`).
- `--format <json|ndjson|toon|plain>`: Explicit output encoding (`json` default in non-TTY; `plain` in interactive TTY unless `--json` or `CLI_CRAFT_OUTPUT_FORMAT` / `OUTPUT_FORMAT` is set).
- `--fields <f1,f2,...>`: Comma-separated field projection mask applied to output objects/items before emission. Unknown fields fail with exit `3` (`INVALID_FIELD_MASK`).
- `--limit <N>`: Maximum items per page for list commands (default `25`, range `1..=200`).
- `--cursor <TOKEN>`: Opaque pagination cursor (`offset:<N>`). Invalid cursor fails with exit `3`.
- `--max-bytes <N>`: Deterministic response byte budget; oversized payloads truncate cleanly with `"truncated": true`, `"size_hint"`, and `"recovery_hint"`.
- `--full`: Bypass `--max-bytes` truncation budget.
- `--dry-run`: Never mutate disk, network, or external state; return structured JSON plan with `"dry_run": true` and `"planned_actions"`.
- `--idempotency-key <KEY>`: Deduplicate mutating commands via `$XDG_STATE_HOME/cli-craft/idempotency.json`.
- `--no-input`: Strictly forbid any interactive prompt (also auto-enabled when `!isatty(stdin)` or `CI=1`).
- `-q`, `--quiet`: Suppress non-essential `stderr` diagnostics.
- `-v`, `--verbose`: Emit structured diagnostic events strictly to `stderr` (never `stdout`).
- `-h`, `--help`: Concise Level-1 help with examples (`exit 0`). Never hijacked by any subcommand.
- `-V`, `--version`: Print `cli-craft 0.4.1` (or structured JSON when combined with `--json`).
- `--describe`: Shortcut on any command equivalent to `cli-craft schema <cmd>`.

### Subcommands (26 compiled commands)

#### Milestone 0 — Native-First Environment & Dependency Inspection (1 command)
0. `env check [--for <all|pack|compile|rea|python|node|git>] [--strict]` — Inspect OS-native paths, zero-install `cli-craft-runtime` availability, and optional external tools; report both global and temporary/project-local (`.cli-craft-tools/`) installation guidance when an external tool is strictly required.

#### Milestone 1 — Core Runtime, Introspection & Conformance Auditor (10 commands)
1. `version` — Emit version and contract metadata (`name`, `version`, `schema_version`, `standard`, `milestones`).
2. `schema [COMMAND]` — Level-2 runtime introspection from compiled Single Source of Truth (paginated list or JSON Schema Draft 2020-12 descriptor).
3. `skill render [--output <PATH>] [--max-tokens <N>]` — Level-0 `SKILL.md` generator directly from runtime registry (zero regex/drift).
4. `config path` — Show resolved XDG Base Directory v0.8 paths (zero writes).
5. `config list [--search <Q>]` — Paginated config listing with automatic secret redaction.
6. `config get <KEY>` — Retrieve single key (redacted if secret) or exit `6`.
7. `config set [--key <K> --value <V>] [--stdin] [--json-input <JSON>]` — Dual-input atomic config write (`0600`), conflict rejection (`exit 2`), `--dry-run`, `--idempotency-key`.
8. `validate-path <PATH> [--root <DIR>]` — Rejects `..`, control chars `<0x20`, `?`/`#`, `%2e`/`%25`, and symlink root escape (`exit 3`).
9. `audit list-rules [--kind <all|gate|criterion>] [--search <Q>]` — 33 normative 2026 standard rules (`8` Gates + `25` Criteria = `100` pts).
10. `audit run --bin <BIN> [--runs <N>] [--timeout-ms <N>] [--report-only]` — Isolated sandbox `G1`–`G8` black-box conformance runner.

#### Milestone 2 — MCP client & Persistent Unix Socket Daemon (5 commands)
11. `mcp register --name <NAME> --transport <stdio|http> [--command <CMD>] [--args <CSV>] [--url <URL>] [--header-env <H=ENV>] [--idle-secs <N>]` — Register an MCP server profile atomically under `$XDG_CONFIG_HOME/cli-craft/mcp_servers.json` (`0600`). Stores env-var names only (never raw secrets).
12. `mcp list [--search <Q>]` — Paginated list of registered MCP servers and active daemon status.
13. `mcp tools --server <NAME> [--refresh] [--search <Q>]` — Dynamically discover tools via JSON-RPC 2.0 (`tools/list`) over the persistent Unix socket (`0700`) daemon, cache schemas in `$XDG_CACHE_HOME/cli-craft/mcp/`, and emit token-savings telemetry.
14. `mcp call --server <NAME> --tool <TOOL> [--params <JSON> | --stdin]` — Invoke an MCP tool via persistent Unix socket daemon (`0700` dir + `0600` session token, automatic idle shutdown) with `--dry-run`, `--fields`, `--max-bytes`, and RFC 9457 error mapping.
15. `mcp daemon <status|stop> [--server <NAME>]` — Inspect or cleanly shut down persistent MCP session daemons.

#### Milestone 3 — Dynamic OpenAPI 3.x Projector & Local App Manifests (4 commands)
16. `openapi inspect --spec <FILE> [--search <Q>] [--tag <TAG>]` — Parse any OpenAPI 3.0/3.1 JSON or YAML spec (`SafePath`-validated) into paginated Agent-First operation descriptors (`id`, `method`, `path`, `summary`, `read_only`, `destructive`, `tags`).
17. `openapi call --spec <FILE> --operation <OP_ID> [--params <JSON> | --stdin] [--base-url <URL>] [--auth-env <ENV>]` — Validate path/query/body params against traversal & injection, redact auth headers from `--auth-env`, support zero-network `--dry-run` plans, and execute real HTTP calls via `ureq`.
18. `app validate --manifest <FILE>` — Validate declarative local App Manifests (enforcing `no_shell: true` / forbidding `shell: true`, parameter allowlists, timeouts, and output verification contracts).
19. `app run --manifest <FILE> --command <CMD> [--params <JSON> | --stdin]` — Execute local app commands via direct `argv[]` (zero `sh -c`), enforce parameter allowlists & `SafePath`, support `--dry-run`, verify real output artifact magic bytes, and fail truthfully with zero mock fallbacks.

#### Milestone 4 — Preview Protocol (`preview-bundle/v1`) & Multi-CLI Capability Matrix (4 commands)
20. `preview capture --app <APP> --recipe <RECIPE> --artifact <PATH> [--summary <TEXT>] [--session <DIR>]` — Publish an immutable `preview-bundle/v1` directory (`manifest.json`, `summary.json`, `artifacts/` with SHA-256 + magic-byte format detection) and atomically append to `trajectory.json` / `session.json` when `--session` is provided. Refuses missing/empty artifacts honestly (`exit 6`/`3`).
21. `preview inspect --target <DIR>` — Read-only, agent-cheap inspection returning compact `trajectory_summary` and verified artifact metadata.
22. `matrix can --registry <FILE> --query <INTENT> [--offline]` — Semantic intent-to-provider routing checking real local binary/env availability.
23. `matrix preflight --registry <FILE> [--matrix <NAME>] [--offline] [--report-only]` — Audit environment capability coverage; exits `0` when all capabilities are covered and `3` (`VALIDATION_OR_PARTIAL`) when gaps remain.

#### Milestone 5 & 6 — Zero-Compiler Native Packing, Independent Generation & REA Reverse Engineering

24. `generate` accepts one source, writes a new standalone package under `~/cli-projects/NAME` (`%USERPROFILE%\cli-projects\NAME` on Windows) or `--output`, and emits a per-tool `SKILL.md`, `coverage.json`, and auditable Rust source. Default `--build-mode auto` packs a standalone native executable from `cli-craft-runtime` (`--bundle single` with SHA-256 verified `CLICRAFT_PACK_V1` trailer, or `--bundle sidecar` keeping the runtime untouched) and runs built-in contract checks with zero Rust/C compiler required; `--build-mode compile` compiles the Rust source with Cargo when requested. Public GitHub repos are downloaded natively over HTTPS without `git`. Supports `.ps1`, `.sh`, `.py` (with `python3`/`python`/`py` fallback), and `.js` adapters. `--verify` runs inventory checks before installation; `--strict` requires a passing check per inventory entry. `--install` installs to `~/.local/bin` (Unix) or `%LOCALAPPDATA%\cli-craft\bin` (Windows) or `--bin-dir` without overwriting existing files.
25. `research` creates a private evidence workspace supporting live API observation (`--get`, `--observations`), REA reverse engineering (`https://github.com/morluto/rea`) via presets (`--rea artifact|javascript|desktop|contract|dotnet|jvm|apk|sqlite`), arbitrary subcommands (`--rea-cmd` + `--rea-arg`), or imported JSON evidence (`--rea-evidence`), combinable in the same workspace (`--rea-target`), and post-observation comparison against `--docs`. Auto-resolves `rea` or `npx -y rea-agents@latest` and returns structured global + local/temp install options when missing.

See [generation contract](../guides/generation.md) and [acceptance tests](../tests/TEST.md). The original flags below apply to the generator. Generated clients have their own interface and do not require a Cli-craft installation, configuration, daemon or source file at runtime.

### Environment Variables Honored
- `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME`, `XDG_RUNTIME_DIR`
- `NO_COLOR`, `FORCE_COLOR`, `TERM=dumb`, `CI=1`, `DO_NOT_TRACK=1` (zero network telemetry ever sent)
- `CLI_CRAFT_OUTPUT_FORMAT` / `OUTPUT_FORMAT`

## Outputs

- **Channel Discipline:** `stdout` emits ONLY syntactically valid contract data (`JSON`, `NDJSON`, `TOON`, or `plain`). Zero ANSI escape sequences when `!isatty(stdout)`, `NO_COLOR` is non-empty, or `TERM=dumb`. All logs (`--verbose`), warnings, and structured RFC 9457 error envelopes go strictly to `stderr`.
- **Empty Collections:** Always emit explicit structured empty states (`{"items":[],"total":0,"has_more":false,"next_cursor":null}`), never 0-byte ambiguity.
- **No-Arguments Invocation:** Prints concise Level-1 usage/help and exits `0` immediately (never enters an interactive REPL or blocks `stdin`).
- **Semantic Exit Codes:**
  - `0`: Success (including `--dry-run` plans, compliant `audit run`, and 100% covered `matrix preflight`)
  - `1`: Operational / unexpected I/O / artifact-verification error
  - `2`: Usage error (unknown flag, missing required argument, flag-vs-JSON conflict, unknown subcommand)
  - `3`: Validation failure (path traversal, control char, double encoding, `shell: true` manifest, invalid field mask, malformed JSON stdin) OR non-compliant `audit run` / partial gaps in `matrix preflight` (unless `--report-only`)
  - `4`: Auth / secret-policy error
  - `5`: Transient / timeout error (`retryable: true`)
  - `6`: Resource, binary, artifact, server, or command not found (`NOT_FOUND`)
  - `130`: Interrupted by `SIGINT`

## Errors

In `--json` or non-TTY mode, every non-zero failure (except structured `audit run` / `matrix preflight` exit-3 diagnostic reports printed on `stdout`) writes a single compact RFC 9457-inspired JSON object to `stderr` (and **0 bytes** to `stdout`):
```json
{"ok":false,"error":{"type":"urn:cli-craft:error:<category>","code":"<MACHINE_CODE>","category":"<category>","message":"<concise human message>","retryable":false,"retry_after_ms":null,"details":{},"recovery_hint":"<exact next command>","next_actions":["..."]}}
```
No raw stack traces, panics, or unredacted secrets are ever emitted.

## Out of scope

- Interactive TUI wizards, default REPL mode, pagers (`less`), ASCII banners, and any outbound analytics/telemetry.
- Multi-tenant cloud SaaS hosting or GUI screen-scraping.

## Open questions

- [x] Windows, macOS, and Linux are first-class native targets via precompiled `cli-craft` + `cli-craft-runtime` (zero-compiler native pack by default); Rust/Cargo and Node.js/REA are optional and requested only when strictly needed. Coverage applies to the reviewed inventory and named backend version.
