use std::collections::BTreeSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::core::error::AppError;
use crate::core::security::{validate_identifier, validate_safe_path};

pub const MATRIX_CAN_ALLOWED_FIELDS: &[&str] = &[
    "capability_id",
    "matrix",
    "intent",
    "available",
    "provider_count",
    "available_providers",
    "next_actions",
];

/// Outcome of `cli-craft matrix preflight`, carrying both structured JSON report
/// and whether every audited capability has at least one available provider.
#[derive(Debug, Clone)]
pub struct PreflightOutcome {
    pub payload: Value,
    pub all_covered: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct RegistrySpec {
    #[serde(default)]
    matrices: Vec<MatrixSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct MatrixSpec {
    name: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    capabilities: Vec<CapabilitySpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct CapabilitySpec {
    id: String,
    #[serde(default)]
    intent: String,
    #[serde(default)]
    providers: Vec<ProviderSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct ProviderSpec {
    name: String,
    #[serde(default)]
    binary: Option<String>,
    #[serde(default)]
    binaries: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
    #[serde(default)]
    offline: bool,
    #[serde(default)]
    install_hint: Option<String>,
}

impl ProviderSpec {
    fn required_binaries(&self) -> Vec<&str> {
        let mut bins = Vec::new();
        if let Some(ref b) = self.binary {
            let trimmed = b.trim();
            if !trimmed.is_empty() {
                bins.push(trimmed);
            }
        }
        for b in &self.binaries {
            let trimmed = b.trim();
            if !trimmed.is_empty() && !bins.contains(&trimmed) {
                bins.push(trimmed);
            }
        }
        bins
    }
}

struct ProviderEvaluation {
    name: String,
    available: bool,
    missing_binaries: Vec<String>,
    missing_env: Vec<String>,
    install_hint: Option<String>,
}

/// Route a natural-language capability query against the multi-CLI Capability Matrix,
/// checking real local binary (`PATH`) and environment-variable availability.
pub fn cmd_can(
    registry_path: &str,
    query: &str,
    offline_only: bool,
    root: &Path,
) -> Result<Vec<Value>, AppError> {
    let path_env = env::var_os("PATH");
    can_with_env(
        registry_path,
        query,
        offline_only,
        root,
        path_env.as_deref(),
        |var| env::var(var).ok(),
    )
}

fn can_with_env<F>(
    registry_path: &str,
    query: &str,
    offline_only: bool,
    root: &Path,
    path_env: Option<&OsStr>,
    env_lookup: F,
) -> Result<Vec<Value>, AppError>
where
    F: Fn(&str) -> Option<String>,
{
    if query.chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return Err(AppError::validation(
            "CONTROL_CHAR_REJECTED",
            "Control character (< 0x20) is forbidden in query",
            "Remove non-printable control characters from --query.",
        )
        .with_details(json!({ "query": query })));
    }

    let (registry, normalized_registry) = load_registry(registry_path, root)?;
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();

    let mut matches: Vec<(bool, Value)> = Vec::new();

    for matrix in &registry.matrices {
        for cap in &matrix.capabilities {
            if !capability_matches_query(matrix, cap, &tokens) {
                continue;
            }

            let candidates: Vec<&ProviderSpec> = cap
                .providers
                .iter()
                .filter(|p| !offline_only || p.offline)
                .collect();

            let mut available_providers = Vec::new();
            let mut next_actions = Vec::new();
            let mut seen_actions = BTreeSet::new();

            for provider in &candidates {
                let eval = evaluate_provider(provider, path_env, &env_lookup);
                if eval.available {
                    available_providers.push(eval.name);
                } else if let Some(hint) = eval.install_hint.filter(|h| !h.trim().is_empty())
                    && seen_actions.insert(hint.clone())
                {
                    next_actions.push(hint);
                }
            }

            let available = !available_providers.is_empty();
            if available {
                next_actions.clear();
            } else if next_actions.is_empty() {
                next_actions.push(format!(
                    "cli-craft matrix preflight --registry {normalized_registry} --matrix {} --json",
                    matrix.name
                ));
            }

            let item = json!({
                "capability_id": cap.id,
                "matrix": matrix.name,
                "intent": cap.intent,
                "available": available,
                "provider_count": candidates.len(),
                "available_providers": available_providers,
                "next_actions": next_actions,
            });
            matches.push((available, item));
        }
    }

    // Stable sort puts available capabilities first while preserving deterministic registry order.
    matches.sort_by_key(|(available, _)| !*available);

    Ok(matches.into_iter().map(|(_, item)| item).collect())
}

/// Audit environment coverage across one matrix or all matrices in the registry.
/// Returns `all_covered == true` only when every evaluated capability has at least
/// one genuinely available provider.
pub fn cmd_preflight(
    registry_path: &str,
    matrix_name: Option<&str>,
    offline_only: bool,
    root: &Path,
) -> Result<PreflightOutcome, AppError> {
    let path_env = env::var_os("PATH");
    preflight_with_env(
        registry_path,
        matrix_name,
        offline_only,
        root,
        path_env.as_deref(),
        |var| env::var(var).ok(),
    )
}

fn preflight_with_env<F>(
    registry_path: &str,
    matrix_name: Option<&str>,
    offline_only: bool,
    root: &Path,
    path_env: Option<&OsStr>,
    env_lookup: F,
) -> Result<PreflightOutcome, AppError>
where
    F: Fn(&str) -> Option<String>,
{
    let (registry, normalized_registry) = load_registry(registry_path, root)?;

    let (matrix_label, selected_matrices): (String, Vec<&MatrixSpec>) =
        if let Some(name) = matrix_name {
            validate_identifier(name, "matrix name")?;
            let found = registry.matrices.iter().find(|m| m.name == name);
            let Some(m) = found else {
                let available_names: Vec<&str> =
                    registry.matrices.iter().map(|m| m.name.as_str()).collect();
                return Err(AppError::not_found(
                    "MATRIX_NOT_FOUND",
                    format!("Matrix '{name}' not found in registry '{normalized_registry}'"),
                    "Specify an existing matrix name or omit --matrix to audit all matrices.",
                )
                .with_details(json!({
                    "matrix": name,
                    "registry": normalized_registry,
                    "available_matrices": available_names,
                }))
                .with_next_actions(vec!["cli-craft schema matrix.preflight --json".to_string()]));
            };
            (m.name.clone(), vec![m])
        } else {
            ("all".to_string(), registry.matrices.iter().collect())
        };

    let mut covered_count: usize = 0;
    let mut total_count: usize = 0;
    let mut capabilities_report = Vec::new();
    let mut next_actions = Vec::new();
    let mut seen_actions = BTreeSet::new();

    for matrix in selected_matrices {
        for cap in &matrix.capabilities {
            total_count = total_count.saturating_add(1);

            let candidates: Vec<&ProviderSpec> = cap
                .providers
                .iter()
                .filter(|p| !offline_only || p.offline)
                .collect();

            let mut available_providers = Vec::new();
            let mut missing_providers = Vec::new();
            let mut cap_gap_hints = Vec::new();

            for provider in &candidates {
                let eval = evaluate_provider(provider, path_env, &env_lookup);
                if eval.available {
                    available_providers.push(eval.name);
                } else {
                    if let Some(ref hint) = eval.install_hint
                        && !hint.trim().is_empty()
                    {
                        cap_gap_hints.push(hint.clone());
                    } else if !eval.missing_binaries.is_empty() {
                        cap_gap_hints.push(format!(
                            "Install required binary '{}' for provider '{}'",
                            eval.missing_binaries.join(", "),
                            eval.name
                        ));
                    } else if !eval.missing_env.is_empty() {
                        cap_gap_hints.push(format!(
                            "Set required environment variable '{}' for provider '{}'",
                            eval.missing_env.join(", "),
                            eval.name
                        ));
                    }

                    missing_providers.push(json!({
                        "name": eval.name,
                        "missing_binaries": eval.missing_binaries,
                        "missing_env": eval.missing_env,
                        "install_hint": eval.install_hint,
                    }));
                }
            }

            let covered = !available_providers.is_empty();
            if covered {
                covered_count = covered_count.saturating_add(1);
            } else {
                if cap_gap_hints.is_empty() && offline_only && !cap.providers.is_empty() {
                    cap_gap_hints.push(format!(
                        "Register an offline-capable provider for '{}'",
                        cap.id
                    ));
                }
                for hint in cap_gap_hints {
                    if seen_actions.insert(hint.clone()) {
                        next_actions.push(hint);
                    }
                }
            }

            capabilities_report.push(json!({
                "id": cap.id,
                "covered": covered,
                "available_providers": available_providers,
                "missing_providers": missing_providers,
            }));
        }
    }

    let gaps = total_count.saturating_sub(covered_count);
    let payload = json!({
        "matrix": matrix_label,
        "covered": covered_count,
        "total": total_count,
        "gaps": gaps,
        "capabilities": capabilities_report,
        "next_actions": next_actions,
    });

    Ok(PreflightOutcome {
        payload,
        all_covered: gaps == 0,
    })
}

fn load_registry(registry_path: &str, root: &Path) -> Result<(RegistrySpec, String), AppError> {
    let validated = validate_safe_path(registry_path, root)?;
    if !validated.resolved.is_file() {
        return Err(AppError::not_found(
            "REGISTRY_NOT_FOUND",
            format!(
                "Capability matrix registry '{}' does not exist",
                validated.normalized
            ),
            "Provide an existing capability matrix registry JSON file via --registry.",
        )
        .with_details(json!({ "registry": validated.normalized }))
        .with_next_actions(vec!["cli-craft schema matrix.can --json".to_string()]));
    }

    let raw = fs::read_to_string(&validated.resolved).map_err(|e| {
        AppError::operational(
            "REGISTRY_READ_FAILED",
            format!(
                "Failed to read capability matrix registry '{}': {e}",
                validated.normalized
            ),
            "Verify file permissions and retry.",
        )
        .with_details(json!({ "registry": validated.normalized }))
    })?;

    let spec: RegistrySpec = serde_json::from_str(&raw).map_err(|e| {
        AppError::validation(
            "INVALID_REGISTRY_JSON",
            format!(
                "Invalid capability matrix JSON in '{}': {e}",
                validated.normalized
            ),
            "Ensure the registry file contains a valid JSON object with a 'matrices' array.",
        )
        .with_details(json!({ "registry": validated.normalized }))
    })?;

    Ok((spec, validated.normalized))
}

fn capability_matches_query(matrix: &MatrixSpec, cap: &CapabilitySpec, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }

    let mut haystack = String::new();
    haystack.push_str(&cap.id.to_ascii_lowercase());
    haystack.push(' ');
    haystack.push_str(&cap.intent.to_ascii_lowercase());
    haystack.push(' ');
    haystack.push_str(&matrix.name.to_ascii_lowercase());
    haystack.push(' ');
    haystack.push_str(&matrix.display_name.to_ascii_lowercase());
    for provider in &cap.providers {
        haystack.push(' ');
        haystack.push_str(&provider.name.to_ascii_lowercase());
    }

    tokens.iter().all(|tok| haystack.contains(tok))
}

fn evaluate_provider<F>(
    provider: &ProviderSpec,
    path_env: Option<&OsStr>,
    env_lookup: &F,
) -> ProviderEvaluation
where
    F: Fn(&str) -> Option<String>,
{
    let mut missing_binaries = Vec::new();
    for bin in provider.required_binaries() {
        if !is_binary_available(bin, path_env) {
            missing_binaries.push(bin.to_string());
        }
    }

    let mut missing_env = Vec::new();
    for var in &provider.env {
        let trimmed = var.trim();
        if trimmed.is_empty() {
            continue;
        }
        let present = env_lookup(trimmed).is_some_and(|v| !v.trim().is_empty());
        if !present {
            missing_env.push(trimmed.to_string());
        }
    }

    let available = missing_binaries.is_empty() && missing_env.is_empty();
    ProviderEvaluation {
        name: provider.name.clone(),
        available,
        missing_binaries,
        missing_env,
        install_hint: provider.install_hint.clone(),
    }
}

fn is_binary_available(bin: &str, path_env: Option<&std::ffi::OsStr>) -> bool {
    let trimmed = bin.trim();
    if trimmed.is_empty() {
        return false;
    }

    if trimmed.contains('/') || trimmed.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(Path::new(trimmed));
    }

    let Some(paths) = path_env else {
        return false;
    };

    for dir in env::split_paths(paths) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(trimmed);
        if is_executable_file(&candidate) {
            return true;
        }
        #[cfg(windows)]
        {
            let exts = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string());
            let lower = trimmed.to_ascii_lowercase();
            let has_ext = exts
                .split(';')
                .filter(|s| !s.is_empty())
                .any(|e| lower.ends_with(&e.to_ascii_lowercase()));
            if !has_ext {
                for ext in exts.split(';').filter(|s| !s.is_empty()) {
                    let with_ext = dir.join(format!("{trimmed}{}", ext.to_ascii_lowercase()));
                    if is_executable_file(&with_ext) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        let exts = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string());
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        let dotted = format!(".{}", ext.to_ascii_lowercase());
        exts.split(';')
            .any(|allowed| allowed.eq_ignore_ascii_case(&dotted))
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    use super::*;
    use crate::core::error::ExitCode;
    use crate::core::output::{OutputFormat, OutputOptions, render_paginated_list};

    #[test]
    fn spec_case_31_matrix_can_matches_stdout_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let matrix_json = include_str!("../../spec/cases/31-matrix-can-route.in/matrix.json");
        fs::write(tmp.path().join("matrix.json"), matrix_json).expect("write matrix.json");

        let items = cmd_can("matrix.json", "audit cli", false, tmp.path()).expect("cmd_can");
        let opts = OutputOptions {
            format: OutputFormat::Json,
            fields: Some(vec![
                "capability_id".to_string(),
                "matrix".to_string(),
                "available".to_string(),
                "provider_count".to_string(),
            ]),
            limit: 25,
            cursor: None,
            max_bytes: None,
            full: false,
            quiet: false,
            verbose: false,
        };
        let actual = render_paginated_list(
            &items,
            MATRIX_CAN_ALLOWED_FIELDS,
            "cli-craft schema matrix.can",
            &opts,
        )
        .expect("render paginated");

        let expected = include_str!("../../spec/cases/31-matrix-can-route.stdout")
            .trim_end_matches(['\r', '\n']);
        assert_eq!(actual, expected);
    }

    #[test]
    fn spec_case_32_matrix_preflight_gaps_matches_stdout_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let matrix_json = include_str!("../../spec/cases/32-matrix-preflight-gaps.in/matrix.json");
        fs::write(tmp.path().join("matrix.json"), matrix_json).expect("write matrix.json");

        let outcome =
            cmd_preflight("matrix.json", Some("media"), false, tmp.path()).expect("preflight");
        assert!(!outcome.all_covered, "media matrix has unresolved gap");

        let actual = serde_json::to_string(&outcome.payload).expect("serialize payload");
        let expected = include_str!("../../spec/cases/32-matrix-preflight-gaps.stdout")
            .trim_end_matches(['\r', '\n']);
        assert_eq!(actual, expected);
    }

