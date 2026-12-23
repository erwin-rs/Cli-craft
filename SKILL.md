---
name: cli-craft
description: Generate standalone Rust CLIs from OpenAPI, MCP, applications and repositories.
---

# cli-craft

Rust CLI generator (`0.4.1`, `agent-first-cli/2026`). Outputs compact JSON by default when `stdout` is not a TTY; all errors emit RFC 9457 JSON envelopes on `stderr`.

## Build workflow

For a new target, first observe authorized behavior with research, then compare documentation. Read the generated AGENT.md. Record gaps and use REA for local artifacts when needed. Generate a standalone project and test from outside the project. Run cli-craft schema generate for options.

## Commands

| Command | Read-Only | Idempotent | Summary |
| --- | --- | --- | --- |
| `version` | true | true | Emit version and 2026 Agent-First CLI contract metadata. |
| `schema` | true | true | List available commands or inspect a Draft 2020-12 JSON Schema descriptor for one command. |
| `skill.render` | false | true | Generate a compact Level-0 SKILL.md directly from the compiled runtime command registry. |
| `config.path` | true | true | Resolve XDG Base Directory v0.8 config, data, state, cache, and runtime directories without writing to disk. |
| `config.list` | true | true | List XDG configuration entries sorted deterministically with automatic secret redaction. |
| `config.get` | true | true | Read a single configuration key from the XDG store with automatic secret redaction. |
| `config.set` | false | true | Atomically persist a configuration key via CLI flags or JSON payload with secret redaction, dry-run, and idempotency support. |
| `validate-path` | true | true | Validate a path against traversal, control characters, query smuggling, double encoding, and root escape. |
| `audit.list-rules` | true | true | List the 2026 Agent-First CLI Standard Hard Gates (G1-G8) and Rubric Criteria (D1.1-D7.2). |
| `audit.run` | true | true | Execute black-box 2026 Agent-First CLI conformance gates (G1-G8) and cold-start benchmark in an isolated sandbox. |
| `mcp.register` | false | true | Register an MCP server profile (stdio or Streamable HTTP) under XDG config without storing raw secrets. |
| `mcp.list` | true | true | List registered MCP servers and live Unix socket daemon status. |
| `mcp.tools` | true | true | Discover or read cached MCP server tools over the persistent Unix socket daemon with token-savings telemetry. |
| `mcp.call` | false | false | Invoke a remote or local MCP tool through the persistent 0700 Unix socket session daemon. |
| `mcp.daemon` | false | true | Inspect or stop persistent MCP Unix socket (0700) session daemons. |
| `openapi.inspect` | true | true | Project an OpenAPI 3.x JSON specification into paginated Agent-First operation descriptors. |
| `openapi.call` | false | false | Validate parameters and execute (or dry-run plan) an OpenAPI 3.x operation with redacted env auth. |
| `app.validate` | true | true | Validate a declarative local App Manifest enforcing zero shell execution and parameter allowlists. |
| `app.run` | false | false | Execute a declared local app command via direct argv[] with timeout and magic-byte artifact verification. |
| `preview.capture` | false | false | Publish an immutable preview-bundle/v1 visual checkpoint with magic-byte and SHA-256 verification. |
| `preview.inspect` | true | true | Inspect a preview-bundle/v1 directory or live session returning compact trajectory_summary metadata. |
| `matrix.can` | true | true | Route a natural-language capability intent to available local, MCP, or OpenAPI providers. |
| `matrix.preflight` | true | true | Audit environment capability coverage across a matrix registry, exiting 3 when gaps exist. |
| `generate` | false | false | Generate a standalone Rust CLI project, test and install it. |
| `research` | false | false | Observe responses, analyze local artifacts with REA and compare documentation. |

## Global Flags

Position-independent (accepted before or after any subcommand):

- `--json`: Force compact single-line JSON on `stdout`
- `--format <json|ndjson|toon|plain>`: Explicit output encoding
- `--fields <f1,f2,...>`: Field projection mask (unknown field exits `3`)
- `--limit <1..=200>` and `--cursor <offset:N>`: Deterministic pagination
- `--max-bytes <N>` and `--full`: Response byte budget control
- `--dry-run`: Preview mutations without writing to disk
- `--idempotency-key <KEY>`: Deduplicate mutations via `$XDG_STATE_HOME`
- `--no-input`, `-q`/`--quiet`, `-v`/`--verbose`, `--describe`, `-h`/`--help`, `-V`/`--version`

## Exit Codes

- `0`: ok (including `--dry-run` plans and compliant `audit run`)
- `1`: operational / I/O error
- `2`: usage error (unknown flag, missing argument, flag-vs-JSON conflict)
- `3`: validation failure or non-compliant `audit run`
- `4`: auth / secret-policy error
- `5`: transient / timeout error (`retryable: true`)
- `6`: resource or command not found
- `130`: interrupted (`SIGINT`)

## Examples

```bash
cli-craft version --json
cli-craft schema --json
cli-craft skill render --json
cli-craft config path --json
cli-craft config list --json
cli-craft config get theme --json
cli-craft config set --key theme --value dark --json
cli-craft validate-path notes/report.json --json
cli-craft audit list-rules --kind gate --fields id,code,blocking --limit 3 --json
cli-craft audit run --bin cli-craft --dry-run --json
cli-craft mcp register --name github --transport stdio --command npx --args -y,@modelcontextprotocol/server-github --dry-run --json
cli-craft mcp list --json
cli-craft mcp tools --server github --fields name,description --json
cli-craft mcp call --server github --tool list_issues --params '{"state":"open"}' --dry-run --json
cli-craft mcp daemon status --json
cli-craft openapi inspect --spec petstore.json --fields id,method,path --json
cli-craft openapi call --spec petstore.json --operation listPets --dry-run --json
cli-craft app validate --manifest manifest.json --json
cli-craft app run --manifest manifest.json --command export --dry-run --json
cli-craft preview capture --app blender --recipe quick --artifact frame.png --dry-run --json
cli-craft preview inspect --target ./bundle --json
cli-craft matrix can --registry matrix.json --query 'audit cli' --json
cli-craft matrix preflight --registry matrix.json --matrix media --json
cli-craft generate --openapi examples/petstore.json --name petstore --install
cli-craft research examples/scoreboard --rea javascript --output study
```

## Client lifecycle

Start with the target's supported native commands. Use discovery and REA for evidence. Map OpenAPI credentials by variable name with `generate --credential-env SCHEME=NAME`. Verify the inventory against known backend results. Treat the offline checks and interface audit as separate signals. Stage updates with `generate --update PROJECT --output NEW_DIR` and port reviewed local changes. Use the installed client on its own. See [the generation guide](guides/generation.md#native-and-agent-workflows-in-04).

In 0.4.1, stage trusted 0.4.x projects outside the original directory. Compare customization files and previously_verified before rebuilding. After OUTPUT_AFTER_SUCCESS or a truncated success receipt, reconcile the result by reading its state. Never repeat a successful write to adjust output. Use at least 64 bytes for write receipts.
