# CLI generation test plan

1. Exercise source selection, typed schemas, naming, local references, invalid contracts, dry runs and collision handling.
2. Generate the Petstore project, test its embedded command catalog and compile the release binary. Call a loopback HTTP service, verify the actual request and reject bad parameters before transmission.
3. Discover an MCP server through stdio. Install the resulting client and call the server with fresh configuration. Exercise an HTTP server independently.
4. Create a manifest integration and discover a command-line program. Execute real subprocesses and inspect output from a different directory.
5. Move the projects away, use a fresh HOME with a restricted PATH and verify that neither the original descriptor nor the generator is needed.
6. Check generated help, schemas, SKILL.md, errors, dry runs, installation conflicts and redaction. Run Rust formatting, Clippy, tests, the Go viewer checks and browser tests for the public site.

Each generated project also includes its own offline contract tests. A successful contract check alone does not establish that a backend is installed.

## Reproduce

| Command | What it proves |
|---|---|
| `cargo test --locked` | Units, generation and the approved byte-for-byte cases in `spec/` |
| `python3 tests/regressions.py target/release/cli-craft` | Every defect found in a release stays fixed. Also runs on macOS and Windows |
| `python3 tests/agent_contract.py target/release/cli-craft` | Credentials, write gates, deadlines and output budgets |
| `python3 tests/standalone.py target/release/cli-craft` | Clients work after Cli-craft and their sources are gone |
| `python3 tests/compiled.py target/release/cli-craft` | The emitted Rust source compiles and behaves like the packed client |
| `python3 tests/real_apis.py target/release/cli-craft` | Nine complete public API descriptions convert without a gap (downloads them) |
| `cd viewer-go && go vet ./... && go test -race ./...` | The optional viewer |

Build both programs first with `cargo build --locked --release --bins`. The Python suites need Python 3, Git and Node.js. `compiled.py` also needs Rust. `regressions.py` tests PowerShell adapters when `pwsh` or Windows PowerShell is present.

For site checks, serve `site/` on loopback and run `uv run --with playwright python tests/site.py http://127.0.0.1:8127` with Chrome installed. The tests cover all recipes, keyboard-accessible controls, clipboard output, FAQ and overflow at four viewport widths.
