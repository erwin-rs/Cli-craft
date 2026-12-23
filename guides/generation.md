# Generation reference

This guide targets Cli-craft 0.4 on Linux. Commands assume the repository root and a PATH that includes the Cargo bin directory and `~/.local/bin`. Always use trusted build directories. First builds need a stable Rust (1.89+) and C toolchain plus access to the locked crates or a populated Cargo cache — CMake and GNU coreutils are not required (`ring` TLS and native Rust timeouts are built in). Subsequent standalone builds reuse `$XDG_CACHE_HOME/cli-craft/target`.

## The package boundary

```text
~/cli-projects/NAME/
  Cargo.toml           standalone Rust workspace
  Cargo.lock           pinned dependency graph
  commands.json        editable contract embedded by rustc
  src/main.rs          option parsing, validation, output and tests
  src/backend.rs       selected backend client
  SKILL.md             target-specific agent instructions
  coverage.json        mapped, verified, failed and missing capabilities
  README.md, TEST.md, LICENSE, NOTICE
~/.local/bin/NAME      executable installed by --install
```

Additional files depend on the integration. MCP includes the transport source. Script adapters and the Blender Python program are embedded in the executable. The client has no path dependency on the generator. Rebuild after editing the project. Run `cargo test --release --locked` and `cargo build --release --locked` from its root. Keep package source in your own repository when evolving custom logic.

Use a unique lowercase executable name. Generation refuses existing output paths and installed files. Use a new directory to regenerate, compare the command contracts, merge intentional changes and test before replacing an installed version. If verification fails, source remains available for inspection. Keep the generator and its output projects in distinct directories.

## Research before documentation

For APIs, prefer observed responses from a permitted test account. `research` supports explicit GETs, imported sanitized observations, or both. It never guesses a route. Use HTTPS or loopback for GETs. Supply the bearer variable name through `--auth-env`. Put credentials in the environment. Pass literal paths without queries to `--get`. Use observations for parameterized routes, different query values and write workflows.

```sh
cli-craft research https://api.example.com/v1 \
  --observations examples/observations.json \
  --docs examples/petstore.json --output api-study
```

The input is a JSON array. Each record needs a method, sanitized path, integer HTTP status and JSON response. You can include an operationId, path_params, query or JSON body.

```json
[
  {"method":"GET","path":"/pets/{id}","path_params":{"id":"123"},"status":200,"response":{"name":"Sol","age":3}},
  {"method":"GET","path":"/pets/{id}","path_params":{"id":"456"},"status":404,"response":{"message":"missing"}}
]
```

The first pass groups by route, method and status and records the types seen at nested field paths. An asterisk represents array elements. The HTTP draft includes only operations with a 2xx response. Request query/path values and JSON bodies are inferred with nested object properties and array item types. Review optional fields, enums, units, pagination, permission differences and operation names. Literal GET paths remain literal until you replace variable segments with templates. Non-JSON error or HTML responses are recorded as metadata rather than aborting the study.

The second pass compares the observations with a local OpenAPI document. It reports undocumented fields, mismatched types, unobserved declarations and missing status codes. The comparison covers direct JSON properties and array items, not every JSON Schema composition. Neither an absent field nor an empty array proves a capability does not exist. A 403 is evidence of a failed request in this environment. It stays a gap unless a successful observation exists. Document changes and reconcile ambiguities before distribution.

Review the generated files before compiling. A workspace with only errors has no successful commands and cannot yield a usable HTTP client.

```sh
cli-craft generate api-study --inventory api-study/inventory.json \
  --name observed-pets --check
```

### OpenAPI client

```sh
cli-craft generate --from openapi --source examples/petstore.json --name pet-demo --install
pet-demo pets list --limit 3 --dry-run
pet-demo pets create --body '{"name":"Sol"}' --dry-run
pet-demo schema pets delete
```

OpenAPI 3 JSON and YAML support path, query and header inputs, repeated form query arrays, `application/json` (and `*+json`) bodies, preserved parameter descriptions/defaults and `servers[0].variables` default substitution. Simple CRUD IDs generate resource verbs. Other IDs become kebab-case names. Inspect the exact mapping with `schema`. Conflicting global options get an `arg-` prefix. Parameters retain their wire names in JSON input. Local finite JSON pointers are resolved. Operations that use unsupported features (such as `multipart/form-data`, `cookie` parameters, unsupported styles or recursive `$ref`) are skipped instead of aborting the whole spec and recorded as documented `gap` entries in `coverage.json`. The client uses the first applicable server URL or a runtime override. Bearer authentication uses `--auth-env NAME` and refuses cleartext `http://` to non-loopback hosts unless `--allow-insecure-http` is explicitly passed. Use a reviewed adapter for OAuth refresh, custom signing, streaming or binary downloads. The generated HTTP client disables redirects and limits response text to 16 MiB.

### MCP

```sh
cli-craft mcp register --name example-notes --transport stdio \
  --command python3 --args "$PWD/examples/notes-server.py"
cli-craft generate --mcp example-notes --name notes --install
notes count-words --text "hello from terminal"
```

