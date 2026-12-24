# Security and trust boundaries

Cli-craft 0.6 runs on Windows, macOS and Linux with the permissions of the caller. Use test accounts and the smallest permissions that work. Run programs that you do not trust in a separate machine or container.

## What Cli-craft does for you

- Installers verify the SHA-256 of the archive and stop when they cannot. Releases carry a build attestation: `gh attestation verify FILE --repo erwin-rs/Cli-craft`.
- Generated clients send credentials only to the host of their contract, never over `http://` to another machine, and hide them if the backend repeats them.
- Commands that may change data need `--yes`. An unknown effect is reported as `null`, never as safe.
- Programs in `./.cli-craft-tools/` do not run unless you chose that directory.
- `audit` gives the audited program a clean environment, without your tokens. It does not isolate files or network.
- REA runs in a pinned version.

## What stays your responsibility

- `generate --cli` runs the help of a program. MCP discovery starts the configured server or contacts its address. `audit` runs its target. A temporary directory is not isolation.
- Read descriptions, manifests, adapter scripts and verification cases before you use them. A manifest can start an interpreter.
- REA evidence can contain code, paths, personal data and secrets. Keep the study directory private.
- Never put credentials in arguments, descriptions, defaults or examples. Other processes can read arguments. Name environment variables instead.
- Effects come from declarations: the HTTP method, the annotations of an MCP server, or your manifest. A wrong declaration gives a wrong answer. Review them with `schema` and correct them with `--read-only` and `--confirm`.
- Hiding by field name cannot find a secret inside free text.
- `--verify` performs real operations. Keep backups, because Cli-craft cannot undo an external action.

## Report a problem

Use [private vulnerability reporting](https://github.com/erwin-rs/Cli-craft/security/advisories/new). Include the version, a reproduction without real data, and the expected result. Do not post secrets in public issues.
