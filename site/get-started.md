# Install Cli-craft 0.3 and verify an independent client

Use this guide on Linux with a stable Rust toolchain (1.89+), a C compiler and Git. CMake and GNU coreutils are not required (`ring` TLS and native Rust timeouts are built in). Run commands on the user's machine when installing locally. A hosted sandbox only installs into that sandbox.

## Check the environment

```sh
uname -s
git --version
cargo --version
rustc --version
cc --version
command -v cli-craft && cli-craft --version
```

If version 0.3.0 is installed, use it. Respect existing worktrees and custom installations. Clone into a fresh directory if you need the source or the examples.

```sh
git clone --depth 1 https://github.com/fedeclavero/Cli-craft.git
cd Cli-craft
cargo install --path . --locked
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
cli-craft --version
cli-craft schema generate --json
```

Avoid sudo. The first Cargo build downloads dependencies; subsequent standalone builds share a cached target directory under `$XDG_CACHE_HOME/cli-craft/target`. Report any missing prerequisites accurately.

## Verify independence and conformance

The following example creates a new Rust package in `~/cli-projects/craft-demo` and installs the executable in `~/.local/bin`. If the path exists, choose another unused name consistently. From the cloned repository run these commands.

```sh
cli-craft generate --openapi examples/petstore.json --name craft-demo --install --json
demo_dir=$(mktemp -d)
(
  cd "$demo_dir" &&
  env -i HOME="$demo_dir" PATH="$HOME/.local/bin" "$HOME/.local/bin/craft-demo" pets list --limit 3 --dry-run
)
rmdir "$demo_dir"
cli-craft audit run --bin "$HOME/.local/bin/craft-demo" --runs 3 --json
```

Expect a JSON plan for `GET /pets` with an integer `limit` of `3`, and a `Gold` conformance audit result (`8/8` gates). The example host is a placeholder, so no live HTTP call is needed. Show the user the generated project, `SKILL.md`, `coverage.json`, `NOTICE` and executable path. The demo can run without the generator or original API file.

## Build a real target

Read https://github.com/fedeclavero/Cli-craft/blob/main/skills/cli-craft/SKILL.md. Observe authorized behavior first. Compare with documentation second. Use the agent to design an adapter for undocumented integrations and record missing capabilities. REA is optional for local artifact analysis. Do not confuse a contract check with a backend verification. After installation the agent should call the generated command directly.
