# Generation reference (Cli-craft 0.6)

This guide covers Cli-craft `0.6.0` on Windows, macOS and Linux.

Cli-craft copies the prebuilt `cli-craft-runtime` program and adds your contract to it. You need no Rust, C compiler, Git, Node.js or Python to build, test and install a client. When one task does need another tool, `cli-craft env check --for TOOL --json` explains why and gives a global and a temporary way to install it.

## What you get

```text
~/cli-projects/NAME/                (%USERPROFILE%\cli-projects\NAME on Windows)
  commands.json                     the contract: commands, types, effects, credentials
  SKILL.md                          instructions for agents
  coverage.json                     mapped, verified, failed and missing capabilities
  Cargo.toml, Cargo.lock, src/      Rust source, for --build-mode compile
  README.md, TEST.md, LICENSE, NOTICE

~/.local/bin/NAME                   (%LOCALAPPDATA%\cli-craft\bin\NAME.exe on Windows)
```

The client keeps working after you remove Cli-craft.

## OpenAPI and Swagger

```sh
cli-craft generate --openapi examples/petstore.json --name pets --install
cli-craft generate --openapi https://petstore3.swagger.io/api/v3/openapi.json --name store --install
pets pets list --limit 3 --dry-run
```

The source is a file or an HTTPS URL, in JSON or YAML. OpenAPI 3.0, 3.1 and Swagger 2.0 work.

| Topic | Behavior |
|---|---|
| Unusual operations | One operation that cannot be mapped becomes an entry in `gap_details`. The rest of the API still works |
| Credentials | API keys in headers, query or cookies, Bearer, Basic, OAuth 2 and OpenID Connect. For the last two you supply the access token |
| Bodies | JSON, forms, multipart uploads, plain text and files. Upload fields take a local path |
| Parameters | Lists, objects and every standard query style. Repeat a flag to build a list |
| Body fields | Fields of a JSON body are also flags: `pets create --name Sol --yes` |
| Recursive types | Kept as shared definitions. A type that is too large to copy accepts any value, and the result says so |

Useful options:

- `--credential-env SCHEME=VARIABLE` maps a credential to an environment variable name. If the description declares no scheme, use `bearer=VARIABLE`, `basic=VARIABLE`, `header:NAME=VARIABLE` or `query:NAME=VARIABLE`.
- `--secrets-file FILE` names one private `NAME=value` file (mode 600). A client reads a mapped credential from it when the environment does not have the variable. Also works with `--mcp`.
- `--base-url URL` sets the API root when the description has none, or a relative one.
- `--read-only NAME` marks a reviewed command, tool or `"POST /search"` as a read.
- `--timeout-ms NAME=MS` gives a slow command its own default deadline.
- `--confirm NAME` asks for `--yes` on something that spends, sends or publishes. `--confirm "NAME --option"` asks only when that parameter is present (`false` counts as absent, so use `--confirm "NAME --headless=false"` for that value), `--read-only "NAME --action=get"` frees one value of a command that needs `--yes`, and `--confirm "*"` on everything that is not a declared or reviewed read.

Generated clients send credentials only to the host of the contract. `--trust-base-url` allows another host for one call. They refuse to send credentials over `http://` to another machine.

## Effects and confirmation

Every command declares its effect in `schema COMMAND`:

| `destructive` | Meaning | `--yes` |
|---|---|---|
| `true` | It may change or delete data | Required |
| `false` | It reads, or only adds, according to a declaration that somebody made | Not required |
| `null` | Nobody declared the effect. Read the help of the original program first | Not required |

- HTTP: `POST`, `PUT`, `PATCH` and `DELETE` need `--yes`.
- MCP: a tool needs `--yes` unless it declares `readOnlyHint: true` or `destructiveHint: false`. This is the default of the protocol.
- App manifests: set `"read_only": true` or `"destructive": true|false` on each command.
- Existing programs: verbs such as `rm`, `delete`, `prune` or `reset` need `--yes`, also after `run --`. Other effects stay `null`. Correct them by subcommand: `--read-only "network ls" --confirm "network disconnect"`. The longest reviewed path wins, also after `run --` and behind global options. Mark the subcommand itself, not its group. `--confirm=-p` asks for `--yes` when an option has an effect of its own, `--confirm "api -X"` when it does in one subcommand, and `--confirm "*"` when the text is not a listed command or there is none. `--read-only "deploy --plan"` frees one harmless option.

`--dry-run` shows the resolved request (URL, method, whether the credential is present) and fails for the same reasons as the real call, except for a missing `--yes`, which it reports as `requires_confirmation`.

## Local programs and scripts

```sh
cli-craft generate --app examples/page-app.json --script examples/page-adapter.py --name web-reader --install
```

| Script | `binary` in the manifest | Command name | Parameters |
|---|---|---|---|
| `.ps1` | `powershell` or `pwsh` | first parameter | JSON text in the second parameter |
| `.sh` | `sh` | `$1` | JSON on standard input |
| `.py` | `python3`, `python` or `py` | `sys.argv[1]` | JSON text in `sys.argv[2]` |
| `.js` | `node` | `process.argv[1]` | JSON text in `process.argv[2]` |

A PowerShell adapter starts with `param([string]$Command, [string]$Json)`. It stops at the first error, so it never goes on with missing input. Text is UTF-8 on every system.

A manifest command accepts these keys besides `argv`, `params` and `summary`:

