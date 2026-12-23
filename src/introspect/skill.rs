use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use crate::core::error::AppError;
use crate::core::security::validate_safe_path;
use crate::core::storage::atomic_write_bytes;
use crate::introspect::registry;

/// Render a compact Level-0 `SKILL.md` directly from the compiled runtime registry.
///
/// - Validates `output_path` via `validate_safe_path` before any action.
/// - On `dry_run` with `output_path`, returns the planned atomic write envelope without touching disk.
/// - Otherwise writes atomically to `output_path` or returns the markdown inline.
pub fn render_skill(
    output_path: Option<&str>,
    max_tokens: usize,
    dry_run: bool,
    root: &Path,
) -> Result<Value, AppError> {
    if max_tokens == 0 {
        return Err(AppError::validation(
            "INVALID_MAX_TOKENS",
            "--max-tokens must be greater than 0",
            "Pass --max-tokens with a positive integer (for example, 1200).",
        )
        .with_details(json!({ "max_tokens": max_tokens }))
        .with_next_actions(vec!["cli-craft schema skill.render --json".to_string()]));
    }

    let command_count = registry::command_count();

    if let Some(raw_path) = output_path {
        let validated = validate_safe_path(raw_path, root)?;

        if dry_run {
            return Ok(json!({
                "dry_run": true,
                "output": validated.normalized,
                "command_count": command_count,
                "planned_actions": [
                    {
                        "op": "file.write_atomic",
                        "path": validated.normalized,
                    }
                ],
            }));
        }

        let full_markdown = build_skill_markdown();
        let (markdown, truncated) = truncate_to_token_budget(&full_markdown, max_tokens);
        let token_estimate = estimate_tokens(&markdown);

        atomic_write_bytes(&validated.resolved, markdown.as_bytes(), false)?;

        return Ok(json!({
            "written": true,
            "output": validated.normalized,
            "bytes": markdown.len(),
            "token_estimate": token_estimate,
            "command_count": command_count,
            "truncated": truncated,
        }));
    }

    let full_markdown = build_skill_markdown();
    let (markdown, truncated) = truncate_to_token_budget(&full_markdown, max_tokens);
    let token_estimate = estimate_tokens(&markdown);

    Ok(json!({
        "skill_markdown": markdown,
        "bytes": markdown.len(),
        "token_estimate": token_estimate,
        "command_count": command_count,
        "truncated": truncated,
    }))
}

