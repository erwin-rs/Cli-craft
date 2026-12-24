use serde_json::{Value, json};

use crate::core::error::AppError;

const JSON_SCHEMA_DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";
const COMMAND_COUNT: usize = 26;

pub const SCHEMA_LIST_ALLOWED_FIELDS: &[&str] = &[
    "command",
    "summary",
    "read_only",
    "destructive",
    "idempotent",
    "requires_network",
];

/// Return the compiled Single Source of Truth count of all M1 commands.
#[must_use]
pub const fn command_count() -> usize {
    COMMAND_COUNT
}

/// Return full JSON Schema Draft 2020-12 descriptors for all v1.0 commands.
#[must_use]
pub fn all_command_specs() -> Vec<Value> {
    vec![
        spec_env_check(),
        spec_version(),
        spec_schema(),
        spec_skill_render(),
        spec_config_path(),
        spec_config_list(),
        spec_config_get(),
        spec_config_set(),
        spec_validate_path(),
        spec_audit_list_rules(),
        spec_audit_run(),
        spec_mcp_register(),
        spec_mcp_list(),
        spec_mcp_tools(),
        spec_mcp_call(),
        spec_mcp_daemon(),
        spec_openapi_inspect(),
        spec_openapi_call(),
        spec_app_validate(),
        spec_app_run(),
        spec_preview_capture(),
        spec_preview_inspect(),
        spec_matrix_can(),
        spec_matrix_preflight(),
        json!({
            "$schema": JSON_SCHEMA_DRAFT_2020_12,
            "command": "generate",
            "summary": "Build, verify and install a standalone native CLI (zero-compiler pack by default, or Rust compile).",
            "annotations": {
                "read_only": false,
                "destructive": false,
                "idempotent": false,
                "requires_network": true
            },
            "input_schema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "update":{"type":"string","description":"Refresh a trusted project into a new output directory for review"},
                    "base_url":{"type":"string","description":"API root for a description without a usable server"},
                    "secrets_file":{"type":"string","description":"Private NAME=value file used when a mapped variable is not in the environment"},
                    "read_only":{"type":"array","items":{"type":"string"},"description":"Reviewed commands, tools or METHOD /path that only read"},
                    "confirm":{"type":"array","items":{"type":"string"},"description":"Commands, tools or METHOD /path that must ask for --yes"},
                    "timeout_ms":{"type":"array","items":{"type":"string"},"description":"NAME=MS default deadline of a slow command or tool"},
                    "replace":{"type":"boolean","default":false,"description":"Rebuild over an existing project and Cli-craft executable, with a backup"},
                    "read_only_post":{"type":"array","items":{"type":"string"},"description":"Reviewed read-only POST paths"},
                    "credential_env":{"type":"array","items":{"type":"string"},"description":"OpenAPI SCHEME=ENV or HEADER=ENV, names only"},
                    "target": { "type": "string", "description": "Repository directory, GitHub HTTPS URL or descriptor file" },
                    "from": { "enum": ["openapi", "mcp", "app", "cli", "repo"], "description": "Explicit input kind for --source" },
                    "source": { "type": "string", "description": "Explicit input path, name or URL paired with --from" },
                    "openapi": { "type": "string", "description": "OpenAPI 3 or Swagger 2.0, JSON or YAML, local file or HTTPS URL" },
                    "mcp": { "type": "string", "description": "Trusted MCP profile file or registered server name" },
                    "cli": { "type": "string", "description": "Trusted executable to probe with --help" },
                    "cli_arg": { "type": "array", "items": { "type": "string" }, "description": "Fixed arguments placed before every command of --cli" },
                    "cli_help": { "type": "string", "description": "Saved help text of --cli" },
                    "app": { "type": "string", "description": "Local app manifest, 'blender', or trusted executable" },
                    "name": { "type": "string", "description": "Lowercase executable and package name" },
                    "output": { "type": "string", "description": "Destination project directory (default ~/cli-projects/NAME)" },
                    "check": { "type": "boolean", "default": false, "description": "Build/pack and run offline contract checks" },
                    "install": { "type": "boolean", "default": false, "description": "Test, build/pack and install standalone executable into --bin-dir" },
                    "bin_dir": { "type": "string", "description": "Binary installation directory (default ~/.local/bin on Unix or %LOCALAPPDATA%\\cli-craft\\bin on Windows)" },
                    "build_mode": { "enum": ["auto", "pack", "compile"], "default": "auto", "description": "Zero-compiler native pack when cli-craft-runtime is present, or Rust compilation" },
                    "bundle": { "enum": ["single", "sidecar"], "default": "single", "description": "Native pack layout: single self-contained binary or untouched runtime + .clicraft.json sidecar" },
                    "adapter": { "type": "string", "description": "Reviewed app manifest adapter for a repository or app" },
                    "evidence": { "type": "string", "description": "Local research evidence file whose SHA-256 is recorded" },
                    "inventory": { "type": "string", "description": "Capability inventory JSON for coverage reconciliation" },
                    "script": { "type": "string", "description": "Reviewed script adapter (.ps1, .sh, .py, or .js) to embed" },
                    "verify": { "type": "boolean", "default": false, "description": "Run inventory backend checks before installation" },
                    "strict": { "type": "boolean", "default": false, "description": "Require a passing check for every inventory entry" }
                },
                "oneOf": [
                    { "required": ["update"] },
                    { "required": ["target"] },
                    { "required": ["from", "source"] },
                    { "required": ["openapi"] },
                    { "required": ["mcp"] },
                    { "required": ["cli"] },
                    { "required": ["app"] }
                ],
                "dependentRequired": {
                    "bin_dir": ["install"],
                    "verify": ["inventory"],
                    "strict": ["verify"],
                    "from": ["source"],
                    "source": ["from"]
                }
            },
            "output_schema": {
                "type": "object",
                "required": ["name", "project", "offline_checks", "dry_run"]
            },
            "exit_codes": {
                "0": "ok",
                "1": "operational",
                "2": "usage",
                "3": "validation",
                "4": "auth",
                "5": "transient",
                "6": "not_found"
            },
            "input_examples": [
                "cli-craft generate --openapi examples/petstore.json --name petstore --install"
            ],
            "next_actions": ["cli-craft generate --help", "cli-craft env check --json"]
        }),
        json!({
            "$schema": JSON_SCHEMA_DRAFT_2020_12,
            "command": "research",
            "summary": "Observe live APIs, reverse-engineer apps/binaries with REA (https://github.com/morluto/rea), and compare docs.",
            "annotations": {
                "read_only": false,
                "destructive": false,
                "idempotent": false,
                "requires_network": true
            },
            "input_schema": {
                "type": "object",
                "required": ["target", "output"],
                "additionalProperties": false,
                "properties": {
                    "target": { "type": "string", "description": "API root URL or local artifact path" },
                    "output": { "type": "string", "description": "New private investigation workspace directory" },
                    "observations": { "type": "string", "description": "Reviewed JSON array of observed requests/responses" },
                    "docs": { "type": "string", "description": "Local OpenAPI spec compared after observing responses" },
                    "get": { "type": "array", "items": { "type": "string" }, "description": "Authorized literal GET path(s) to sample" },
                    "auth_env": { "type": "string", "description": "Environment variable holding bearer token for --get" },
                    "rea": { "enum": ["artifact", "javascript", "desktop", "contract", "dotnet", "jvm", "apk", "sqlite"], "description": "REA reverse-engineering preset (auto-uses rea or npx rea-agents)" },
                    "rea_cmd": { "type": "string", "description": "Any REA CLI subcommand from https://github.com/morluto/rea" },
                    "rea_arg": { "type": "array", "items": { "type": "string" }, "description": "Extra arguments forwarded to REA" },
                    "rea_target": { "type": "string", "description": "Local artifact path for REA when target is an API URL" },
                    "rea_evidence": { "type": "string", "description": "Pre-collected REA JSON evidence file to import into the workspace" }
                }
            },
            "output_schema": { "type": "object" },
            "exit_codes": {
                "0": "ok",
                "1": "operational",
                "2": "usage",
                "3": "validation",
                "4": "auth",
                "5": "transient",
                "6": "not_found"
            },
            "input_examples": [
                "cli-craft research examples/scoreboard --rea javascript --output study"
            ],
            "next_actions": ["cli-craft env check --for rea --json", "cli-craft generate --help"]
        }),
    ]
}