| Key | Use |
|---|---|
| `read_only`, `destructive` | Declare the effect |
| `binary` | Run this program directly, in a manifest whose other commands use the script |
| `passthrough` | Forward what follows `--`. Adds `--native` for direct streams |
| `native` | With `passthrough`, always use the original streams, for example for a protocol on standard input |
| `rules` | JSON Schema relations between parameters, such as `{"dependentRequired": {"start": ["end"]}}` |
| `verify_output` | Check the created file: `{"param": "out", "expected_magic": "mp4"}`. `text:` plus the first characters checks a text format |
| `timeout_ms` | Default deadline |

A manifest can also declare `"effects": {"presets": false, "presets save": true}` for the subcommands of its passthrough commands.

Print JSON to standard output. Exit with 2 (usage), 3 (validation), 4 (credentials), 5 (temporary) or 6 (not found) to report the kind of failure. A JSON object with `error` or `message` on standard error reaches the caller whole. A timeout also stops the processes that the script started.

## MCP servers

```sh
cli-craft generate --mcp profile.json --name notes --install
notes count-words --text "hello there" --unwrap
```

`profile.json` holds `command` and `args`, or `url` and `header_env` (header name to variable name). `--unwrap` prints the text content as plain JSON, so `--fields` and `--items-path` reach it. A tool with an unusable schema becomes a gap.

`cli-craft mcp call` keeps a warm session on Linux and macOS. Each combination of registration and credentials gets its own session, so a new token takes effect at once.

## Other sources

- **GitHub**: `cli-craft generate https://github.com/owner/repo --name NAME --install` downloads the repository over HTTPS, without Git.
- **Existing program**: `cli-craft generate --cli git --name git-client --install`. Use `git-client run --native -- ARGS` for the original streams. For a program that starts through an interpreter, add its fixed arguments: `--cli python3 --cli-arg=-m --cli-arg my_tool`. If the program cannot print its help with an empty home directory, save the help and pass `--cli-help FILE`.
- **Blender**: `cli-craft generate --app blender --install`.

## Observe before you trust the documentation

```sh
cli-craft research https://api.example.com/v1 \
  --observations examples/observations.json \
  --docs examples/petstore.json --output study
cli-craft generate study --inventory study/inventory.json --name observed --install
```

Only operations with a real 2xx answer enter the draft. The others stay visible as gaps. `--get /path` samples an authorized route, with `--auth-env NAME` for a token.

### Programs without an API

[REA](https://github.com/morluto/rea) analyzes programs, web bundles, desktop apps and binaries. Cli-craft calls it and does not include it.

```sh
cli-craft research ./my-app --rea artifact --output app-study
cli-craft research ./binary.exe --rea-cmd inspect-artifact --rea-arg --detail --rea-arg complete --output bin-study
cli-craft research https://api.example.com --rea-target ./desktop-app --rea javascript --output combined
cli-craft research https://api.example.com --rea-evidence ./rea-output.json --output imported
```

Presets: `artifact`, `javascript`, `desktop`, `contract`, `dotnet`, `jvm`, `apk`, `sqlite`. Cli-craft looks for REA in `CLI_CRAFT_REA_BIN`, then for `rea`, then runs a pinned version through `npx`. `CLI_CRAFT_REA_PACKAGE` selects another version, for example `rea-agents@7.2.0`.

Programs inside `./.cli-craft-tools/` only run when `CLI_CRAFT_TOOLS_DIR` points there, or when Cli-craft itself runs from that directory. A repository that you cloned cannot add its own.

## Build modes

- `--build-mode auto` (default) packs with the prebuilt runtime, and compiles only when the runtime is missing.
- `--build-mode pack` never calls a compiler.
- `--build-mode compile` builds the Rust source. Use it after you edit `src/`.
- `--bundle single` makes one file. `--bundle sidecar` leaves the runtime unmodified next to `NAME.clicraft.json`, which suits strict antivirus or signing policies.

A packed client is checked before anything is written. A failed build leaves no project behind.

## Verify, replace and update

- `--inventory FILE` compares the client with a list of capabilities.
- `--verify` runs the checks of that list against the real backend. A check that writes needs `"confirm": true`.
- `--strict` installs only when every entry passes.
- `--replace` rebuilds from scratch over an existing project and client. Both go to `.cli-craft-backups/` first, and programs that Cli-craft did not generate stay untouched. Your own files, the guides that you edited and the version number return to the new project.
- `--update PROJECT --output NEW_DIR` refreshes the engine and keeps adapters, contract, version and guides. If you edited the engine, it keeps your files and lists them. Add `--install` to install the result.

## Options of every client

`--json`, `--format json|ndjson`, `--fields`, `--page-size`, `--offset`, `--items-path`, `--max-bytes`, `--capture-bytes`, `--result-file`, `--show-secrets`, `--deadline-ms`, `--params JSON|@FILE`, `--stdin`, `--dry-run`, `--yes`.

- `schema` shows 50 commands at a time when there are more than 100. Use `--search`, `--offset` or `--full`.
- Credential fields, `NAME=value` entries with a secret name and passwords inside URLs read `[REDACTED]`. Pagination tokens, keys of records and counters stay intact. `--show-secrets` needs `--result-file`, so the value only reaches a private file.
- A response that is not text is saved unchanged with `--result-file`.
- If a write succeeds and the output fails, the error is `OUTPUT_AFTER_SUCCESS` with `retryable: false`.
