# Changelog

## 0.6.0

This version fixes defects that could return wrong data or skip a confirmation. Regenerate your clients: they carry their own copy of the engine.

### Changes that can affect you

- MCP tools need `--yes` unless they declare `readOnlyHint: true` or `destructiveHint: false`, as the protocol says. After a review, use `--read-only NAME` at generation.
- `cli-craft openapi call` needs `--yes` for writes, and `cli-craft mcp call` for tools that are not declared safe.
- A client sends credentials only to the host of its contract. Use `--trust-base-url` for another host.
- `schema` shows 50 commands at a time when a client has more than 100. Use `--full` for all.
- `destructive` is `null` when nobody declared the effect. Earlier versions said `false`.
- `--idempotency-key` fails on commands that ignored it.
- Programs in `./.cli-craft-tools/` need `CLI_CRAFT_TOOLS_DIR`.

### Fixed

- Redaction replaced pagination tokens, record keys and token counters. Now it only hides credentials.
- PowerShell adapters received no command and no parameters, and still exited with 0.
- Errors of authenticated APIs lost their explanation. `Retry-After` was ignored.
- One unusual operation, name or schema discarded a complete API or MCP server.
- The MCP daemon started a second server during a long call, and kept old credentials and registrations.
- `--update --check` approved edited code that it never compiled, and updates from 0.4.1 changed nothing.
- `--dry-run` stopped daemons and started servers.
- `--update` always failed on Windows.
- Timeouts left the processes of a script running.
- Large adapters were accepted and could not start.
- The Linux and macOS installer accepted archives without a checksum, and could not update.
- Credentials inside plain text, tables and JSON strings were printed. A preview showed passwords of the command line.
- An answer such as `{"ok": false, "error": "..."}` from an MCP tool exited with 0.
- A failure that a program explains on standard output lost its reason, and so did messages on stderr after a success.
- A module planted in the current folder, such as `json.py`, ran inside Python adapters.
- MCP errors such as "not found" or "forbidden" exited with 1 instead of their own status.
- Images of MCP tools filled the output with base64. Now it shows their size, and `--unwrap --result-file` saves them.
- `audit` passed the tokens of the caller to the audited program.

### Added

- OpenAPI: Swagger 2.0, HTTPS sources, OAuth 2 and OpenID Connect tokens, cookies, forms, multipart uploads, files, every query style, recursive types, `--base-url`.
- Clients: `issues create` finds `issues-create`, `schema --search` accepts several words, and an unknown command suggests similar ones.
- Clients: flags for the fields of a JSON body, repeated flags for lists, `--params @file`, `--unwrap` for MCP, `--http-header`, `--show-secrets` into a private file, binary downloads, response field names in `schema`.
- `--secrets-file FILE`: a client reads a declared credential from one private file when the environment does not have it.
- Clients of existing programs know the effect of each subcommand, return line-delimited JSON as a list and hide `NAME=value` secrets.
- `--cli-arg` and `--cli-help` wrap programs that start through an interpreter or need a login. Help with grouped commands is understood.
- MCP servers that list their tools without a credential can be generated before you have it.
- Manifests: a command can run its own program (`binary`), forward arguments (`passthrough`), relate parameters (`rules`) and check more file formats.
- `--timeout-ms NAME=MS` sets the deadline of a slow command. A JSON error from an adapter arrives complete.
- `generate --replace` rebuilds over an existing client with a backup, and keeps your own files, edited guides and version. `--read-only` and `--confirm` correct effects.
- `--confirm=-p` marks an option, `--confirm "api -X"` an option of one subcommand, `--confirm "job --cancel"` a parameter, `--read-only "sitemaps --action=get"` one of its values, and `--confirm "*"` everything that nobody reviewed.
- Clients of local MCP servers: `--keep-session NAME` keeps the server open between calls, and `sessions` lists or closes them.
- Clients: `--stdin` forwards standard input to a wrapped program. `network ls` works without `--`. Complete descriptions in `schema`. A page of a list says how many items remain.
- `audit` checks the behavior of HTTP clients against a local server.
- Static Linux builds for x86-64 and ARM64, tested macOS ARM64 builds, and build attestations.