/// Return summary catalog items for `cli-craft schema`, optionally filtered by
/// case-insensitive substring across `command` and `summary`.
#[must_use]
pub fn list_command_summaries(search: Option<&str>) -> Vec<Value> {
    let needle = search.map(str::to_ascii_lowercase);

    all_command_specs()
        .into_iter()
        .filter_map(|spec| {
            let command = spec.get("command").and_then(Value::as_str)?;
            let summary = spec.get("summary").and_then(Value::as_str)?;

            if let Some(ref q) = needle {
                let matches_cmd = command.to_ascii_lowercase().contains(q);
                let matches_summary = summary.to_ascii_lowercase().contains(q);
                if !matches_cmd && !matches_summary {
                    return None;
                }
            }

            let annotations = spec.get("annotations");
            let read_only = annotations
                .and_then(|a| a.get("read_only"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let destructive = annotations
                .and_then(|a| a.get("destructive"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let idempotent = annotations
                .and_then(|a| a.get("idempotent"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let requires_network = annotations
                .and_then(|a| a.get("requires_network"))
                .and_then(Value::as_bool)
                .unwrap_or(false);

            Some(json!({
                "command": command,
                "summary": summary,
                "read_only": read_only,
                "destructive": destructive,
                "idempotent": idempotent,
                "requires_network": requires_network,
            }))
        })
        .collect()
}

/// Find an exact command descriptor by name (normalizes spaces to dots, e.g. `"audit run"` -> `"audit.run"`).
pub fn find_command_spec(query: &str) -> Result<Value, AppError> {
    let normalized = query.split_whitespace().collect::<Vec<_>>().join(".");

    all_command_specs()
        .into_iter()
        .find(|spec| {
            spec.get("command")
                .and_then(Value::as_str)
                .is_some_and(|cmd| cmd == normalized)
        })
        .ok_or_else(|| {
            AppError::not_found(
                "COMMAND_NOT_FOUND",
                format!("Unknown command '{query}'"),
                "Run 'cli-craft schema --json' to list available commands.",
            )
            .with_details(json!({ "command": query }))
            .with_next_actions(vec!["cli-craft schema --json".to_string()])
        })
}

fn spec_env_check() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "env.check",
        "summary": "Check OS-native paths, zero-install runtime readiness, and global or temporary/project-local install options for optional tools (REA, Rust, Node, Python, Git).",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "scope": {
                    "type": "string",
                    "enum": ["all", "pack", "compile", "rea", "python", "node", "git"],
                    "default": "all",
                    "description": "Tool scope to check (--for)"
                },
                "strict": {
                    "type": "boolean",
                    "default": false,
                    "description": "Exit with code 6 (MISSING_REQUIRED_DEPENDENCY) if a strictly required tool for --for is missing"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "required": ["platform", "arch", "ready", "zero_install_ready", "default_build_mode", "tools"]
        },
        "exit_codes": {
            "0": "ok",
            "2": "usage",
            "6": "missing_required_dependency"
        },
        "input_examples": [
            "cli-craft env check --json",
            "cli-craft env check --for rea --json"
        ],
        "next_actions": [
            "cli-craft research --help",
            "cli-craft generate --help"
        ]
    })
}

fn spec_version() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "version",
        "summary": "Emit version and 2026 Agent-First CLI contract metadata.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {}
        },
        "output_schema": {
            "type": "object",
            "required": ["name", "version", "schema_version", "standard", "milestones"],
            "properties": {
                "name": { "type": "string" },
                "version": { "type": "string" },
                "schema_version": { "type": "string" },
                "standard": { "type": "string" },
                "milestones": {
                    "type": "array",
                    "items": { "type": "string" }
                }
            }
        },
        "exit_codes": {
            "0": "ok",
            "2": "usage"
        },
        "input_examples": [
            "cli-craft version --json",
            "cli-craft --version"
        ],
        "next_actions": [
            "cli-craft schema --json"
        ]
    })
}

