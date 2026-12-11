# Set up Cli-craft with an AI agent

Install Cli-craft for the current user, verify the executable and show one local example. Cli-craft is a Rust CLI for calling MCP tools, inspecting OpenAPI specs and running local programs. This guide targets version 0.1.0 on Linux.

Work in a terminal on the user's machine. If you only have a hosted sandbox or chat access, tell the user where you can run commands and give them the steps to run locally. An installation in a sandbox won't put Cli-craft on their computer.

## 1. Check for an existing installation

```sh
uname -s
command -v cli-craft
```

If the command returns a path, run `cli-craft --version`. If you find version 0.1.0, skip to verification. If another version is installed, report it and check with the user before replacing it. If the command is missing, check whether the Cargo bin directory below already contains `cli-craft` before building it again.

These instructions use a Linux shell. On Windows, use an existing WSL Linux environment if that's where the user wants the CLI. For a different environment, explain that this recipe was tested on Linux.

## 2. Install the tagged version

Check the build tools first.

```sh
git --version
rustc --version
cargo --version
cc --version
```

Use a current stable [Rust toolchain](https://rustup.rs/) with Cargo, Git and a C linker. If a prerequisite is missing, explain which one and get permission before installing it. Go is optional and only needed for the browser viewer.

Run the following command as the current user from a neutral directory such as the home directory. Cargo fetches the tagged source and builds it with the project's lockfile. No separate clone is needed.

```sh
cargo install --git https://github.com/fedeclavero/Cli-craft.git --tag v0.1.0 --locked cli-craft
```

If Cargo fails, report the failing step and the relevant error. Don't retry with `sudo` or `--force`.

### If the shell can't find the binary

Cargo normally installs to `~/.cargo/bin`. Check the destination in Cargo's output if the user has a custom install root. For the usual environment variables, try this in the current shell.

```sh
bin_dir="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin"
test -x "$bin_dir/cli-craft" && export PATH="$bin_dir:$PATH"
```

This changes only the current session. If a fresh terminal still can't find the binary, tell the user which directory to add to their PATH. Ask before editing shell startup files.

## 3. Verify the installation

From outside the source tree, run each command and check that it exits with status 0.

```sh
command -v cli-craft
cli-craft --version
cli-craft schema --fields command,read_only --limit 3 --json
```

Expect a path, `cli-craft 0.1.0` and a JSON object. The first three entries in `items` should be `version`, `schema` and `skill.render`. The first two are read-only. The third can write a file.

## 4. Show a local example

Preview a configuration change without saving it.

```sh
cli-craft config set --key theme --value dark --dry-run --json
```

Look for `"dry_run":true` and a `config.set` entry in `planned_actions`. Keep the dry run flag. No API token or MCP server is needed.

Report the executable path, version and actual result to the user. Mention any remaining PATH issue. If a check failed, say which one and what would fix it.

## Using Cli-craft for the next task

- Discover commands with `cli-craft schema --json`. Use `cli-craft schema openapi.call --json` to inspect the arguments for one operation.
- For a local OpenAPI 3.x JSON file, use `cli-craft openapi inspect --spec petstore.json --fields method,path,id --json`. Substitute the user's file path. The [Petstore walkthrough](https://github.com/fedeclavero/Cli-craft#try-a-local-example) uses a fixture in the source repository.
- For an existing MCP setup, `cli-craft mcp list --json` lists registered servers. Ask which server to use before connecting. Keep credentials out of chat.
- For scripts, check the exit status before parsing stdout. On failure, read the error on stderr. Use `--fields` and `--limit` to request just the data you need.

See the [command reference](https://github.com/fedeclavero/Cli-craft/blob/main/SKILL.md) for the full list of commands, flags and exit codes.
