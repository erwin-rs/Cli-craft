---
name: cli-craft
description: Build a standalone command line client from an OpenAPI or Swagger description, an MCP server, a local app or script, an existing program, or a target without an API (with REA). Works on Windows, macOS and Linux without a compiler. Use it to create, migrate, verify or install such a client.
---

# Build a standalone client

Work only on targets that the user is allowed to use. Deliver an installed program that runs without Cli-craft, plus its project, `SKILL.md` and `coverage.json`.

## 1. Set up

1. Run `cli-craft --version`. If it is missing, follow `https://erwin-rs.github.io/Cli-craft/get-started.md`. Do not ask for Rust, a C compiler, Git, Node.js or Python first.
2. Run `cli-craft env check --json` and confirm `zero_install_ready: true`.
3. If the target really needs another tool, say why and offer the global and the temporary option from `cli-craft env check --for TOOL --json`.

## 2. Look at real behavior

- **It has an API**: start from authorized responses with `cli-craft research ROOT --get /path --output study`, then compare with `--docs spec.json`.
- **It has no API or CLI**: use REA with `cli-craft research TARGET --rea PRESET --output study` or `--rea-cmd`. Read `study/AGENT.md`, `research.json` and `rea.json`, including its limitations. Never invent an endpoint.
- Keep secrets out of arguments, logs and files. Pass variable names.

## 3. Generate

| Source | Command |
|---|---|
| OpenAPI 3 or Swagger 2 | `cli-craft generate --openapi FILE_OR_URL --credential-env SCHEME=VARIABLE --name NAME --install` |
| MCP server | `cli-craft generate --mcp PROFILE --name NAME --install` |
| Script or app | `cli-craft generate --app manifest.json --script adapter.ps1 --name NAME --install` (or `.sh`, `.py`, `.js`) |
| Existing program | `cli-craft generate --cli PROGRAM --name NAME --install` |
| Research folder or repository | `cli-craft generate PATH_OR_URL --name NAME --install` |

Add `--secrets-file FILE` when the user keeps credentials in one private file, so the client works without exported variables. For a local program that needs both typed commands and free arguments, use a manifest with a `passthrough` command instead of editing Rust.

Then read `gap_details` and `warnings` in the result. They are part of the answer.

## 4. Review the effects

This step protects the user's data. Do not skip it.

1. List the commands with `NAME schema --full --fields command,summary,destructive`.
2. For each command with `destructive: true` that only reads, regenerate with `--read-only COMMAND`. Check the description and the arguments. If you doubt, leave it.
3. For each command that spends money, sends messages, publishes or runs code without asking, regenerate with `--confirm COMMAND`.
4. For an existing program, use its subcommands: `--read-only "network ls" --confirm "network disconnect"`. The longest path wins, also after `run --`.
5. In a manifest, set `"read_only": true` or `"destructive": true|false` on every command.
6. `null` means that the effect is unknown. Do not report it as safe.

## 5. Verify

1. In an empty directory, run `NAME schema`, one `--dry-run` of a write, and one authorized read against the real backend.
2. Provoke one error, for example an unknown identifier, and check the exit code and message.
3. Run `cli-craft audit run --bin PATH --json`. For HTTP clients, `certifies` must be `interface+behavior`. For the others, the audit only covers the interface, so step 1 is the real evidence.
4. Use `--inventory FILE --verify` when there is a list of capabilities with expected results.

Never run a write to test it, unless the user authorized that exact action.

## Replace or update a client

- `--replace` rebuilds from scratch over an existing project and program, with a backup of both. Repeat every option that the client needs, because the contract is not copied. Your own files (keep sources and a `rebuild.sh` in `source/`), edited guides and the version return to the new project.
- `--update PROJECT --output NEW_DIR` refreshes the engine and keeps the contract. Edited engine files are listed and preserved.

## Report

State the program path, project path, build mode, what the client needs at run time, which commands you checked against the real backend, the effects that you changed, the gaps, and what you did not verify.
