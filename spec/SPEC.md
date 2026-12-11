# cli-forge (Milestone 1 — Core Runtime, Introspection & Conformance Auditor)

`cli-forge` is a single-binary, Rust-native **Agent-First CLI** framework, conformance auditor, and dynamic bridge engine built to the 2026 Agent-First CLI Standard (Gold Tier: `>=95/100` score and `8/8` Hard Gates PASS, `<15 ms` cold-start, zero `unsafe`, zero telemetry).

Milestone 1 delivers the foundational runtime contract, 4-level Single-Source-of-Truth introspection (`--help`, `schema`/`--describe`, `skill render`), XDG-compliant crash-safe config/state storage with secret redaction and idempotency, adversarial path/input hardening, and the automated black-box conformance auditor (`audit run` & `audit list-rules`) for evaluating any CLI binary against the 2026 standard (`G1`–`G8` + `T01`–`T20`).

## Inputs

### Global Flags (Position-Independent — accepted before or after any subcommand)
- `--json`: Force compact single-line JSON output on `stdout` (overrides `--format`; also automatic default when `!isatty(stdout)`).
- `--format <json|ndjson|toon|plain>`: Explicit output encoding (`json` default in non-TTY; `plain` in interactive TTY unless `--json` or `CLI_FORGE_OUTPUT_FORMAT` / `OUTPUT_FORMAT` is set).
- `--fields <f1,f2,...>`: Comma-separated field projection mask applied to output objects/items before emission. Unknown fields fail with exit `3` (`INVALID_FIELD_MASK`).
- `--limit <N>`: Maximum items per page for list commands (default `25`, range `1..=200`).
- `--cursor <TOKEN>`: Opaque pagination cursor (`offset:<N>`). Invalid cursor fails with exit `3`.
- `--max-bytes <N>`: Deterministic response byte budget; oversized payloads truncate cleanly with `"truncated": true`, `"size_hint"`, and `"recovery_hint"`.
- `--full`: Bypass `--max-bytes` truncation budget.
- `--dry-run`: Never mutate disk or external state; return structured JSON plan with `"dry_run": true` and `"planned_actions"`.
- `--idempotency-key <KEY>`: Deduplicate mutating commands via `$XDG_STATE_HOME/cli-forge/idempotency.json`.
- `--no-input`: Strictly forbid any interactive prompt (also auto-enabled when `!isatty(stdin)` or `CI=1`).
- `-q`, `--quiet`: Suppress non-essential `stderr` diagnostics.
- `-v`, `--verbose`: Emit structured diagnostic events strictly to `stderr` (never `stdout`).
- `-h`, `--help`: Concise Level-1 help with examples (`exit 0`). Never hijacked by any subcommand.
- `-V`, `--version`: Print `cli-forge 0.1.0` (or structured JSON when combined with `--json`).
- `--describe`: Shortcut on any command equivalent to `cli-forge schema <cmd>`.

### Subcommands (Deterministic `noun verb` Grammar)
1. `cli-forge version` — Emit version and contract metadata (`name`, `version`, `schema_version`, `standard`, `milestones`).
2. `cli-forge schema [COMMAND]` — Level-2 runtime introspection from compiled Single Source of Truth:
   - Without `COMMAND`: paginated catalog of all commands (`--search`, `--limit`, `--cursor`, `--fields`, `--format`).
   - With `COMMAND` (dot or space notation, e.g. `audit.run` or `config.set`): full JSON Schema Draft 2020-12 descriptor (`input_schema`, `output_schema`, `annotations`, `exit_codes`, `input_examples`, `next_actions`).
3. `cli-forge skill render [--output <PATH>] [--max-tokens <N>]` — Level-0 `SKILL.md` generator directly from runtime registry (zero regex/drift). Validates `--output` with `SafePath`, supports `--dry-run` and atomic write.
4. `cli-forge config path | list | get <KEY> | set [--key <K> --value <V>] [--stdin] [--json-input <JSON>]` — XDG Base Directory v0.8 config store (`$XDG_CONFIG_HOME/cli-forge/config.json`, never `~/.cli-forge`), crash-safe atomic `tempfile + sync_all + flock + rename`, automatic redaction of secret-named keys (`*token*`, `*secret*`, `*key*`, `*password*`), dual flag + raw JSON input with conflict rejection (`exit 2`), `--dry-run`, and `--idempotency-key`.
5. `cli-forge validate-path <PATH> [--root <DIR>]` — Adversarial LLM input hardening gate rejecting path traversal (`..`), control characters (`< 0x20`), URL query/fragment smuggling (`?`, `#`), double percent-encoding (`%25` / `%2e`), and symlink escapes outside `--root`.
6. `cli-forge audit list-rules [--kind <all|gate|criterion>] [--search <QUERY>]` — Paginated, projectable catalog of all 8 Hard Gates (`G1`–`G8`) and 25 Rubric Criteria (`D1.1`–`D7.2`) built into the 2026 standard (`33` deterministic records).
7. `cli-forge audit run --bin <BINARY> [--runs <N>] [--timeout-ms <N>] [--report-only]` — Isolated black-box conformance runner executing `G1`–`G8` checks, cold-start latency measurement, secret-canary hygiene, unknown-flag rejection, ANSI/stdout purity, introspection probe, and XDG/`$HOME` pollution detection inside a disposable sandbox (`HOME`/`XDG_*`/`CI=1`/`NO_COLOR=1`/`DO_NOT_TRACK=1`/`stdin=/dev/null`).

