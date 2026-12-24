# Install Cli-craft 0.5 natively (Windows, macOS, Linux — zero compilers required)

Cli-craft (`0.5.0`) is a **cross-platform, native-first CLI builder**. Prebuilt release archives include both `cli-craft` and `cli-craft-runtime`, so an AI agent or developer can download, verify, build, test, and install standalone native CLIs **without installing Rust, a C compiler, Git, Node.js, or Python first**.

Run commands on the user's machine when installing locally. A hosted sandbox only installs into that sandbox.

## 1. Check if Cli-craft is already installed

### Windows (PowerShell)

```powershell
Get-Command cli-craft -ErrorAction SilentlyContinue
cli-craft --version
```

### Linux / macOS

```sh
command -v cli-craft && cli-craft --version
```

If version `0.5.0` is already installed, run `cli-craft env check --json` and skip to Step 3.

## 2. Zero-install native download (no Rust, no Git, no C compiler)

### Windows (built-in PowerShell on Windows 10/11)

```powershell
irm https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.ps1 -OutFile get-cli-craft.ps1
# Global user install (%LOCALAPPDATA%\cli-craft\bin, no admin needed):
.\get-cli-craft.ps1 -AddToPath
# OR project-local / temporary install (no global changes):
# .\get-cli-craft.ps1 -Local
# .\get-cli-craft.ps1 -Temp
```

### Linux & macOS (built-in `curl` + `tar`)

```sh
# Global user install (~/.local/bin):
curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.sh | sh
# OR project-local / temporary install:
# curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/scripts/get-cli-craft.sh | CLI_CRAFT_INSTALL_DIR="$PWD/.cli-craft-tools/bin" sh
```

For a project-local install, run `.\.cli-craft-tools\bin\cli-craft.exe` on Windows or `./.cli-craft-tools/bin/cli-craft` on Linux and macOS. The Windows download script selects the revised v0.5.0 installer automatically.

### Verify native readiness

```sh
cli-craft env check --json
```

Confirm `"zero_install_ready": true` and `"default_build_mode": "pack"`. Avoid `sudo` or admin elevation. Only install external tools (Node.js for REA reverse engineering, Rust + C toolchain for optional `--build-mode compile`, Python/Node for specific adapters) when a target strictly requires them — `cli-craft env check --for <tool> --json` reports both **global** and **temporary / project-local** (`.cli-craft-tools/`) setup options.

## 3. Build and verify an independent standalone CLI

Fetch the sample OpenAPI spec (or use any local spec) and build a standalone native CLI with zero compiler:

### Windows (PowerShell)

```powershell
Invoke-WebRequest -UseBasicParsing https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/examples/petstore.json -OutFile petstore.json
cli-craft generate --openapi petstore.json --name craft-demo --install --json
craft-demo pets list --limit 3 --dry-run
cli-craft audit run --bin "$env:LOCALAPPDATA\cli-craft\bin\craft-demo.exe" --runs 3 --json
```

### Linux / macOS

```sh
curl -fsSL https://raw.githubusercontent.com/erwin-rs/Cli-craft/main/examples/petstore.json -o petstore.json
cli-craft generate --openapi petstore.json --name craft-demo --install --json
demo_dir=$(mktemp -d)
(cd "$demo_dir" && env -i HOME="$demo_dir" PATH="$HOME/.local/bin" "$HOME/.local/bin/craft-demo" pets list --limit 3 --dry-run)
rmdir "$demo_dir"
cli-craft audit run --bin "$HOME/.local/bin/craft-demo" --runs 3 --json
```

Expect a JSON plan for `GET /pets` with integer `limit: 3`, `"build_mode": "pack"`, `"zero_install": true`, and a `Gold` conformance audit (`8/8` gates). The generated CLI runs without `cli-craft` or the original spec file.

## 4. Build a CLI from scratch for a real target (including REA reverse engineering)

Read `https://github.com/erwin-rs/Cli-craft/blob/main/skills/cli-craft/SKILL.md`:
- **Target exposes an API**: observe authorized real responses with `cli-craft research URL --get /path --output study`, then compare docs with `--docs`.
- **Target has NO CLI or public API (desktop app, Electron app, website, game, binary)**: apply reverse engineering with **[REA](https://github.com/morluto/rea)** via `cli-craft env check --for rea --json` and `cli-craft research <target> --rea <preset>|--rea-cmd <cmd>|--rea-evidence <file> --output study`.
- After installation, call the generated command directly.