fn spec_schema() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "schema",
        "summary": "List available commands or inspect a Draft 2020-12 JSON Schema descriptor for one command.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Optional command name in dot or space notation (e.g. audit.run)"
                },
                "search": {
                    "type": "string",
                    "description": "Case-insensitive substring filter across command name and summary"
                },
                "fields": {
                    "type": "string",
                    "description": "Comma-separated list of fields to project"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 200,
                    "default": 25,
                    "description": "Maximum items per page"
                },
                "cursor": {
                    "type": "string",
                    "description": "Opaque pagination cursor (offset:<N>)"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": [
                            "command",
                            "summary",
                            "read_only",
                            "destructive",
                            "idempotent",
                            "requires_network"
                        ],
                        "properties": {
                            "command": { "type": "string" },
                            "summary": { "type": "string" },
                            "read_only": { "type": "boolean" },
                            "destructive": { "type": "boolean" },
                            "idempotent": { "type": "boolean" },
                            "requires_network": { "type": "boolean" }
                        }
                    }
                },
                "total": { "type": "integer" },
                "has_more": { "type": "boolean" },
                "next_cursor": { "type": ["string", "null"] }
            }
        },
        "exit_codes": {
            "0": "ok",
            "2": "usage",
            "3": "validation",
            "6": "not_found"
        },
        "input_examples": [
            "cli-craft schema --json",
            "cli-craft schema validate-path --json",
            "cli-craft schema --search config --fields command,summary --json"
        ],
        "next_actions": [
            "cli-craft skill render --dry-run --json"
        ]
    })
}

