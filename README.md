# Cli-craft

Cli-craft is a Rust command-line tool for AI agents and scripts. Use it to call Model Context Protocol (MCP) tools, inspect OpenAPI operations or run a local program from a manifest. You can also audit a CLI to see how it behaves when a script calls it.

[Interactive examples](https://fedeclavero.github.io/Cli-craft/#examples) · [Command reference](./SKILL.md) · [Test cases](./spec/cases/)

## Set up with an AI agent

Paste this prompt into an agent that can read web pages and run commands on your machine.

```text
Read https://fedeclavero.github.io/Cli-craft/get-started.md and set up Cli-craft on my machine. Verify the installation and show me a local example.
```

[Read the setup guide](./site/get-started.md) or [copy the prompt from the website](https://fedeclavero.github.io/Cli-craft/#install). The guide checks for an existing install, uses the v0.1.0 tag on Linux and verifies the CLI with a dry run.

## Install from source

On Linux, start with Git and a current stable [Rust toolchain](https://rustup.rs/) with Cargo. The MCP session daemon uses Unix sockets. Go is only needed for the optional preview viewer.

```sh
git clone https://github.com/fedeclavero/Cli-craft.git
cd Cli-craft
cargo install --path . --locked
cli-craft --version
```

Expect `cli-craft 0.1.0`. If your shell can't find the binary, check that `~/.cargo/bin` is on your `PATH`. To build a local copy without installing it, run `cargo build --release --locked` and use `./target/release/cli-craft`.

## Try a local example

Which endpoints does the sample Petstore API expose? From the repository root, ask for just the method, path and operation ID.

```sh
cli-craft openapi inspect \
  --spec spec/cases/24-openapi-inspect-fields.in/petstore.json \
  --fields method,path,id --format toon
```

```text
items[3]{method,path,id}:
  GET,/pets,listPets
  POST,/pets,createPet
  DELETE,/pets/{id},deletePet
total: 3
has_more: false
next_cursor: null
```

Use the first ID to plan a request for three pets. The example uses a placeholder host. Keep `--dry-run` to inspect the request locally.

```sh
cli-craft openapi call \
  --spec spec/cases/24-openapi-inspect-fields.in/petstore.json \
  --operation listPets --params '{"limit":3}' --dry-run --json
```

The plan includes the method `GET`, the URL `https://api.example.com/v1/pets` and the query parameter `limit=3`.

## Connect an MCP server

Cli-craft supports stdio and Streamable HTTP. Preview a stdio profile with the following command. Replace `docs-server` with the name of a server executable you use, then omit `--dry-run` to save the profile.

```sh
cli-craft mcp register --name docs --transport stdio --command docs-server --dry-run --json
```

Once you've registered a working server, list its tools and look up the arguments for `mcp call`.

```sh
cli-craft mcp tools --server docs --fields name,description --json
cli-craft schema mcp.call --json
```

## Use the output in a script

```sh
cli-craft schema --fields command,read_only --limit 4 --format ndjson
```

```jsonl
{"command":"version","read_only":true}
{"command":"schema","read_only":true}
{"command":"skill.render","read_only":false}
{"command":"config.path","read_only":true}
```

NDJSON emits one record per line. Use `--json` for a single object with pagination metadata. Pass its `next_cursor` back as `--cursor` for the next page. The [command reference](./SKILL.md) lists output flags and exit codes.

## Audit a CLI

The auditor runs the target program in temporary working and configuration directories. Choose a binary you trust. To inspect the rules and run the checks against Cli-craft itself, use the installed binary.

```sh
cli-craft audit list-rules --kind gate --fields id,code --format toon
cli-craft audit run --bin "$(command -v cli-craft)" --runs 5 --json
```

The report includes the result of each of the eight required checks, a score under [the project's rubric](./src/audit/rules.rs) and startup times for the machine that ran the test. See [the audit implementation](./src/audit/runner.rs) for the probes and scoring logic.

## Local apps and previews

- `app validate` checks a manifest. `app run` passes the declared arguments directly to the program. See the [SVG export example](./spec/cases/28-app-run-dry-run.in/convert_manifest.json).
- `matrix can` looks up providers for a task. `matrix preflight` checks for missing capabilities.
- `preview capture` packages an artifact and its metadata. `preview inspect` reads a bundle or session.

To open the included sample bundle in a browser, run the [viewer](./viewer-go/) with Go 1.23.6 or later and open the loopback URL it prints.

```sh
cd viewer-go
go run . --root fixtures/sample-bundle --verbose
```

## Further reading

The [step-by-step guides](./guides/) are available in Spanish. They cover setup, integrations, audits, previews and terminology.

[Contributing](./CONTRIBUTING.md) · [Security policy](./SECURITY.md) · [Apache 2.0 license](./LICENSE)
