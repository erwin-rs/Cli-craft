# CLI generation test plan

1. Exercise source selection, typed schemas, naming, local references, invalid contracts, dry runs and collision handling.
2. Generate the Petstore project, test its embedded command catalog and compile the release binary. Call a loopback HTTP service, verify the actual request and reject bad parameters before transmission.
3. Discover an MCP server through stdio. Install the resulting client and call the server with fresh configuration. Exercise an HTTP server independently.
4. Create a manifest integration and discover a command-line program. Execute real subprocesses and inspect output from a different directory.
5. Move the projects away, use a fresh HOME with a restricted PATH and verify that neither the original descriptor nor the generator is needed.
6. Check generated help, schemas, SKILL.md, errors, dry runs, installation conflicts and redaction. Run Rust formatting, Clippy, tests, the Go viewer checks and browser tests for the public site.

Each generated project also includes its own offline contract tests. A successful contract check alone does not establish that a backend is installed.

## Reproduce

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
python3 tests/standalone.py ./target/release/cli-craft
./target/release/cli-craft audit run --bin "$PWD/target/release/cli-craft" --runs 5 --json
(cd viewer-go && go vet ./... && go test -race ./...)
```

The standalone suite requires Python 3, GNU coreutils, Git, Node.js and a native build toolchain. It runs local HTTP and MCP processes. It removes the generated projects and source profiles before retesting the binaries with a restricted PATH. The repository's sample server and game module remain available as real backend dependencies. An intentional mismatch must block installation.

For site checks, serve site/ on loopback and run `uv run --with playwright python tests/site.py http://127.0.0.1:8127` with Chrome installed. The tests cover all recipes, keyboard-accessible controls, clipboard output, FAQ and overflow at four viewport widths.

## Local 0.2.0 verification

- 78 existing Rust tests and 5 generator integration tests passed.
- Nine installed tools passed the isolation suite, including stdio and HTTP MCP, API clients, HTML, the scoreboard, Git and wc. Blender is exercised in dry-run mode in that suite.
- Additional local integration with Blender 4.3.2 on Linux ran all five operations in the guide. The saved scene reopened with the added object and material. Cycles produced a 160 × 120 PNG.
- REA 7.1.0 returned two callable exports for the local scoreboard. The reviewed adapter passed both strict inventory checks.
- Browser checks passed at 320, 390, 768 and 1440 CSS pixels. Live third-party accounts and full product feature sets are outside these checks.
