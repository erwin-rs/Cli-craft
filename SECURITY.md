# Security and trust boundaries

Cli-craft 0.3 targets Linux. It runs with the permissions of the caller. Use a disposable workspace, test accounts and the minimum required permissions. Run untrusted programs only in a separate environment intended for that purpose.

- `generate --cli` executes a help probe. MCP discovery starts the configured program or contacts the named service. The audit command also executes its target. A temporary working directory does not isolate a process from the operating system.
- Inspect descriptors, arguments, schemas, repositories, adapter scripts, build directories and verification cases before use. A manifest can run an interpreter. The absence of shell interpolation does not make a malicious program safe.
- The research command fetches only explicit GET paths when requested. It can invoke REA on a selected local artifact. Raw REA evidence can contain code, paths, personal records and secrets. Keep the study folder private. Do not commit it. Response field names can also carry identifiers.
- Never put credentials in command arguments, descriptions, defaults, profile arguments, example responses or inventories. Prefer inherited environment variables and dedicated test accounts. Commands may be visible to other processes. Review all generated files before publishing. Redaction of common structured keys cannot detect arbitrary secrets in free text.
- Review the server URL and TLS settings before using authentication. Do not send production credentials to test hosts. A generated MCP executable retains the configured server location, command and environment variable names.
- Only run checks in a permitted environment. Verification executes declared operations with real effects. The --yes guard covers operations marked destructive. Missing or inaccurate annotations and passthrough arguments cannot be classified automatically.
- Generation uses a staging directory and publishes without overwriting existing destinations. Generated commands may change data through their original backend. Keep backups. The integration cannot guarantee rollback of external actions.

Report sensitive findings privately via [GitHub Security Advisories](https://github.com/fedeclavero/Cli-craft/security/advisories/new). Include the affected version, a sanitized reproduction and the expected outcome. Do not post secrets or private evidence in public issues.