The result is `{"words":3}`. The example backend is a real Python process using the MCP stdio protocol. Keep its original script available. Use absolute paths to server files. The client does not consult Cli-craft profiles, caches or daemons. A new session starts per invocation. Session-dependent tools need a custom workflow.

Alternatively pass one profile file directly. Stdio accepts `command` and an array of `args`. An HTTP profile looks like this.

```json
{"transport":"http","url":"https://example.org/mcp","header_env":{"Authorization":"MCP_AUTHORIZATION"}}
```

Set the full header value in the environment at discovery and execution. Profiles containing inline environment overrides or raw headers are rejected. Review server descriptions, tool schemas and arguments before sharing the project. Use only trusted servers. The transport supports JSON and bounded HTTP event responses.

### Existing programs and repositories

```sh
cli-craft generate --cli git --name git-client --install
git-client status -- --short
git-client run -- --version
cli-craft generate --app examples/words.json --name words --install
words count --file README.md
```

An executable probe runs `--help` with a temporary HOME and a timeout. Common English command headings produce named operations. `run --` forwards raw backend arguments and `backend-help` shows native help. Direct forwarding retains the permissions of the original executable. For typed options use a manifest like [words.json](../examples/words.json). Place optional values in the same argv element as their flag. Missing optional placeholders omit that element. Verified output files must use new paths. Manifest path checks reject traversal components but are not a filesystem sandbox.

For local directories or GitHub HTTPS repository URLs, generator discovery checks the root and docs, api, spec, src and openapi directories for a single cli-craft.json or recognized OpenAPI file. A GitHub URL triggers a temporary shallow clone. Select the descriptor directly if multiple candidates exist. When no usable contract exists, follow [the agent workflow](agent-workflow.md) and supply `generate ./repository --adapter reviewed.json`. Review executable paths and all templates. A repository alone cannot establish a complete integration.

### Blender

```sh
cli-craft generate --app blender --install
blender-cli scene create --output first.blend
blender-cli object add --input first.blend --output second.blend --shape sphere --name Test --x 2
blender-cli material create --input second.blend --output final.blend --object Test --name Red --r 1 --g 0 --b 0
blender-cli scene inspect --input final.blend
blender-cli render --input final.blend --output result.png --width 160 --height 120 --samples 2
```

Use Blender on PATH. The integration starts in background mode with factory settings and automatic scripts disabled. It uses explicit scene files for state, renders with Cycles on CPU and checks file signatures. This is a five-command integration. It does not expose every Blender operator. Only load trusted scenes.

### Websites

```sh
cli-craft generate --app examples/page-app.json --script examples/page-adapter.py --name web-reader --install
web-reader page title --url https://erwin-rs.github.io/Cli-craft/
web-reader page headings --url https://erwin-rs.github.io/Cli-craft/ --fields text
```

This Python example reads server-rendered HTML from a selected URL. It does not execute browser JavaScript. For interactive web workflows, use a permitted test account, observe actual behavior, then implement a dedicated integration against the supported interface. Keep credentials and session files out of contracts and command arguments.

### Games, SDKs and optional REA integration

The included local scoreboard exposes two functions. With Node and the REA CLI installed, analyze its exports, review the resulting inventory, then use the checked-in adapter and test cases.

```sh
export SCOREBOARD_MODULE="$PWD/examples/scoreboard/game.js"
cli-craft research examples/scoreboard --rea javascript --output game-study
cat game-study/inventory.json
cli-craft generate --app examples/scoreboard-app.json \
  --script examples/scoreboard-adapter.js --evidence game-study/rea.json \
  --inventory examples/scoreboard-inventory.json --verify --strict \
  --name scores --install
scores best --scores '[{"name":"Sol","points":4},{"name":"Paz","points":8}]'
```

The backend returns `{"name":"Paz","points":8}`. The script is embedded. Node and the selected game module remain runtime dependencies. The research step calls REA directly. JavaScript collects callable export candidates from the graph. Contract mode reads local OpenAPI JSON declarations. Desktop mode reports runtime evidence for agent review. REA evidence can contain private information, so keep it out of version control. The generated contract records only its SHA-256 when requested. An agent must confirm the behavior and connect candidates to commands.

For your own module, write an app manifest with binary `python3` or `node` and pass the corresponding .py or .js adapter via `--script`. Use a nonempty argv label per command. In script mode the interpreter receives the embedded code, command name and JSON parameters. Read them from Python sys.argv[1:] or Node process.argv.slice(1). Print JSON to stdout and exit nonzero on errors. Use environment variables for credentials. For richer clients you can edit the standalone Rust project directly.

## Coverage and release checks

An inventory must map each emitted command. Keep missing capabilities as null. Use distinct ids, include the source of the observation, and add safe checks only for a dedicated test backend. The following represents one mapped function and one outstanding gap.

```json
[
  {"id":"word-count","command":"count-words","source":"observed","check":{"params":{"text":"two words"},"expect":{"words":2}}},
  {"id":"export","command":null,"source":"requires another permission"}
]
```