fn spec_skill_render() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "skill.render",
        "summary": "Generate a compact Level-0 SKILL.md directly from the compiled runtime command registry.",
        "annotations": {
            "read_only": false,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "output": {
                    "type": "string",
                    "description": "Optional workspace-relative output path for atomic write"
                },
                "max_tokens": {
                    "type": "integer",
                    "minimum": 1,
                    "default": 2400,
                    "description": "Approximate token budget (chars/4) for generated SKILL.md"
                },
                "dry_run": {
                    "type": "boolean",
                    "default": false,
                    "description": "Return planned atomic write actions without mutating disk"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "properties": {
                "skill_markdown": { "type": "string" },
                "written": { "type": "boolean" },
                "dry_run": { "type": "boolean" },
                "output": { "type": "string" },
                "bytes": { "type": "integer" },
                "token_estimate": { "type": "integer" },
                "command_count": { "type": "integer" },
                "truncated": { "type": "boolean" },
                "planned_actions": {
                    "type": "array",
                    "items": { "type": "object" }
                }
            }
        },
        "exit_codes": {
            "0": "ok",
            "1": "operational",
            "2": "usage",
            "3": "validation"
        },
        "input_examples": [
            "cli-craft skill render --json",
            "cli-craft skill render --output out/SKILL.md --dry-run --json"
        ],
        "next_actions": [
            "cli-craft schema --json"
        ]
    })
}

fn spec_config_path() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "config.path",
        "summary": "Resolve XDG Base Directory v0.8 config, data, state, cache, and runtime directories without writing to disk.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {}
        },
        "output_schema": {
            "type": "object",
            "required": ["config_dir", "data_dir", "state_dir", "cache_dir", "runtime_dir"],
            "properties": {
                "config_dir": { "type": "string" },
                "data_dir": { "type": "string" },
                "state_dir": { "type": "string" },
                "cache_dir": { "type": "string" },
                "runtime_dir": { "type": "string" }
            }
        },
        "exit_codes": {
            "0": "ok",
            "2": "usage"
        },
        "input_examples": [
            "cli-craft config path --json"
        ],
        "next_actions": [
            "cli-craft config list --json"
        ]
    })
}

fn spec_config_list() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "config.list",
        "summary": "List XDG configuration entries sorted deterministically with automatic secret redaction.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "search": {
                    "type": "string",
                    "description": "Case-insensitive substring filter on configuration key"
                },
                "fields": {
                    "type": "string",
                    "description": "Comma-separated list of fields to project (key,value,redacted)"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 200,
                    "default": 25,
                    "description": "Maximum items per page"
                },
                "cursor": {
                    "type": "string",
                    "description": "Opaque pagination cursor (offset:<N>)"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "required": ["items", "total", "has_more", "next_cursor"],
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["key", "value", "redacted"],
                        "properties": {
                            "key": { "type": "string" },
                            "value": { "type": "string" },
                            "redacted": { "type": "boolean" }
                        }
                    }
                },
                "total": { "type": "integer" },
                "has_more": { "type": "boolean" },
                "next_cursor": { "type": ["string", "null"] }
            }
        },
        "exit_codes": {
            "0": "ok",
            "1": "operational",
            "2": "usage",
            "3": "validation"
        },
        "input_examples": [
            "cli-craft config list --json",
            "cli-craft config list --fields key,redacted --json"
        ],
        "next_actions": [
            "cli-craft config path --json",
            "cli-craft schema config.set --json"
        ]
    })
}

fn spec_config_get() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "config.get",
        "summary": "Read a single configuration key from the XDG store with automatic secret redaction.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["key"],
            "properties": {
                "key": {
                    "type": "string",
                    "description": "Configuration key identifier"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "required": ["key", "value", "redacted"],
            "properties": {
                "key": { "type": "string" },
                "value": { "type": "string" },
                "redacted": { "type": "boolean" }
            }
        },
        "exit_codes": {
            "0": "ok",
            "1": "operational",
            "2": "usage",
            "3": "validation",
            "6": "not_found"
        },
        "input_examples": [
            "cli-craft config get theme --json"
        ],
        "next_actions": [
            "cli-craft config list --json"
        ]
    })
}