### Environment Variables Honored
- `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME`, `XDG_RUNTIME_DIR`
- `NO_COLOR`, `FORCE_COLOR`, `TERM=dumb`, `CI=1`, `DO_NOT_TRACK=1` (zero network telemetry ever sent)
- `CLI_FORGE_OUTPUT_FORMAT` / `OUTPUT_FORMAT`

## Outputs

- **Channel Discipline:** `stdout` emits ONLY syntactically valid contract data (`JSON`, `NDJSON`, `TOON`, or `plain`). Zero ANSI escape sequences when `!isatty(stdout)`, `NO_COLOR` is non-empty, or `TERM=dumb`. All logs (`--verbose`), warnings, and structured RFC 9457 error envelopes go strictly to `stderr`.
- **Empty Collections:** Always emit explicit structured empty states (`{"items":[],"total":0,"has_more":false,"next_cursor":null}`), never 0-byte ambiguity.
- **No-Arguments Invocation:** Prints concise Level-1 usage/help and exits `0` immediately (never enters an interactive REPL or blocks `stdin`).
- **Semantic Exit Codes:**
  - `0`: Success (including `--dry-run` plans and compliant `audit run`)
  - `1`: Operational / unexpected I/O error
  - `2`: Usage error (unknown flag, missing required argument, flag-vs-JSON conflict, unknown subcommand)
  - `3`: Validation failure (path traversal, control char, double encoding, invalid field mask, malformed JSON stdin) OR non-compliant `audit run` result (unless `--report-only`)
  - `4`: Auth / secret-policy error
  - `5`: Transient / timeout error (`retryable: true`)
  - `6`: Resource or command not found (`NOT_FOUND`)
  - `130`: Interrupted by `SIGINT`

## Errors

In `--json` or non-TTY mode, every non-zero exit writes a single compact RFC 9457-inspired JSON object to `stderr` (and **0 bytes** to `stdout`):
```json
{"ok":false,"error":{"type":"urn:cli-forge:error:<category>","code":"<MACHINE_CODE>","category":"<category>","message":"<concise human message>","retryable":false,"retry_after_ms":null,"details":{},"recovery_hint":"<exact next command>","next_actions":["..."]}}
```
No raw stack traces, panics, or unredacted secrets are ever emitted.

## Out of scope

Planned for subsequent Milestones (each will add its own spec sections and user-approved cases after M1 passes `rust-anything spec check`):
- **Milestone 2:** Dynamic MCP-to-CLI compiler (`stdio` + Streamable HTTP) and persistent Unix-socket (`0700`) session daemon.
- **Milestone 3:** Dynamic OpenAPI 3.x projector and declarative local App Manifests runner.
- **Milestone 4:** `preview-bundle/v1` producer/inspector, multi-CLI Capability Matrix (`can` / `preflight`), and optional Go HTTP viewer/proxy verified with `go-anything`.
- Interactive TUI wizards, default REPL mode, pagers (`less`), ASCII banners, and any outbound analytics/telemetry.

## Open questions

- [x] Primary language and build harness: 100% Rust Core built spec-first with `rust-anything`; Go with `go-anything` reserved strictly for optional decoupled HTTP viewer/proxy in M4+.
- [x] Project and binary name: `cli-forge` in standalone repository `/home/fede/Proyectos/cli-forge`.
- [x] Milestone 1 scope and delivery order: M1 Core Runtime + 4-Level Introspection + Automated Conformance Auditor (`G1`–`G8` / `T01`–`T20`), followed by M2 MCP+Daemon, M3 OpenAPI+Manifests, M4 Preview+Matrix.