    #[test]
    fn preflight_covered_matrix_returns_all_covered_true() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let matrix_json = include_str!("../../spec/cases/32-matrix-preflight-gaps.in/matrix.json");
        fs::write(tmp.path().join("matrix.json"), matrix_json).expect("write matrix.json");

        let outcome = cmd_preflight("matrix.json", Some("cli-quality"), false, tmp.path())
            .expect("preflight cli-quality");
        assert!(outcome.all_covered);
        assert_eq!(outcome.payload["matrix"], "cli-quality");
        assert_eq!(outcome.payload["covered"], 1);
        assert_eq!(outcome.payload["total"], 1);
        assert_eq!(outcome.payload["gaps"], 0);
        assert_eq!(outcome.payload["next_actions"], json!([]));
    }

    #[test]
    fn preflight_all_matrices_aggregates_coverage_and_gaps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let matrix_json = include_str!("../../spec/cases/32-matrix-preflight-gaps.in/matrix.json");
        fs::write(tmp.path().join("matrix.json"), matrix_json).expect("write matrix.json");

        let outcome = cmd_preflight("matrix.json", None, false, tmp.path()).expect("preflight all");
        assert!(!outcome.all_covered);
        assert_eq!(outcome.payload["matrix"], "all");
        assert_eq!(outcome.payload["covered"], 1);
        assert_eq!(outcome.payload["total"], 2);
        assert_eq!(outcome.payload["gaps"], 1);
    }

    #[test]
    fn preflight_unknown_matrix_returns_not_found() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let matrix_json = include_str!("../../spec/cases/32-matrix-preflight-gaps.in/matrix.json");
        fs::write(tmp.path().join("matrix.json"), matrix_json).expect("write matrix.json");

        let err = cmd_preflight("matrix.json", Some("nonexistent"), false, tmp.path())
            .expect_err("unknown matrix must fail");
        assert_eq!(err.exit_code, ExitCode::NotFound);
        assert_eq!(err.code, "MATRIX_NOT_FOUND");
    }

    #[test]
    fn offline_only_and_env_requirements_are_strictly_enforced() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let bin_dir = tmp.path().join("bin");
        fs::create_dir(&bin_dir).expect("create bin dir");

        let fake_tool = bin_dir.join(format!("my_real_tool{}", env::consts::EXE_SUFFIX));
        fs::write(&fake_tool, b"#!/bin/sh\nexit 0\n").expect("write fake tool");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_tool, fs::Permissions::from_mode(0o755)).expect("chmod +x");
        }

        let non_exec = bin_dir.join("not_executable_tool");
        fs::write(&non_exec, b"data").expect("write non-exec");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).expect("chmod 0644");
        }

        let registry = json!({
            "schema_version": "2",
            "matrices": [
                {
                    "name": "ai",
                    "display_name": "AI Tools",
                    "capabilities": [
                        {
                            "id": "llm.chat",
                            "intent": "Chat with cloud LLM",
                            "providers": [
                                {
                                    "name": "cloud-llm",
                                    "binary": "my_real_tool",
                                    "env": ["CLOUD_API_TOKEN"],
                                    "offline": false,
                                    "install_hint": "Export CLOUD_API_TOKEN"
                                }
                            ]
                        },
                        {
                            "id": "local.nonexec",
                            "intent": "Test non-executable file rejection",
                            "providers": [
                                {
                                    "name": "broken-perm",
                                    "binaries": ["my_real_tool", "not_executable_tool"],
                                    "env": [],
                                    "offline": true,
                                    "install_hint": "chmod +x not_executable_tool"
                                }
                            ]
                        }
                    ]
                }
            ]
        });
        fs::write(
            tmp.path().join("registry.json"),
            serde_json::to_vec_pretty(&registry).expect("json"),
        )
        .expect("write registry");

        let path_val = OsString::from(bin_dir.as_os_str());
        let empty_env: BTreeMap<&str, &str> = BTreeMap::new();

        // Missing env var -> cloud-llm unavailable, secret value never appears.
        let missing = preflight_with_env(
            "registry.json",
            Some("ai"),
            false,
            tmp.path(),
            Some(path_val.as_os_str()),
            |k| empty_env.get(k).map(|v| (*v).to_string()),
        )
        .expect("preflight missing env");
        assert!(!missing.all_covered);
        assert_eq!(missing.payload["covered"], 0);
        assert_eq!(
            missing.payload["capabilities"][0]["missing_providers"][0]["missing_env"],
            json!(["CLOUD_API_TOKEN"])
        );
        assert_eq!(
            missing.payload["capabilities"][1]["missing_providers"][0]["missing_binaries"],
            json!(["not_executable_tool"])
        );

        // Present env var -> llm.chat covered online, but gap when offline_only=true!
        let mut with_secret = BTreeMap::new();
        with_secret.insert("CLOUD_API_TOKEN", "sk-live-never-leak-this");

        let online = can_with_env(
            "registry.json",
            "chat llm",
            false,
            tmp.path(),
            Some(path_val.as_os_str()),
            |k| with_secret.get(k).map(|v| (*v).to_string()),
        )
        .expect("can online");
        assert_eq!(online.len(), 1);
        assert_eq!(online[0]["available"], true);
        assert_eq!(online[0]["available_providers"], json!(["cloud-llm"]));
        let serialized = serde_json::to_string(&online).expect("json");
        assert!(!serialized.contains("sk-live-never-leak-this"));

        let offline = can_with_env(
            "registry.json",
            "chat llm",
            true,
            tmp.path(),
            Some(path_val.as_os_str()),
            |k| with_secret.get(k).map(|v| (*v).to_string()),
        )
        .expect("can offline");
        assert_eq!(offline.len(), 1);
        assert_eq!(offline[0]["available"], false);
        assert_eq!(offline[0]["provider_count"], 0);
    }

    #[test]
    fn missing_or_corrupt_registry_returns_structured_errors() {
        let tmp = tempfile::tempdir().expect("tempdir");

        let err_missing = cmd_can("missing.json", "audit", false, tmp.path())
            .expect_err("missing registry must fail");
        assert_eq!(err_missing.exit_code, ExitCode::NotFound);
        assert_eq!(err_missing.code, "REGISTRY_NOT_FOUND");

        fs::write(tmp.path().join("bad.json"), b"{broken").expect("write bad json");
        let err_bad = cmd_preflight("bad.json", None, false, tmp.path())
            .expect_err("corrupt registry must fail");
        assert_eq!(err_bad.exit_code, ExitCode::Validation);
        assert_eq!(err_bad.code, "INVALID_REGISTRY_JSON");

        let err_trav =
            cmd_can("../etc/passwd", "audit", false, tmp.path()).expect_err("traversal must fail");
        assert_eq!(err_trav.exit_code, ExitCode::Validation);
        assert_eq!(err_trav.code, "PATH_TRAVERSAL");
    }
}