fn spec_config_set() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "config.set",
        "summary": "Atomically persist a configuration key via CLI flags or JSON payload with secret redaction, dry-run, and idempotency support.",
        "annotations": {
            "read_only": false,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "key": {
                    "type": "string",
                    "description": "Configuration key identifier"
                },
                "value": {
                    "type": "string",
                    "description": "Configuration value"
                },
                "stdin": {
                    "type": "boolean",
                    "default": false,
                    "description": "Read JSON object {\"key\":\"...\",\"value\":\"...\"} from stdin"
                },
                "json_input": {
                    "type": "string",
                    "description": "Inline JSON object {\"key\":\"...\",\"value\":\"...\"}"
                },
                "dry_run": {
                    "type": "boolean",
                    "default": false,
                    "description": "Return planned mutation with secret redaction without touching disk"
                },
                "idempotency_key": {
                    "type": "string",
                    "description": "Deduplication key stored under $XDG_STATE_HOME/cli-craft/idempotency.json"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "properties": {
                "ok": { "type": "boolean" },
                "key": { "type": "string" },
                "value": { "type": "string" },
                "redacted": { "type": "boolean" },
                "replayed": { "type": "boolean" },
                "dry_run": { "type": "boolean" },
                "changed": { "type": "boolean" },
                "planned_actions": {
                    "type": "array",
                    "items": { "type": "object" }
                }
            }
        },
        "exit_codes": {
            "0": "ok",
            "1": "operational",
            "2": "usage",
            "3": "validation",
            "5": "transient"
        },
        "input_examples": [
            "cli-craft config set --key theme --value dark --json",
            "printf '{\"key\":\"api_token\",\"value\":\"secret\"}' | cli-craft config set --stdin --dry-run --json"
        ],
        "next_actions": [
            "cli-craft config list --json"
        ]
    })
}

fn spec_validate_path() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "validate-path",
        "summary": "Validate a path against traversal, control characters, query smuggling, double encoding, and root escape.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path to validate"
                },
                "root": {
                    "type": "string",
                    "default": ".",
                    "description": "Workspace boundary directory"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "required": ["input", "normalized", "valid", "within_root"],
            "properties": {
                "input": { "type": "string" },
                "normalized": { "type": "string" },
                "valid": { "type": "boolean" },
                "within_root": { "type": "boolean" }
            }
        },
        "exit_codes": {
            "0": "ok",
            "2": "usage",
            "3": "validation"
        },
        "input_examples": [
            "cli-craft validate-path notes/report.json --json",
            "cli-craft validate-path ../secret.txt --json"
        ],
        "next_actions": [
            "cli-craft schema --json"
        ]
    })
}

fn spec_audit_list_rules() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "audit.list-rules",
        "summary": "List the 2026 Agent-First CLI Standard Hard Gates (G1-G8) and Rubric Criteria (D1.1-D7.2).",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["all", "gate", "criterion"],
                    "default": "all",
                    "description": "Filter rule catalog by kind"
                },
                "search": {
                    "type": "string",
                    "description": "Case-insensitive substring filter across rule fields"
                },
                "fields": {
                    "type": "string",
                    "description": "Comma-separated list of fields to project"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 200,
                    "default": 25,
                    "description": "Maximum items per page"
                },
                "cursor": {
                    "type": "string",
                    "description": "Opaque pagination cursor (offset:<N>)"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "required": ["items", "total", "has_more", "next_cursor"],
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["id", "kind", "code", "dimension", "title", "weight", "blocking"],
                        "properties": {
                            "id": { "type": "string" },
                            "kind": { "type": "string" },
                            "code": { "type": "string" },
                            "dimension": { "type": "string" },
                            "title": { "type": "string" },
                            "weight": { "type": "number" },
                            "blocking": { "type": "boolean" }
                        }
                    }
                },
                "total": { "type": "integer" },
                "has_more": { "type": "boolean" },
                "next_cursor": { "type": ["string", "null"] }
            }
        },
        "exit_codes": {
            "0": "ok",
            "2": "usage",
            "3": "validation"
        },
        "input_examples": [
            "cli-craft audit list-rules --kind gate --fields id,code,blocking --limit 3 --json",
            "cli-craft audit list-rules --format toon --limit 5"
        ],
        "next_actions": [
            "cli-craft schema audit.run --json"
        ]
    })
}

