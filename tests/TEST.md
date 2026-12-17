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

The standalone suite requires Python 3, Git, Node.js and a native Rust/C build toolchain (no CMake or GNU `timeout` needed). It runs local HTTP and MCP processes, checks Gold conformance audit on generated CLIs, checks real `BLENDER` magic bytes, and removes the generated projects and source profiles before retesting the binaries with a restricted PATH. The repository's sample server and game module remain available as real backend dependencies. An intentional mismatch must block installation.

For site checks, serve `site/` on loopback and run `uv run --with playwright python tests/site.py http://127.0.0.1:8127` with Chrome installed. The tests cover all recipes, keyboard-accessible controls, clipboard output, FAQ and overflow at four viewport widths.

## Local 0.3.0 verification

- 81 Rust library tests, 1 Clap↔Registry parity test, 10 generator integration tests, and 32 byte-for-byte spec case integration tests (`tests/spec_cases.rs`) passed.
- Ten installed tools passed the isolation suite, including stdio and HTTP MCP, API clients, HTML, the scoreboard, Git, wc, and `BLENDER` magic verification. Generated `petstore` passed `cli-craft audit run` at Gold (`8/8` gates), and `/usr/bin/ls` honestly failed Gate G7.
- Go viewer (`viewer-go`) passed `gofmt`, `go vet`, and `go test -race` including `/api/session`, `Content-Security-Policy: sandbox`, and real Rust `preview capture` bundle/session compatibility.
- Zero `aws-lc-sys` / `cmake` entries remain in `Cargo.lock` or `templates/native/lock.in`.
- Browser checks passed at 320, 390, 768 and 1440 CSS pixels. Live third-party accounts and full product feature sets are outside these checks.
