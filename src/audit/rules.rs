use clap::ValueEnum;
use serde_json::{Value, json};

/// Filter selector for `cli-forge audit list-rules --kind <all|gate|criterion>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RuleKind {
    All,
    Gate,
    Criterion,
}

/// Allowed projection fields for `cli-forge audit list-rules --fields`.
pub const ALLOWED_RULE_FIELDS: &[&str] = &[
    "id",
    "kind",
    "code",
    "title",
    "dimension",
    "weight",
    "blocking",
];

#[derive(Debug, Clone, Copy)]
struct RuleDef {
    id: &'static str,
    kind: &'static str,
    code: &'static str,
    title: &'static str,
    dimension: &'static str,
    weight: u8,
    blocking: bool,
}

/// Complete 33-item catalog of the 2026 Agent-First CLI Standard:
/// - 8 blocking Hard Gates (`G1`-`G8`, weight 0)
/// - 25 weighted Rubric Criteria (`D1.1`-`D7.2`, summing to exactly 100 points)
const RULE_CATALOG: &[RuleDef] = &[
    // Layer A: 8 Hard Pass/Fail Gates (blocking = true, weight = 0)
    RuleDef {
        id: "G1",
        kind: "gate",
        code: "ZERO_BLOCK_HEADLESS",
        title: "Zero-Block Headless Execution",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G2",
        kind: "gate",
        code: "STDOUT_JSON_PURITY",
        title: "Structured stdout Purity",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G3",
        kind: "gate",
        code: "EXIT_CODE_TRUTHFULNESS",
        title: "Exit Code Truthfulness",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G4",
        kind: "gate",
        code: "SECRET_HYGIENE",
        title: "Absolute Secret Hygiene",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G5",
        kind: "gate",
        code: "EXECUTION_INTEGRITY",
        title: "Execution Integrity (Zero Mock Fallbacks)",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G6",
        kind: "gate",
        code: "FAIL_LOUD_UNKNOWN_FLAGS",
        title: "Fail-Loud Unknown Flag Rejection",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G7",
        kind: "gate",
        code: "BASIC_INPUT_SECURITY",
        title: "Basic Input Security (No Injection or Traversal)",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    RuleDef {
        id: "G8",
        kind: "gate",
        code: "REPRODUCIBLE_HEADLESS_RUN",
        title: "Reproducible Headless Install & Execution",
        dimension: "gates",
        weight: 0,
        blocking: true,
    },
    // Layer B: Dimension 1 — I/O Contracts & Structured Formatting (20 pts)
    RuleDef {
        id: "D1.1",
        kind: "criterion",
        code: "STDOUT_STDERR_SEPARATION",
        title: "Hermetic stdout vs stderr Separation",
        dimension: "io_contracts",
        weight: 5,
        blocking: false,
    },
    RuleDef {
        id: "D1.2",
        kind: "criterion",
        code: "ISATTY_AUTO_JSON",
        title: "Automatic isatty() Machine Mode & Infallible --json",
        dimension: "io_contracts",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D1.3",
        kind: "criterion",
        code: "STRUCTURED_INPUT_SUPPORT",
        title: "Lossless Structured Inputs (--json-input / --stdin)",
        dimension: "io_contracts",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D1.4",
        kind: "criterion",
        code: "STREAMING_ALT_FORMATS",
        title: "Streaming & Alternative Formats (NDJSON / TOON / plain)",
        dimension: "io_contracts",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D1.5",
        kind: "criterion",
        code: "OUTPUT_SCHEMA_STABILITY",
        title: "Output Schema Stability & Versioning",
        dimension: "io_contracts",
        weight: 3,
        blocking: false,
    },
    // Dimension 2 — Context Economy & Token Discipline (18 pts)
    RuleDef {
        id: "D2.1",
        kind: "criterion",
        code: "FIELD_MASKS_PROJECTION",
        title: "Field Masks & Projection (--fields)",
        dimension: "context_economy",
        weight: 5,
        blocking: false,
    },
    RuleDef {
        id: "D2.2",
        kind: "criterion",
        code: "MINIMAL_SCHEMA_PAGINATION",
        title: "Minimal Default Schemas & Bounded Pagination",
        dimension: "context_economy",
        weight: 5,
        blocking: false,
    },
    RuleDef {
        id: "D2.3",
        kind: "criterion",
        code: "DETERMINISTIC_TRUNCATION",
        title: "Deterministic Truncation with size_hint & Escape Hatch",
        dimension: "context_economy",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D2.4",
        kind: "criterion",
        code: "EXPLICIT_EMPTY_AGGREGATES",
        title: "Precomputed Aggregates, Explicit Empty States & Compound Commands",
        dimension: "context_economy",
        weight: 4,
        blocking: false,
    },
    // Dimension 3 — Introspection, Schemas & Progressive Discoverability (16 pts)
    RuleDef {
        id: "D3.1",
        kind: "criterion",
        code: "RUNTIME_JSON_SCHEMA",
        title: "Runtime JSON Schema Introspection (schema / --describe)",
        dimension: "introspection",
        weight: 5,
        blocking: false,
    },
    RuleDef {
        id: "D3.2",
        kind: "criterion",
        code: "SINGLE_SOURCE_OF_TRUTH",
        title: "Single Source of Truth (Zero Schema Drift)",
        dimension: "introspection",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D3.3",
        kind: "criterion",
        code: "PROGRESSIVE_DISCLOSURE",
        title: "Progressive Disclosure (--help, --search, SKILL.md)",
        dimension: "introspection",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D3.4",
        kind: "criterion",
        code: "NOUN_VERB_EXAMPLES_ACTIONS",
        title: "Deterministic noun-verb Grammar, input_examples & next_actions",
        dimension: "introspection",
        weight: 3,
        blocking: false,
    },
    // Dimension 4 — Safety, Input Hardening & Idempotency (18 pts)
    RuleDef {
        id: "D4.1",
        kind: "criterion",
        code: "LLM_HALLUCINATION_HARDENING",
        title: "Hardening Against LLM Hallucinations (Traversal, Control Chars, Smuggling)",
        dimension: "safety_security",
        weight: 5,
        blocking: false,
    },
    RuleDef {
        id: "D4.2",
        kind: "criterion",
        code: "DRY_RUN_MUTATION_GATES",
        title: "Structured --dry-run Plans & Mutation Confirmations",
        dimension: "safety_security",
        weight: 5,
        blocking: false,
    },
    RuleDef {
        id: "D4.3",
        kind: "criterion",
        code: "IDEMPOTENCY_HEADLESS_AUTH",
        title: "Idempotency Keys & Headless Authentication",
        dimension: "safety_security",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D4.4",
        kind: "criterion",
        code: "LETHAL_TRIFECTA_CONTAINMENT",
        title: "Lethal Trifecta Containment & Untrusted Content Sanitization",
        dimension: "safety_security",
        weight: 4,
        blocking: false,
    },
    // Dimension 5 — Error Handling, Semantic Exit Codes & Self-Recovery (12 pts)
    RuleDef {
        id: "D5.1",
        kind: "criterion",
        code: "SEMANTIC_EXIT_CODES",
        title: "Documented Semantic Exit Code Taxonomy",
        dimension: "error_recovery",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D5.2",
        kind: "criterion",
        code: "RFC9457_ERROR_ENVELOPE",
        title: "Structured JSON Error Envelope (RFC 9457 Style)",
        dimension: "error_recovery",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D5.3",
        kind: "criterion",
        code: "ACTIONABLE_SELF_RECOVERY",
        title: "Actionable Self-Recovery (retryable, retry_after_ms, recovery_hint)",
        dimension: "error_recovery",
        weight: 4,
        blocking: false,
    },
    // Dimension 6 — Runtime Architecture, State & Performance (10 pts)
    RuleDef {
        id: "D6.1",
        kind: "criterion",
        code: "COLD_START_AND_TIMEOUTS",
        title: "Cold-Start Latency (<50ms, ideal <15ms) & Mandatory Timeouts",
        dimension: "runtime_performance",
        weight: 4,
        blocking: false,
    },
    RuleDef {
        id: "D6.2",
        kind: "criterion",
        code: "ATOMIC_LOCAL_STATE",
        title: "Local State Integrity (Atomic Temp+Fsync+Rename & Flock)",
        dimension: "runtime_performance",
        weight: 3,
        blocking: false,
    },
    RuleDef {
        id: "D6.3",
        kind: "criterion",
        code: "REAL_CONTRACT_VERIFICATION",
        title: "Deterministic Real-Backend Contract Test Suite",
        dimension: "runtime_performance",
        weight: 3,
        blocking: false,
    },
    // Dimension 7 — Baseline Standards (6 pts)
    RuleDef {
        id: "D7.1",
        kind: "criterion",
        code: "POSIX_GNU_XDG_COMPLIANCE",
        title: "POSIX/GNU Conventions & XDG Base Directory v0.8",
        dimension: "baseline_standards",
        weight: 3,
        blocking: false,
    },
    RuleDef {
        id: "D7.2",
        kind: "criterion",
        code: "ENV_SIGNALS_NO_TELEMETRY",
        title: "Standard Environment Signals (NO_COLOR, TERM=dumb, CI, DO_NOT_TRACK)",
        dimension: "baseline_standards",
        weight: 3,
        blocking: false,
    },
];

/// List rules filtered by `kind` and optional case-insensitive `search` across
/// `id`, `code`, `title`, and `dimension`.
///
/// Each returned JSON object preserves field ordering:
/// `id`, `kind`, `code`, `title`, `dimension`, `weight`, `blocking`.
#[must_use]
pub fn list_rules(kind: RuleKind, search: Option<&str>) -> Vec<Value> {
    let needle = search
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_ascii_lowercase);

    RULE_CATALOG
        .iter()
        .filter(|rule| match kind {
            RuleKind::All => true,
            RuleKind::Gate => rule.kind == "gate",
            RuleKind::Criterion => rule.kind == "criterion",
        })
        .filter(|rule| {
            let Some(ref q) = needle else {
                return true;
            };
            rule.id.to_ascii_lowercase().contains(q)
                || rule.code.to_ascii_lowercase().contains(q)
                || rule.title.to_ascii_lowercase().contains(q)
                || rule.dimension.to_ascii_lowercase().contains(q)
        })
        .map(|rule| {
            json!({
                "id": rule.id,
                "kind": rule.kind,
                "code": rule.code,
                "title": rule.title,
                "dimension": rule.dimension,
                "weight": rule.weight,
                "blocking": rule.blocking,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::output::{OutputFormat, OutputOptions, render_paginated_list};

    #[test]
    fn catalog_has_exact_33_rules_and_100_points() {
        let all = list_rules(RuleKind::All, None);
        let gates = list_rules(RuleKind::Gate, None);
        let criteria = list_rules(RuleKind::Criterion, None);

        assert_eq!(all.len(), 33);
        assert_eq!(gates.len(), 8);
        assert_eq!(criteria.len(), 25);

        let gate_weight: u64 = gates.iter().filter_map(|v| v["weight"].as_u64()).sum();
        assert_eq!(gate_weight, 0);
        assert!(gates.iter().all(|v| v["blocking"] == true));
        assert!(gates.iter().all(|v| v["dimension"] == "gates"));

        let criteria_weight: u64 = criteria.iter().filter_map(|v| v["weight"].as_u64()).sum();
        assert_eq!(criteria_weight, 100);
        assert!(criteria.iter().all(|v| v["blocking"] == false));
    }

    #[test]
    fn key_order_matches_allowed_fields() {
        let all = list_rules(RuleKind::All, None);
        for item in &all {
            let obj = item.as_object().expect("rule object");
            let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
            assert_eq!(keys, ALLOWED_RULE_FIELDS);
        }
    }

    #[test]
    fn gate_codes_and_output_match_spec_cases_byte_for_byte() {
        let gates = list_rules(RuleKind::Gate, None);

        // Case 05: --kind gate --fields id,code,blocking --limit 3 --json
        let case05 = render_paginated_list(
            &gates,
            ALLOWED_RULE_FIELDS,
            "cli-forge schema audit.list-rules",
            &OutputOptions {
                format: OutputFormat::Json,
                fields: Some(vec!["id".into(), "code".into(), "blocking".into()]),
                limit: 3,
                cursor: None,
                max_bytes: None,
                full: false,
                quiet: false,
                verbose: false,
            },
        )
        .expect("case 05");
        assert_eq!(
            case05,
            r#"{"items":[{"id":"G1","code":"ZERO_BLOCK_HEADLESS","blocking":true},{"id":"G2","code":"STDOUT_JSON_PURITY","blocking":true},{"id":"G3","code":"EXIT_CODE_TRUTHFULNESS","blocking":true}],"total":8,"has_more":true,"next_cursor":"offset:3"}"#
        );

        // Case 06: --kind gate --fields id,code --limit 3 --cursor offset:6
        let case06 = render_paginated_list(
            &gates,
            ALLOWED_RULE_FIELDS,
            "cli-forge schema audit.list-rules",
            &OutputOptions {
                format: OutputFormat::Json,
                fields: Some(vec!["id".into(), "code".into()]),
                limit: 3,
                cursor: Some("offset:6".into()),
                max_bytes: None,
                full: false,
                quiet: false,
                verbose: false,
            },
        )
        .expect("case 06");
        assert_eq!(
            case06,
            r#"{"items":[{"id":"G7","code":"BASIC_INPUT_SECURITY"},{"id":"G8","code":"REPRODUCIBLE_HEADLESS_RUN"}],"total":8,"has_more":false,"next_cursor":null}"#
        );

        // Case 08: --kind gate --fields id,code --limit 2 --format ndjson
        let case08 = render_paginated_list(
            &gates,
            ALLOWED_RULE_FIELDS,
            "cli-forge schema audit.list-rules",
            &OutputOptions {
                format: OutputFormat::Ndjson,
                fields: Some(vec!["id".into(), "code".into()]),
                limit: 2,
                cursor: None,
                max_bytes: None,
                full: false,
                quiet: false,
                verbose: false,
            },
        )
        .expect("case 08");
        assert_eq!(
            case08,
            "{\"id\":\"G1\",\"code\":\"ZERO_BLOCK_HEADLESS\"}\n{\"id\":\"G2\",\"code\":\"STDOUT_JSON_PURITY\"}"
        );

        // Case 09: --kind gate --fields id,code,blocking --limit 2 --format toon
        let case09 = render_paginated_list(
            &gates,
            ALLOWED_RULE_FIELDS,
            "cli-forge schema audit.list-rules",
            &OutputOptions {
                format: OutputFormat::Toon,
                fields: Some(vec!["id".into(), "code".into(), "blocking".into()]),
                limit: 2,
                cursor: None,
                max_bytes: None,
                full: false,
                quiet: false,
                verbose: false,
            },
        )
        .expect("case 09");
        assert_eq!(
            case09,
            "items[2]{id,code,blocking}:\n  G1,ZERO_BLOCK_HEADLESS,true\n  G2,STDOUT_JSON_PURITY,true\ntotal: 8\nhas_more: true\nnext_cursor: offset:2"
        );

        // Case 11: --kind gate --fields id,code --limit 8 --max-bytes 320 --json
        let case11 = render_paginated_list(
            &gates,
            ALLOWED_RULE_FIELDS,
            "cli-forge schema audit.list-rules",
            &OutputOptions {
                format: OutputFormat::Json,
                fields: Some(vec!["id".into(), "code".into()]),
                limit: 8,
                cursor: None,
                max_bytes: Some(320),
                full: false,
                quiet: false,
                verbose: false,
            },
        )
        .expect("case 11");
        assert_eq!(
            case11,
            r#"{"items":[{"id":"G1","code":"ZERO_BLOCK_HEADLESS"},{"id":"G2","code":"STDOUT_JSON_PURITY"}],"total":8,"shown_items":2,"truncated":true,"size_hint":{"max_bytes":320,"full_bytes":393},"has_more":true,"next_cursor":"offset:2","recovery_hint":"Pass --full to bypass truncation or narrow with --fields / --limit."}"#
        );
    }

    #[test]
    fn search_is_case_insensitive_across_id_code_title_dimension() {
        assert_eq!(list_rules(RuleKind::All, Some("g4")).len(), 1);
        assert_eq!(list_rules(RuleKind::All, Some("secret_hygiene")).len(), 1);
        assert_eq!(list_rules(RuleKind::All, Some("context_economy")).len(), 4);
        assert!(list_rules(RuleKind::All, Some("zzzz_no_match_99999")).is_empty());
    }
}