fn spec_audit_run() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "audit.run",
        "summary": "Execute black-box 2026 Agent-First CLI conformance gates (G1-G8) and cold-start benchmark in an isolated sandbox.",
        "annotations": {
            "read_only": true,
            "destructive": false,
            "idempotent": true,
            "requires_network": false
        },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["bin"],
            "properties": {
                "bin": {
                    "type": "string",
                    "description": "Path or name of target CLI binary to audit"
                },
                "runs": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 50,
                    "default": 5,
                    "description": "Number of cold-start benchmark iterations"
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 60000,
                    "default": 5000,
                    "description": "Per-probe timeout in milliseconds"
                },
                "report_only": {
                    "type": "boolean",
                    "default": false,
                    "description": "Exit 0 even when target fails conformance gates"
                },
                "dry_run": {
                    "type": "boolean",
                    "default": false,
                    "description": "Return planned sandbox and gate actions without executing the target binary"
                }
            }
        },
        "output_schema": {
            "type": "object",
            "properties": {
                "target": { "type": "string" },
                "compliant": { "type": "boolean" },
                "score": { "type": "number" },
                "tier": { "type": "string" },
                "gates": {
                    "type": "array",
                    "items": { "type": "object" }
                },
                "cold_start_ms": { "type": "object" },
                "dry_run": { "type": "boolean" },
                "planned_actions": {
                    "type": "array",
                    "items": { "type": "object" }
                }
            }
        },
        "exit_codes": {
            "0": "ok",
            "1": "operational",
            "2": "usage",
            "3": "validation",
            "5": "transient",
            "6": "not_found"
        },
        "input_examples": [
            "cli-craft audit run --bin cli-craft --dry-run --json",
            "cli-craft audit run --bin ./target/release/cli-craft --runs 3 --json"
        ],
        "next_actions": [
            "cli-craft audit list-rules --json"
        ]
    })
}

fn spec_mcp_register() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "mcp.register",
        "summary": "Register an MCP server profile (stdio or Streamable HTTP) under XDG config without storing raw secrets.",
        "annotations": { "read_only": false, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["name", "transport"],
            "properties": {
                "name": { "type": "string" },
                "transport": { "type": "string", "enum": ["stdio", "http"] },
                "command": { "type": "string" },
                "args": { "type": "array", "items": { "type": "string" } },
                "url": { "type": "string" },
                "header_env": { "type": "array", "items": { "type": "string" } },
                "idle_secs": { "type": "integer", "default": 300 }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation" },
        "input_examples": ["cli-craft mcp register --name github --transport stdio --command npx --args -y,@modelcontextprotocol/server-github --dry-run --json"],
        "next_actions": ["cli-craft mcp list --json"]
    })
}

fn spec_mcp_list() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "mcp.list",
        "summary": "List registered MCP servers and live Unix socket daemon status.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": { "type": "object", "properties": { "search": { "type": "string" } } },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation" },
        "input_examples": ["cli-craft mcp list --json"],
        "next_actions": ["cli-craft mcp tools --server <name> --json"]
    })
}

fn spec_mcp_tools() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "mcp.tools",
        "summary": "Discover or read cached MCP server tools over the persistent Unix socket daemon with token-savings telemetry.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": true },
        "input_schema": {
            "type": "object",
            "required": ["server"],
            "properties": {
                "server": { "type": "string" },
                "refresh": { "type": "boolean", "default": false },
                "search": { "type": "string" }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "5": "transient", "6": "not_found" },
        "input_examples": ["cli-craft mcp tools --server github --fields name,description --json"],
        "next_actions": ["cli-craft mcp call --server <name> --tool <tool> --dry-run --json"]
    })
}

fn spec_mcp_call() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "mcp.call",
        "summary": "Invoke a remote or local MCP tool through the persistent 0700 Unix socket session daemon.",
        "annotations": { "read_only": false, "destructive": true, "idempotent": false, "requires_network": true },
        "input_schema": {
            "type": "object",
            "required": ["server", "tool"],
            "properties": {
                "server": { "type": "string" },
                "tool": { "type": "string" },
                "params": { "type": "object" },
                "stdin": { "type": "boolean", "default": false },
                "yes": { "type": "boolean", "default": false, "description": "Authorize a tool that is not declared read-only or non-destructive" }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "1": "operational", "2": "usage", "3": "validation", "5": "transient", "6": "not_found" },
        "input_examples": ["cli-craft mcp call --server github --tool list_issues --params '{\"state\":\"open\"}' --dry-run --json"],
        "next_actions": ["cli-craft mcp daemon status --json"]
    })
}

fn spec_mcp_daemon() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "mcp.daemon",
        "summary": "Inspect or stop persistent MCP Unix socket (0700) session daemons.",
        "annotations": { "read_only": false, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": {
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": { "type": "string", "enum": ["status", "stop"] },
                "server": { "type": "string" }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "6": "not_found" },
        "input_examples": ["cli-craft mcp daemon status --json", "cli-craft mcp daemon stop --json"],
        "next_actions": ["cli-craft mcp list --json"]
    })
}

