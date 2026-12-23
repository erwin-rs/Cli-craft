# Cli-craft

Build an independent Rust CLI for an API, MCP server or application. Each tool has its own source project, executable, typed arguments, JSON output, tests and agent instructions. The installed client can run after you remove Cli-craft. It still needs its actual backend.

[Interactive examples](https://erwin-rs.github.io/Cli-craft/) · [Generation guide](guides/generation.md) · [Agent workflow](guides/agent-workflow.md) · [Guía en español](guides/01-empezar-desde-cero.md) · [Command reference](SKILL.md)

CLI Craft 0.4 is a build-time SDK. Prefer an existing domain CLI first. [Authentication, reliable output and staged updates](guides/generation.md#native-and-agent-workflows-in-04) cover the agent workflow.

## Build your first tool

On Linux, use stable Rust (1.89+), a C compiler and Git. CMake and GNU coreutils are not required (`ring` TLS and native Rust timeouts are built in). Cargo fetches dependencies on the first build and reuses a shared target cache under `$XDG_CACHE_HOME/cli-craft/target`. Run from a trusted working directory.

```sh
git clone https://github.com/erwin-rs/Cli-craft.git
cd Cli-craft
cargo install --path . --locked
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
cli-craft generate --openapi examples/petstore.json --name petstore --install
petstore pets list --limit 3 --dry-run
```

```json
{"dry_run":true,"command":"pets list","backend":"openapi","params":{"limit":3},"method":"GET","path":"/pets","requires_confirmation":false,"native":false,"planned_actions":[{"op":"openapi","command":"pets list","method":"GET","path":"/pets"}]}
```

The sample URL is a placeholder. Use a test service with `--base-url` for live requests. The client rejects invalid arguments such as `--limit hello` locally.

```sh
petstore schema --fields command
petstore schema pets create
petstore pets create --body '{"name":"Firulais"}' --dry-run
petstore pets delete --id 42 --dry-run
```

The project goes to `~/cli-projects/petstore` and the executable to `~/.local/bin/petstore`. Choose different locations with `--output` and `--bin-dir`. Existing destinations are never replaced by generation. Omit `--install` to write only source or use `--check` to test and compile without installing.

## Let an agent build it

Give a terminal-capable agent this [setup guide](https://erwin-rs.github.io/Cli-craft/get-started.md) or copy the following prompt.

> Read https://erwin-rs.github.io/Cli-craft/get-started.md and install Cli-craft. Generate a local example, then verify the new CLI outside the project without Cli-craft on PATH.

For your own target, give the agent the [builder skill](skills/cli-craft/SKILL.md), the workflows you want to cover and a test environment. The agent can write a dedicated adapter when discovery alone is insufficient.

## Start with what the target actually does

```text
Observed responses / app behavior / MCP tools / local artifacts
                            ↓
            Review evidence and compare docs
                            ↓
        Map capabilities and write missing adapters
                            ↓
             Generate → test → install
                            ↓
       Agent → independent CLI → real backend
```

For an unfamiliar API, start with authorized responses. Compare with documentation afterwards. This offline example uses the [supplied samples](examples/observations.json).

```sh
cli-craft research https://api.example.com/v1 \
  --observations examples/observations.json \
  --docs examples/petstore.json --output study
cli-craft generate study --inventory study/inventory.json \
  --name observed-api --install
observed-api schema --fields command
```

Only one route succeeded in the samples. The other two operations remain visible as gaps. Review `study/research.json`, the proposed `study/openapi.json` and the generated `coverage.json`. You can also supply explicit read requests with `research --get`. A saved OpenAPI file can be compiled directly when you already know the contract.

## Choose an integration

| Target | Starting point | What it provides |
|---|---|---|
| OpenAPI 3 | `generate --openapi api.yaml` | HTTP client with schema validation and typed flags |
| MCP | `generate --mcp profile.json` | One command per discovered tool, independent stdio or HTTP client |
| Existing CLI | `generate --cli git` | Help-based subcommands and explicit argument forwarding |
| Local app | `generate --app examples/words.json` | Named commands, direct argument templates and optional output checks |
| Blender | `generate --app blender` | Five commands to create, edit, inspect and render scenes |
| Repository | `generate ./project` | Detect a supported descriptor or provide a reviewed adapter |
| Website | [Page reader](examples/page-adapter.py) | An embedded Python adapter for title and headings |
| Game or SDK | [Scoreboard](examples/scoreboard-adapter.js) | REA-assisted discovery, Node adapter and verified mappings |

Prefix the commands with `cli-craft`. Add `--install` to build and install. See the [full walkthroughs](guides/generation.md) for prerequisites, syntax and limitations.

## Verification and scope

`--install` runs offline contract tests and a compiled schema check. `--verify` runs explicitly supplied backend checks. `--strict` requires a passing check for every inventory entry before installation. The inventory defines the denominator. A small inventory cannot establish full product coverage.

CLI Craft does not automatically infer every feature of an arbitrary site, binary or game. The agent investigates, maps and implements workflows beyond the supported input formats. [REA](https://github.com/morluto/rea) can provide evidence from local artifacts. The [CLI-Anything](https://github.com/HKUDS/CLI-Anything) methodology inspired the independent packages and backend testing.

Existing `mcp`, `openapi`, `app`, `matrix`, `audit` and `preview` commands remain available. Generated tools emit JSON or `--format ndjson`, RFC 9457 JSON errors with semantic exit codes, `--fields`, `--page-size` and progressive `--max-bytes` truncation, and pass `cli-craft audit run` at Gold (8/8 gates). Token cost depends on the model and workload.

[Testing](tests/TEST.md) · [Security and trust boundaries](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Apache 2.0](LICENSE)

### Installing an SDK artifact

The native CI matrix prepares OS-specific artifacts. On Linux or macOS, extract a trusted matching build, check the provenance and run `sh install-local.sh` from its directory. The installer checks the bundled SHA-256 and refuses to overwrite an existing executable. Pass an absolute bin directory for side-by-side testing. On Windows verify `cli-craft.exe` against SHA256SUMS before placing it on PATH. Source generation and compilation remain separate steps. The installed client does not need the builder, compiler or a shared Cli-craft runtime.

### 0.4.1

[Stage an update](guides/generation.md#updating-a-client-in-041) to keep local adapters and tests. The SDK counts metadata and the final newline in output budgets. An agent that receives `OUTPUT_AFTER_SUCCESS` should look up the completed operation before doing anything else.