fn build_skill_markdown() -> String {
    let specs = registry::all_command_specs();
    let mut out = String::with_capacity(4096);

    let version = env!("CARGO_PKG_VERSION");
    let _ = write!(
        out,
        "---\n\
         name: cli-craft\n\
         description: Cross-platform native-first CLI builder. Research APIs, reverse-engineer apps/binaries with REA (https://github.com/morluto/rea), and build standalone CLIs from scratch.\n\
         ---\n\n\
         # cli-craft\n\n\
         Native-first CLI builder (`{version}`, `agent-first-cli/2026`) for Windows, macOS, and Linux. Packs standalone native CLIs without installing Rust, C compilers, Git, Node, or Python when `cli-craft-runtime` is present; notifies clearly with global or temporary/project-local install options only when an external tool is strictly required. Outputs compact JSON by default when `stdout` is not a TTY; all errors emit RFC 9457 JSON envelopes on `stderr`.\n\n\
         ## Build workflow\n\n\
         1. Run `cli-craft env check --json` to verify zero-install native readiness and OS paths.\n\
         2. For a target with an API, observe real authorized responses with `cli-craft research`, then compare docs.\n\
         3. For a target with NO CLI or public API (desktop app, website, Electron, binary, game), apply reverse engineering with REA (`https://github.com/morluto/rea`) via `cli-craft research <target> --rea <preset>|--rea-cmd <cmd>|--rea-evidence <file> --output study`.\n\
         4. Build, test, and install a standalone native CLI with `cli-craft generate ... --install` (zero-compiler native pack by default; `--build-mode compile` when custom Rust source compilation is needed).\n\n\
         ## Commands\n\n\
         | Command | Read-Only | Idempotent | Summary |\n\
         | --- | --- | --- | --- |\n"
    );

    for spec in &specs {
        let cmd = spec
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let summary = spec
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let annotations = spec.get("annotations");
        let read_only = annotations
            .and_then(|a| a.get("read_only"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let idempotent = annotations
            .and_then(|a| a.get("idempotent"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let _ = writeln!(
            out,
            "| `{cmd}` | {read_only} | {idempotent} | {} |",
            summary.replace('|', "\\|")
        );
    }

    out.push_str(
        "\n## Global Flags\n\n\
         Position-independent (accepted before or after any subcommand):\n\n\
         - `--json`: Force compact single-line JSON on `stdout`\n\
         - `--format <json|ndjson|toon|plain>`: Explicit output encoding\n\
         - `--fields <f1,f2,...>`: Field projection mask (unknown field exits `3`)\n\
         - `--limit <1..=200>` and `--cursor <offset:N>`: Deterministic pagination\n\
         - `--max-bytes <N>` and `--full`: Response byte budget control\n\
         - `--dry-run`: Preview mutations without writing to disk\n\
         - `--idempotency-key <KEY>`: Deduplicate mutations via `$XDG_STATE_HOME`\n\
         - `--no-input`, `-q`/`--quiet`, `-v`/`--verbose`, `--describe`, `-h`/`--help`, `-V`/`--version`\n\n\
         ## Exit Codes\n\n\
         - `0`: ok (including `--dry-run` plans and compliant `audit run`)\n\
         - `1`: operational / I/O error\n\
         - `2`: usage error (unknown flag, missing argument, flag-vs-JSON conflict)\n\
         - `3`: validation failure or non-compliant `audit run`\n\
         - `4`: auth / secret-policy error\n\
         - `5`: transient / timeout error (`retryable: true`)\n\
         - `6`: resource or command not found\n\
         - `130`: interrupted (`SIGINT`)\n\n\
         ## Examples\n\n\
         ```bash\n",
    );

    for spec in &specs {
        if let Some(first_example) = spec
            .get("input_examples")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
        {
            let _ = writeln!(out, "{first_example}");
        }
    }

    out.push_str("```\n");
    out
}

fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

fn truncate_to_token_budget(markdown: &str, max_tokens: usize) -> (String, bool) {
    let max_chars = max_tokens.saturating_mul(4);
    let char_count = markdown.chars().count();
    if char_count <= max_chars {
        return (markdown.to_string(), false);
    }

    const NOTICE: &str = "\n\n<!-- truncated to fit --max-tokens; run `cli-craft schema --json` for full catalog -->\n";
    let notice_chars = NOTICE.chars().count();
    let keep_chars = max_chars.saturating_sub(notice_chars);

    if keep_chars == 0 {
        let end_byte = markdown
            .char_indices()
            .nth(max_chars)
            .map_or(markdown.len(), |(idx, _)| idx);
        return (markdown[..end_byte].to_string(), true);
    }

    let raw_end = markdown
        .char_indices()
        .nth(keep_chars)
        .map_or(markdown.len(), |(idx, _)| idx);
    let prefix = &markdown[..raw_end];
    let cut = prefix.rfind('\n').unwrap_or(raw_end);

    let mut trimmed = markdown[..cut].to_string();
    trimmed.push_str(NOTICE);
    (trimmed, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::error::ExitCode;

    #[test]
    fn dry_run_matches_approved_case_19_byte_for_byte_without_writing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let expected = r#"{"dry_run":true,"output":"out/SKILL.md","command_count":26,"planned_actions":[{"op":"file.write_atomic","path":"out/SKILL.md"}]}"#;

        let res = render_skill(Some("out/SKILL.md"), 1200, true, tmp.path()).expect("dry run ok");
        let rendered = serde_json::to_string(&res).expect("valid json");
        assert_eq!(rendered, expected);
        assert!(!tmp.path().join("out").exists());
    }

    #[test]
    fn dry_run_still_rejects_path_traversal() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let err =
            render_skill(Some("../escape.md"), 1200, true, tmp.path()).expect_err("must reject");
        assert_eq!(err.exit_code, ExitCode::Validation);
        assert_eq!(err.code, "PATH_TRAVERSAL");
    }

    #[test]
    fn inline_render_contains_frontmatter_and_all_commands() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let res = render_skill(None, 4000, false, tmp.path()).expect("inline render ok");
        let md = res["skill_markdown"].as_str().expect("markdown string");

        assert!(md.starts_with("---\nname: cli-craft\n"));
        assert_eq!(res["command_count"], 26);
        assert_eq!(res["truncated"], false);
        for spec in registry::all_command_specs() {
            let cmd = spec["command"].as_str().expect("command name");
            assert!(
                md.contains(&format!("`{cmd}`")),
                "missing {cmd} in SKILL.md"
            );
        }
    }

    #[test]
    fn tight_token_budget_sets_truncated_and_respects_budget() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let res = render_skill(None, 80, false, tmp.path()).expect("truncated render ok");
        assert_eq!(res["truncated"], true);
        let estimate = res["token_estimate"].as_u64().expect("token_estimate");
        assert!(estimate <= 80, "estimate {estimate} exceeded 80");
    }

    #[test]
    fn atomic_write_creates_skill_file_on_disk() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let res = render_skill(Some("docs/SKILL.md"), 2000, false, tmp.path()).expect("write ok");
        assert_eq!(res["written"], true);
        assert_eq!(res["output"], "docs/SKILL.md");

        let written = std::fs::read_to_string(tmp.path().join("docs/SKILL.md")).expect("readable");
        assert!(written.starts_with("---\nname: cli-craft\n"));
        assert_eq!(res["bytes"].as_u64(), u64::try_from(written.len()).ok());
    }
}