fn spec_openapi_inspect() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "openapi.inspect",
        "summary": "Project an OpenAPI 3.x JSON specification into paginated Agent-First operation descriptors.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": {
            "type": "object",
            "required": ["spec"],
            "properties": {
                "spec": { "type": "string" },
                "search": { "type": "string" },
                "tag": { "type": "string" }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation", "6": "not_found" },
        "input_examples": ["cli-craft openapi inspect --spec petstore.json --fields id,method,path --json"],
        "next_actions": ["cli-craft openapi call --spec <file> --operation <id> --dry-run --json"]
    })
}

fn spec_openapi_call() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "openapi.call",
        "summary": "Validate parameters and execute (or dry-run plan) an OpenAPI 3.x operation with redacted env auth.",
        "annotations": { "read_only": false, "destructive": true, "idempotent": false, "requires_network": true },
        "input_schema": {
            "type": "object",
            "required": ["spec", "operation"],
            "properties": {
                "spec": { "type": "string" },
                "operation": { "type": "string" },
                "params": { "type": "object" },
                "stdin": { "type": "boolean", "default": false },
                "base_url": { "type": "string" },
                "auth_env": { "type": "string" },
                "yes": { "type": "boolean", "default": false, "description": "Authorize an operation that may change data" },
                "allow_insecure_http": { "type": "boolean", "default": false },
                "timeout_ms": { "type": "integer", "default": 15000 }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "1": "operational", "2": "usage", "3": "validation", "4": "auth", "5": "transient", "6": "not_found" },
        "input_examples": ["cli-craft openapi call --spec petstore.json --operation listPets --dry-run --json"],
        "next_actions": ["cli-craft openapi inspect --spec <file> --json"]
    })
}

fn spec_app_validate() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "app.validate",
        "summary": "Validate a declarative local App Manifest enforcing zero shell execution and parameter allowlists.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": { "type": "object", "required": ["manifest"], "properties": { "manifest": { "type": "string" } } },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation", "6": "not_found" },
        "input_examples": ["cli-craft app validate --manifest manifest.json --json"],
        "next_actions": ["cli-craft app run --manifest <file> --command <cmd> --dry-run --json"]
    })
}

fn spec_app_run() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "app.run",
        "summary": "Execute a declared local app command via direct argv[] with timeout and magic-byte artifact verification.",
        "annotations": { "read_only": false, "destructive": false, "idempotent": false, "requires_network": false },
        "input_schema": {
            "type": "object",
            "required": ["manifest", "command"],
            "properties": {
                "manifest": { "type": "string" },
                "command": { "type": "string" },
                "params": { "type": "object" },
                "stdin": { "type": "boolean", "default": false }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "1": "operational", "2": "usage", "3": "validation", "5": "transient", "6": "not_found" },
        "input_examples": ["cli-craft app run --manifest manifest.json --command export --dry-run --json"],
        "next_actions": ["cli-craft app validate --manifest <file> --json"]
    })
}

fn spec_preview_capture() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "preview.capture",
        "summary": "Publish an immutable preview-bundle/v1 visual checkpoint with magic-byte and SHA-256 verification.",
        "annotations": { "read_only": false, "destructive": false, "idempotent": false, "requires_network": false },
        "input_schema": {
            "type": "object",
            "required": ["app", "recipe", "artifact"],
            "properties": {
                "app": { "type": "string" },
                "recipe": { "type": "string" },
                "artifact": { "type": "string" },
                "summary": { "type": "string" },
                "session": { "type": "string" },
                "out_root": { "type": "string" }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation", "6": "not_found" },
        "input_examples": ["cli-craft preview capture --app blender --recipe quick --artifact frame.png --dry-run --json"],
        "next_actions": ["cli-craft preview inspect --target <bundle_dir> --json"]
    })
}

fn spec_preview_inspect() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "preview.inspect",
        "summary": "Inspect a preview-bundle/v1 directory or live session returning compact trajectory_summary metadata.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": { "type": "object", "required": ["target"], "properties": { "target": { "type": "string" } } },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation", "6": "not_found" },
        "input_examples": ["cli-craft preview inspect --target ./bundle --json"],
        "next_actions": ["cli-craft preview capture --app <app> --recipe <recipe> --artifact <file> --json"]
    })
}

fn spec_matrix_can() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "matrix.can",
        "summary": "Route a natural-language capability intent to available local, MCP, or OpenAPI providers.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": {
            "type": "object",
            "required": ["registry", "query"],
            "properties": {
                "registry": { "type": "string" },
                "query": { "type": "string" },
                "offline": { "type": "boolean", "default": false }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation", "6": "not_found" },
        "input_examples": ["cli-craft matrix can --registry matrix.json --query 'audit cli' --json"],
        "next_actions": ["cli-craft matrix preflight --registry <file> --json"]
    })
}