- `--inventory FILE` reconciles the catalog. Review coverage.json in the emitted project.
- `--verify` executes each check against the compiled client before installation. Optional check fields include base_url and auth_env. Object expectations are recursive subsets. Arrays and primitives must match. Missing checks stay mapped. Failed checks prevent installation.
- `--strict` also blocks untested or unmapped entries. Checks never add --yes automatically. Test destructive workflows in a dedicated disposable environment with your own integration suite.
- `--dry-run` on the generator previews actions without executing probes, building or writing. On generated clients it validates the input schema and shows a plan. It does not verify live credentials, availability or backend-specific effects.

The generated client defaults to compact JSON (or `--format ndjson`) and emits RFC 9457 JSON errors to stderr with semantic exit codes (`0`/`1`/`2`/`3`/`4`/`5`/`6`). Use `--stdin` with an object or `--params` instead of mixing inputs. `--fields` selects top-level keys. `--page-size` and `--offset` slice returned arrays locally, while `schema` also accepts `--limit` and `--search`. API pagination still uses the operation's own parameters. When the `--max-bytes` budget is exceeded on arrays, a progressive truncation envelope preserves the items that fit alongside `size_hint` and `recovery_hint`. Use the specific command schema on demand instead of loading the whole catalog. Test live behavior separately from interface conformance.

Run [the release checks](../tests/TEST.md) before publishing. Compare the same task, permissions, response content and tokenizer when measuring savings. The legacy MCP catalog estimate uses bytes divided by four and is not a measurement of end-to-end usage.

## Native and agent workflows in 0.4

Keep the application and its domain commands independent. Prefer an existing native command with a tested machine interface. For missing workflows, use the supported API, local code or a reviewed adapter. Use MCP for server-only tools or an active session for state. Use REA during discovery, compare its candidates with real results and retain a reviewed inventory. Every installed client carries its own contract.

For OpenAPI, inspect operation and root security. Use `generate --openapi api.json --credential-env riot=RIOT_API_KEY --name game-api --install` to map a security scheme to a variable name. `--header-env X-Riot-Token=RIOT_API_KEY` also works. Never supply the value on the command line. For a single scheme the client accepts `--auth-env NAME`. HTTP Basic reads user:password, bearer reads a token, and API keys use the declared query or header location. Query strings can appear in upstream logs. A security group requires all its credentials. Alternatives are tried in document order, with anonymous access only if allowed. Unsupported schemes are gaps. Use a reviewed OpenAPI document and trusted server addresses.

POST, PUT, PATCH and DELETE require `--yes` after a dry run and authorization. Only exempt a verified read-only POST using `generate --read-only-post /search`. Treat uncertain write outcomes as pending until checked. `offline_checks` covers build and local checks. `checked` remains a compatibility alias. `verified` counts inventory cases matched against actual backend results. Audit scores describe interface probes.

Use `schema --fields command --limit 20 --offset 0 --max-bytes 2048`. Fetch one schema before execution. `--items-path /data/results` selects a nested list to page locally. Use server cursors for remote pagination. If output is truncated, inspect next_offset and shown_items before advancing. Tiny budgets may return only a marker or an error. Use `--result-file NEW_PATH` for a private file with the selected result. Capture limits still apply. `--deadline-ms 120000` overrides the backend wait (1 to 86400000 ms, per exchange for MCP). A process wrapper can run `run --native -- ARGS` for the original stdin, stdout, stderr and exit status, including streaming and binary data. This explicit native mode delegates output, confirmation and timing to the program. Use it only for reviewed native commands.

## Updating a client in 0.4.1

Use `cli-craft generate --update OLD_DIR --output NEW_DIR` on a trusted 0.4.x project. Put NEW_DIR outside OLD_DIR. Review the staged diff before using `--check` because Cargo will build the project's own source and tests. The SDK patches the 0.4.0 response code in place in the **new copy**, without changing the application version, command definitions, adapter, flags or backend. It stops on conflicting edits, links or unsupported versions. Current projects can be staged again. To change the service contract, regenerate from its original source separately. The update copies project files except revision control, build output, dependency caches, dotenv files and the coverage lock. Inspect `skipped_paths` and keep the copy private. `previously_verified` describes saved evidence. Only `--verify --inventory FILE` runs checks again.

The SDK and generated clients reserve the final newline in `--max-bytes`. Allow at least 19 bytes, or 64 for a possible write or a file receipt. If an operation succeeds but a filter or output write fails, `OUTPUT_AFTER_SUCCESS` carries `details.backend_succeeded` and a short result ID when available. Reconcile the result by reading its state. Never repeat a mutation to fix presentation. To retain the full response use `--result-file NEW_PATH` without filters before you run it.

The display budget is optional. Omitting `--max-bytes` returns the selected data in full within the capture limit. The default capture limit protects memory. If you expect a larger payload, set `--capture-bytes 67108864 --result-file response.json` before the call for up to 64 MiB. JSON parsing needs additional memory. Omit field and page selectors to keep the complete redacted response. For large streams, use the native application's file output directly. A native stream bypasses client capture and redaction.