fn spec_matrix_preflight() -> Value {
    json!({
        "$schema": JSON_SCHEMA_DRAFT_2020_12,
        "command": "matrix.preflight",
        "summary": "Audit environment capability coverage across a matrix registry, exiting 3 when gaps exist.",
        "annotations": { "read_only": true, "destructive": false, "idempotent": true, "requires_network": false },
        "input_schema": {
            "type": "object",
            "required": ["registry"],
            "properties": {
                "registry": { "type": "string" },
                "matrix": { "type": "string" },
                "offline": { "type": "boolean", "default": false },
                "report_only": { "type": "boolean", "default": false }
            }
        },
        "output_schema": { "type": "object" },
        "exit_codes": { "0": "ok", "2": "usage", "3": "validation", "6": "not_found" },
        "input_examples": ["cli-craft matrix preflight --registry matrix.json --matrix media --json"],
        "next_actions": ["cli-craft matrix can --registry <file> --query <intent> --json"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::error::ExitCode;

    #[test]
    fn registry_contains_exact_twenty_five_commands() {
        let specs = all_command_specs();
        assert_eq!(command_count(), 26);
        assert_eq!(specs.len(), command_count());

        let names: Vec<&str> = specs
            .iter()
            .filter_map(|s| s.get("command").and_then(Value::as_str))
            .collect();
        assert_eq!(
            names,
            vec![
                "env.check",
                "version",
                "schema",
                "skill.render",
                "config.path",
                "config.list",
                "config.get",
                "config.set",
                "validate-path",
                "audit.list-rules",
                "audit.run",
                "mcp.register",
                "mcp.list",
                "mcp.tools",
                "mcp.call",
                "mcp.daemon",
                "openapi.inspect",
                "openapi.call",
                "app.validate",
                "app.run",
                "preview.capture",
                "preview.inspect",
                "matrix.can",
                "matrix.preflight",
                "generate",
                "research",
            ]
        );
    }

    #[test]
    fn validate_path_schema_matches_approved_case_12_byte_for_byte() {
        let expected = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","command":"validate-path","summary":"Validate a path against traversal, control characters, query smuggling, double encoding, and root escape.","annotations":{"read_only":true,"destructive":false,"idempotent":true,"requires_network":false},"input_schema":{"type":"object","additionalProperties":false,"required":["path"],"properties":{"path":{"type":"string","description":"Path to validate"},"root":{"type":"string","default":".","description":"Workspace boundary directory"}}},"output_schema":{"type":"object","required":["input","normalized","valid","within_root"],"properties":{"input":{"type":"string"},"normalized":{"type":"string"},"valid":{"type":"boolean"},"within_root":{"type":"boolean"}}},"exit_codes":{"0":"ok","2":"usage","3":"validation"},"input_examples":["cli-craft validate-path notes/report.json --json","cli-craft validate-path ../secret.txt --json"],"next_actions":["cli-craft schema --json"]}"#;
        let spec = find_command_spec("validate-path").expect("validate-path spec exists");
        let rendered = serde_json::to_string(&spec).expect("valid compact json");
        assert_eq!(rendered, expected);
    }

    #[test]
    fn missing_command_matches_approved_case_13_byte_for_byte() {
        let expected = r#"{"ok":false,"error":{"type":"urn:cli-craft:error:not_found","code":"COMMAND_NOT_FOUND","category":"not_found","message":"Unknown command 'nonexistent.cmd'","retryable":false,"retry_after_ms":null,"details":{"command":"nonexistent.cmd"},"recovery_hint":"Run 'cli-craft schema --json' to list available commands.","next_actions":["cli-craft schema --json"]}}"#;
        let err = find_command_spec("nonexistent.cmd").expect_err("must fail with not_found");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        assert_eq!(err.render_json(), expected);
    }

    #[test]
    fn find_command_normalizes_spaces_to_dots() {
        let by_space = find_command_spec("audit run").expect("audit run resolves");
        let by_dot = find_command_spec("audit.run").expect("audit.run resolves");
        assert_eq!(by_space, by_dot);
        assert_eq!(by_space["command"], "audit.run");
    }

    #[test]
    fn list_command_summaries_filters_case_insensitively() {
        let all = list_command_summaries(None);
        assert_eq!(all.len(), 26);

        let config_only = list_command_summaries(Some("config."));
        assert_eq!(config_only.len(), 4);

        let sandbox_matches = list_command_summaries(Some("SANDBOX"));
        assert_eq!(sandbox_matches.len(), 1);
        assert_eq!(sandbox_matches[0]["command"], "audit.run");
    }
}
