use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::core::error::AppError;
use crate::core::security::{validate_identifier, validate_safe_path};
use crate::core::storage::{XdgPaths, atomic_write_bytes};

pub const PROTOCOL_VERSION: &str = "preview-bundle/v1";
const RECENT_STEPS_LIMIT: usize = 5;

/// Request parameters for `cli-craft preview capture`.
#[derive(Debug, Clone)]
pub struct PreviewCaptureRequest {
    pub app: String,
    pub recipe: String,
    pub artifact: String,
    pub summary: Option<String>,
    pub session_dir: Option<String>,
    pub out_root: Option<String>,
    pub dry_run: bool,
}

/// Detect real artifact format strictly from magic bytes (never trusting file extensions).
#[must_use]
pub fn detect_magic_format(bytes: &[u8], path: &Path) -> &'static str {
    let _ = path;

    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "png";
    }
    if bytes.starts_with(b"%PDF-") {
        return "pdf";
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return "jpeg";
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "gif";
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return "webp";
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return "zip";
    }
    if bytes.get(4..8) == Some(b"ftyp") {
        return "mp4";
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        let trimmed = text.trim_start_matches('\u{feff}').trim();
        let lower_prefix: String = trimmed
            .chars()
            .take(64)
            .collect::<String>()
            .to_ascii_lowercase();
        if lower_prefix.starts_with("<svg")
            || (lower_prefix.starts_with("<?xml") && trimmed.to_ascii_lowercase().contains("<svg"))
        {
            return "svg";
        }
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && serde_json::from_str::<Value>(trimmed).is_ok()
        {
            return "json";
        }
        return "text";
    }

    "binary"
}

/// Publish an immutable `preview-bundle/v1` directory from a real artifact,
/// or emit a zero-mutation dry-run plan.
pub fn cmd_capture(req: &PreviewCaptureRequest, root: &Path) -> Result<Value, AppError> {
    let xdg = XdgPaths::resolve();
    capture_with_xdg(req, root, &xdg)
}

fn capture_with_xdg(
    req: &PreviewCaptureRequest,
    root: &Path,
    xdg: &XdgPaths,
) -> Result<Value, AppError> {
    validate_component_identifier(&req.app, "preview app")?;
    validate_component_identifier(&req.recipe, "preview recipe")?;

    let validated_artifact = validate_safe_path(&req.artifact, root)?;
    let validated_session = match req.session_dir.as_deref() {
        Some(dir) => Some(validate_safe_path(dir, root)?),
        None => None,
    };
    let validated_out_root = match req.out_root.as_deref() {
        Some(dir) => Some(validate_safe_path(dir, root)?),
        None => None,
    };

    if !validated_artifact.resolved.is_file() {
        return Err(AppError::not_found(
            "ARTIFACT_NOT_FOUND",
            format!(
                "Preview artifact '{}' does not exist",
                validated_artifact.normalized
            ),
            "Render the real artifact first; cli-craft never synthesizes fake previews (Gate G5).",
        )
        .with_details(json!({ "artifact": validated_artifact.normalized }))
        .with_next_actions(vec!["cli-craft schema preview.capture --json".to_string()]));
    }

    let bytes = fs::read(&validated_artifact.resolved).map_err(|e| {
        AppError::operational(
            "ARTIFACT_READ_FAILED",
            format!(
                "Failed to read preview artifact '{}': {e}",
                validated_artifact.normalized
            ),
            "Verify artifact file permissions and retry.",
        )
        .with_details(json!({ "artifact": validated_artifact.normalized }))
    })?;

    if bytes.is_empty() {
        return Err(AppError::validation(
            "EMPTY_ARTIFACT",
            format!(
                "Preview artifact '{}' is empty (0 bytes)",
                validated_artifact.normalized
            ),
            "Render a non-empty real artifact first; cli-craft rejects 0-byte previews (Gate G5).",
        )
        .with_details(json!({ "artifact": validated_artifact.normalized, "bytes": 0 }))
        .with_next_actions(vec!["cli-craft schema preview.capture --json".to_string()]));
    }

    let sha256 = sha256_hex(&bytes);
    let magic_format = detect_magic_format(&bytes, &validated_artifact.resolved);

    if req.dry_run {
        let mut planned_actions = vec![json!({
            "op": "preview.write_bundle",
            "protocol": PROTOCOL_VERSION,
            "app": req.app,
            "recipe": req.recipe,
        })];
        if let Some(ref session) = validated_session {
            planned_actions.push(json!({
                "op": "preview.append_session",
                "session_dir": session.normalized,
            }));
        }

        return Ok(json!({
            "dry_run": true,
            "protocol": PROTOCOL_VERSION,
            "app": req.app,
            "recipe": req.recipe,
            "summary": req.summary,
            "artifact": {
                "path": validated_artifact.normalized,
                "bytes": bytes.len(),
                "magic_format": magic_format,
                "sha256": sha256,
            },
            "planned_actions": planned_actions,
        }));
    }

    let short_sha = sha256.get(..12).unwrap_or(&sha256);
    let bundle_id = format!("{short_sha}_{}", req.recipe);
    let base_dir = match validated_out_root {
        Some(ref out) => out.resolved.clone(),
        None => xdg
            .state_dir
            .join("previews")
            .join(&req.app)
            .join(&req.recipe),
    };
    let bundle_dir = base_dir.join(&bundle_id);

    let filename = validated_artifact
        .resolved
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "artifact.bin".to_string());
    let rel_artifact_path = format!("artifacts/{filename}");
    let artifact_dest = bundle_dir.join("artifacts").join(&filename);
    let summary_path = bundle_dir.join("summary.json");
    let manifest_path = bundle_dir.join("manifest.json");
    let now_epoch_s = current_epoch_secs();

    let artifact_meta = json!({
        "name": filename,
        "path": rel_artifact_path,
        "source_path": validated_artifact.normalized,
        "bytes": bytes.len(),
        "magic_format": magic_format,
        "sha256": sha256,
    });

    let summary_doc = json!({
        "protocol": PROTOCOL_VERSION,
        "bundle_id": bundle_id,
        "app": req.app,
        "recipe": req.recipe,
        "summary": req.summary,
        "created_at_epoch_s": now_epoch_s,
        "primary_artifact": artifact_meta,
    });

    let manifest_doc = json!({
        "protocol": PROTOCOL_VERSION,
        "bundle_id": bundle_id,
        "app": req.app,
        "recipe": req.recipe,
        "created_at_epoch_s": now_epoch_s,
        "artifacts": [artifact_meta],
    });

    // Write artifact payload first, then summary.json, then manifest.json atomically.
    atomic_write_bytes(&artifact_dest, &bytes, false)?;
    atomic_write_json(&summary_path, &summary_doc)?;
    atomic_write_json(&manifest_path, &manifest_doc)?;

    let session_meta = if let Some(ref session) = validated_session {
        let trajectory_path = session.resolved.join("trajectory.json");
        let session_path = session.resolved.join("session.json");
        let mut trajectory = read_json_array(&trajectory_path)?;

        let step = trajectory.len().saturating_add(1);
        let head_entry = json!({
            "step": step,
            "bundle_id": bundle_id,
            "bundle_dir": bundle_dir.to_string_lossy(),
            "app": req.app,
            "recipe": req.recipe,
            "summary": req.summary,
            "created_at_epoch_s": now_epoch_s,
            "primary_artifact": {
                "name": filename,
                "path": rel_artifact_path,
                "bytes": bytes.len(),
                "magic_format": magic_format,
                "sha256": sha256,
            },
        });
        trajectory.push(head_entry.clone());

        let trajectory_summary = build_trajectory_summary(&trajectory);
        let session_doc = json!({
            "protocol": PROTOCOL_VERSION,
            "session_dir": session.normalized,
            "updated_at_epoch_s": now_epoch_s,
            "head": head_entry,
            "trajectory_summary": trajectory_summary,
        });

        atomic_write_json(&trajectory_path, &Value::Array(trajectory.clone()))?;
        atomic_write_json(&session_path, &session_doc)?;
        // Mirror latest head artifact, summary, and manifest so viewer-go --root <session>
        // can render both the trajectory and the active artifact preview live.
        atomic_write_bytes(
            &session.resolved.join("artifacts").join(&filename),
            &bytes,
            false,
        )?;
        atomic_write_json(&session.resolved.join("summary.json"), &summary_doc)?;
        atomic_write_json(&session.resolved.join("manifest.json"), &manifest_doc)?;

        json!({
            "session_dir": session.normalized,
            "step": step,
            "total_steps": trajectory.len(),
            "session_path": session_path.to_string_lossy(),
            "trajectory_path": trajectory_path.to_string_lossy(),
        })
    } else {
        Value::Null
    };

    Ok(json!({
        "dry_run": false,
        "protocol": PROTOCOL_VERSION,
        "bundle_id": bundle_id,
        "bundle_dir": bundle_dir.to_string_lossy(),
        "app": req.app,
        "recipe": req.recipe,
        "summary": req.summary,
        "manifest_path": manifest_path.to_string_lossy(),
        "summary_path": summary_path.to_string_lossy(),
        "artifact": artifact_meta,
        "session": session_meta,
    }))
}

/// Read-only inspection of either a `preview-bundle/v1` session directory
/// (compact `trajectory_summary` without dumping `trajectory.json`) or a single
/// bundle directory (`manifest.json`, `summary.json`, and real artifact verification).
pub fn cmd_inspect(target: &str, root: &Path) -> Result<Value, AppError> {
    let xdg = XdgPaths::resolve();
    inspect_with_xdg(target, root, &xdg)
}

fn inspect_with_xdg(target: &str, root: &Path, xdg: &XdgPaths) -> Result<Value, AppError> {
    let validated = validate_safe_path(target, root)?;

    if !validated.resolved.is_dir() {
        return Err(AppError::not_found(
            "BUNDLE_NOT_FOUND",
            format!(
                "Preview bundle or session directory '{}' does not exist",
                validated.normalized
            ),
            "Capture a real preview bundle first or pass an existing bundle/session directory.",
        )
        .with_details(json!({ "target": validated.normalized }))
        .with_next_actions(vec![
            "cli-craft schema preview.capture --json".to_string(),
            "cli-craft schema preview.inspect --json".to_string(),
        ]));
    }

    let session_path = validated.resolved.join("session.json");
    if session_path.is_file() {
        return inspect_session(&validated.resolved, &validated.normalized, root, xdg);
    }

    let manifest_path = validated.resolved.join("manifest.json");
    if manifest_path.is_file() {
        return inspect_bundle(&validated.resolved, &validated.normalized);
    }

    Err(AppError::not_found(
        "BUNDLE_NOT_FOUND",
        format!(
            "No preview-bundle/v1 manifest.json or session.json found in '{}'",
            validated.normalized
        ),
        "Pass a directory created by 'cli-craft preview capture'.",
    )
    .with_details(json!({ "target": validated.normalized }))
    .with_next_actions(vec![
        "cli-craft schema preview.capture --json".to_string(),
        "cli-craft schema preview.inspect --json".to_string(),
    ]))
}

fn inspect_session(
    session_dir: &Path,
    normalized_target: &str,
    root: &Path,
    xdg: &XdgPaths,
) -> Result<Value, AppError> {
    let session_path = session_dir.join("session.json");
    let session_doc = read_json_object(&session_path, "INVALID_SESSION_JSON")?;

    let protocol = session_doc
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or(PROTOCOL_VERSION);
    let updated_at_epoch_s = session_doc
        .get("updated_at_epoch_s")
        .cloned()
        .unwrap_or(Value::Null);
    let head = session_doc.get("head").cloned().unwrap_or(Value::Null);

    let trajectory_summary = if let Some(summary) = session_doc.get("trajectory_summary") {
        summary.clone()
    } else {
        let trajectory_path = session_dir.join("trajectory.json");
        if trajectory_path.is_file() {
            let entries = read_json_array(&trajectory_path)?;
            build_trajectory_summary(&entries)
        } else {
            json!({
                "total_steps": 0,
                "first_bundle_id": Value::Null,
                "latest_bundle_id": Value::Null,
                "apps": [],
                "recipes": [],
                "recent_steps": [],
            })
        }
    };

    let head_verified = head
        .get("bundle_dir")
        .and_then(Value::as_str)
        .and_then(|dir| resolve_allowed_bundle_dir(dir, root, xdg))
        .and_then(|bundle_path| {
            if bundle_path.join("manifest.json").is_file() {
                inspect_bundle(&bundle_path, &bundle_path.to_string_lossy()).ok()
            } else {
                None
            }
        })
        .and_then(|report| report.get("verified").and_then(Value::as_bool))
        .unwrap_or(false);

    Ok(json!({
        "kind": "session",
        "protocol": protocol,
        "target": normalized_target,
        "updated_at_epoch_s": updated_at_epoch_s,
        "head_verified": head_verified,
        "head": head,
        "trajectory_summary": trajectory_summary,
    }))
}

fn inspect_bundle(bundle_dir: &Path, normalized_target: &str) -> Result<Value, AppError> {
    let manifest_path = bundle_dir.join("manifest.json");
    let manifest = read_json_object(&manifest_path, "INVALID_MANIFEST_JSON")?;

    let summary_path = bundle_dir.join("summary.json");
    let summary_doc = if summary_path.is_file() {
        Some(read_json_object(&summary_path, "INVALID_SUMMARY_JSON")?)
    } else {
        None
    };

    let summary_text = summary_doc
        .as_ref()
        .and_then(|doc| doc.get("summary").cloned())
        .unwrap_or(Value::Null);

    let artifacts_arr = manifest
        .get("artifacts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut verified_artifacts = Vec::with_capacity(artifacts_arr.len());
    for entry in &artifacts_arr {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("artifact");
        let rel_path = entry.get("path").and_then(Value::as_str).unwrap_or("");
        let expected_sha = entry.get("sha256").and_then(Value::as_str);
        let expected_bytes = entry.get("bytes").and_then(Value::as_u64);
        let expected_magic = entry.get("magic_format").and_then(Value::as_str);

        let safe_artifact = if rel_path.is_empty() {
            None
        } else {
            validate_safe_path(rel_path, bundle_dir).ok()
        };

        let verification = match safe_artifact {
            Some(valid) if valid.resolved.is_file() => match fs::read(&valid.resolved) {
                Ok(bytes) => {
                    let actual_bytes = bytes.len() as u64;
                    let actual_sha = sha256_hex(&bytes);
                    let actual_magic = detect_magic_format(&bytes, &valid.resolved);
                    let sha_ok = expected_sha.is_none_or(|exp| exp == actual_sha);
                    let bytes_ok = expected_bytes.is_none_or(|exp| exp == actual_bytes);
                    let magic_ok = expected_magic.is_none_or(|exp| exp == actual_magic);
                    let verified = actual_bytes > 0 && sha_ok && bytes_ok && magic_ok;

                    json!({
                        "name": name,
                        "path": rel_path,
                        "exists": true,
                        "bytes": actual_bytes,
                        "expected_bytes": expected_bytes,
                        "magic_format": actual_magic,
                        "expected_magic_format": expected_magic,
                        "sha256": actual_sha,
                        "sha256_match": sha_ok,
                        "verified": verified,
                    })
                }
                Err(_) => json!({
                    "name": name,
                    "path": rel_path,
                    "exists": false,
                    "bytes": 0,
                    "expected_bytes": expected_bytes,
                    "magic_format": Value::Null,
                    "expected_magic_format": expected_magic,
                    "sha256": Value::Null,
                    "sha256_match": false,
                    "verified": false,
                }),
            },
            _ => json!({
                "name": name,
                "path": rel_path,
                "exists": false,
                "bytes": 0,
                "expected_bytes": expected_bytes,
                "magic_format": Value::Null,
                "expected_magic_format": expected_magic,
                "sha256": Value::Null,
                "sha256_match": false,
                "verified": false,
            }),
        };

        verified_artifacts.push(verification);
    }

    let all_verified = !verified_artifacts.is_empty()
        && verified_artifacts
            .iter()
            .all(|a| a.get("verified").and_then(Value::as_bool).unwrap_or(false));

    Ok(json!({
        "kind": "bundle",
        "protocol": manifest.get("protocol").cloned().unwrap_or_else(|| json!(PROTOCOL_VERSION)),
        "target": normalized_target,
        "bundle_id": manifest.get("bundle_id").cloned().unwrap_or(Value::Null),
        "app": manifest.get("app").cloned().unwrap_or(Value::Null),
        "recipe": manifest.get("recipe").cloned().unwrap_or(Value::Null),
        "summary": summary_text,
        "created_at_epoch_s": manifest.get("created_at_epoch_s").cloned().unwrap_or(Value::Null),
        "verified": all_verified,
        "artifact_count": verified_artifacts.len(),
        "artifacts": verified_artifacts,
    }))
}

fn resolve_allowed_bundle_dir(raw: &str, root: &Path, xdg: &XdgPaths) -> Option<PathBuf> {
    if let Ok(v) = validate_safe_path(raw, root) {
        return Some(v.resolved);
    }
    if let Ok(v) = validate_safe_path(raw, &xdg.state_dir) {
        return Some(v.resolved);
    }
    None
}

fn build_trajectory_summary(trajectory: &[Value]) -> Value {
    let total_steps = trajectory.len();
    let first_bundle_id = trajectory
        .first()
        .and_then(|e| e.get("bundle_id"))
        .cloned()
        .unwrap_or(Value::Null);
    let latest_bundle_id = trajectory
        .last()
        .and_then(|e| e.get("bundle_id"))
        .cloned()
        .unwrap_or(Value::Null);

    let mut apps = BTreeSet::new();
    let mut recipes = BTreeSet::new();
    for entry in trajectory {
        if let Some(app) = entry.get("app").and_then(Value::as_str) {
            apps.insert(app.to_string());
        }
        if let Some(recipe) = entry.get("recipe").and_then(Value::as_str) {
            recipes.insert(recipe.to_string());
        }
    }

    let start = total_steps.saturating_sub(RECENT_STEPS_LIMIT);
    let recent_steps: Vec<Value> = trajectory
        .get(start..)
        .unwrap_or(&[])
        .iter()
        .map(|entry| {
            json!({
                "step": entry.get("step").cloned().unwrap_or(Value::Null),
                "bundle_id": entry.get("bundle_id").cloned().unwrap_or(Value::Null),
                "app": entry.get("app").cloned().unwrap_or(Value::Null),
                "recipe": entry.get("recipe").cloned().unwrap_or(Value::Null),
                "summary": entry.get("summary").cloned().unwrap_or(Value::Null),
                "magic_format": entry
                    .get("primary_artifact")
                    .and_then(|a| a.get("magic_format"))
                    .cloned()
                    .unwrap_or(Value::Null),
            })
        })
        .collect();

    json!({
        "total_steps": total_steps,
        "first_bundle_id": first_bundle_id,
        "latest_bundle_id": latest_bundle_id,
        "apps": apps.into_iter().collect::<Vec<_>>(),
        "recipes": recipes.into_iter().collect::<Vec<_>>(),
        "recent_steps": recent_steps,
    })
}

fn validate_component_identifier(value: &str, kind: &str) -> Result<(), AppError> {
    validate_identifier(value, kind)?;
    if value.contains('/') || value.contains('\\') {
        return Err(AppError::validation(
            "INVALID_IDENTIFIER",
            format!("Path separator '/' or '\\' is forbidden in {kind}"),
            format!("Provide a single clean segment for {kind} without path separators."),
        )
        .with_details(json!({ "kind": kind, "value": value })));
    }
    Ok(())
}

fn read_json_object(path: &Path, invalid_code: &str) -> Result<Value, AppError> {
    let raw = fs::read_to_string(path).map_err(|e| {
        AppError::operational(
            "FILE_READ_FAILED",
            format!("Failed to read '{}': {e}", path.display()),
            "Verify file permissions and retry.",
        )
    })?;
    let val: Value = serde_json::from_str(&raw).map_err(|e| {
        AppError::validation(
            invalid_code,
            format!("File '{}' contains invalid JSON: {e}", path.display()),
            "Regenerate the preview bundle with 'cli-craft preview capture'.",
        )
    })?;
    if !val.is_object() {
        return Err(AppError::validation(
            invalid_code,
            format!("File '{}' must contain a JSON object", path.display()),
            "Regenerate the preview bundle with 'cli-craft preview capture'.",
        ));
    }
    Ok(val)
}

fn read_json_array(path: &Path) -> Result<Vec<Value>, AppError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path).map_err(|e| {
        AppError::operational(
            "FILE_READ_FAILED",
            format!("Failed to read trajectory '{}': {e}", path.display()),
            "Verify file permissions and retry.",
        )
    })?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let val: Value = serde_json::from_str(&raw).map_err(|e| {
        AppError::validation(
            "CORRUPT_TRAJECTORY_JSON",
            format!(
                "Trajectory file '{}' contains invalid JSON: {e}",
                path.display()
            ),
            "Repair or remove the malformed trajectory.json file and retry.",
        )
    })?;
    match val {
        Value::Array(arr) => Ok(arr),
        _ => Err(AppError::validation(
            "CORRUPT_TRAJECTORY_JSON",
            format!(
                "Trajectory file '{}' must contain a JSON array",
                path.display()
            ),
            "Repair or remove the malformed trajectory.json file and retry.",
        )),
    }
}

fn atomic_write_json(path: &Path, value: &Value) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| {
        AppError::operational(
            "SERIALIZE_FAILED",
            format!("Failed to serialize JSON for '{}': {e}", path.display()),
            "Retry the command.",
        )
    })?;
    atomic_write_bytes(path, &bytes, false)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::error::ExitCode;

    fn test_xdg(base: &Path) -> XdgPaths {
        XdgPaths {
            config_dir: base.join("config"),
            data_dir: base.join("data"),
            state_dir: base.join("state"),
            cache_dir: base.join("cache"),
            runtime_dir: base.join("runtime"),
        }
    }

    #[test]
    fn spec_case_29_missing_artifact_matches_stderr_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let req = PreviewCaptureRequest {
            app: "blender".to_string(),
            recipe: "quick".to_string(),
            artifact: "missing.png".to_string(),
            summary: None,
            session_dir: None,
            out_root: None,
            dry_run: false,
        };
        let err = capture_with_xdg(&req, tmp.path(), &test_xdg(tmp.path()))
            .expect_err("missing artifact must fail");
        assert_eq!(err.exit_code, ExitCode::NotFound);

        let expected = include_str!("../../spec/cases/29-preview-capture-missing-artifact.stderr")
            .trim_end_matches(['\r', '\n']);
        assert_eq!(err.render_json(), expected);
    }

    #[test]
    fn spec_case_30_dry_run_matches_stdout_byte_for_byte() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let png_bytes = include_bytes!("../../spec/cases/30-preview-capture-dry-run.in/frame.png");
        fs::write(tmp.path().join("frame.png"), png_bytes).expect("write frame.png");

        let req = PreviewCaptureRequest {
            app: "blender".to_string(),
            recipe: "quick".to_string(),
            artifact: "frame.png".to_string(),
            summary: Some("Hero angle".to_string()),
            session_dir: None,
            out_root: None,
            dry_run: true,
        };
        let xdg = test_xdg(tmp.path());
        let val = capture_with_xdg(&req, tmp.path(), &xdg).expect("dry-run succeeds");
        let actual = serde_json::to_string(&val).expect("compact json");
        let expected = include_str!("../../spec/cases/30-preview-capture-dry-run.stdout")
            .trim_end_matches(['\r', '\n']);
        assert_eq!(actual, expected);
        assert!(!xdg.state_dir.exists(), "dry-run must never write state");
    }

    #[test]
    fn rejects_zero_byte_artifact_under_gate_g5() {
        let tmp = tempfile::tempdir().expect("tempdir");
        fs::write(tmp.path().join("empty.png"), b"").expect("write empty");

        let req = PreviewCaptureRequest {
            app: "blender".to_string(),
            recipe: "quick".to_string(),
            artifact: "empty.png".to_string(),
            summary: None,
            session_dir: None,
            out_root: None,
            dry_run: false,
        };
        let err = capture_with_xdg(&req, tmp.path(), &test_xdg(tmp.path()))
            .expect_err("empty artifact must fail");
        assert_eq!(err.exit_code, ExitCode::Validation);
        assert_eq!(err.code, "EMPTY_ARTIFACT");
    }

    #[test]
    fn detect_magic_format_identifies_all_supported_signatures() {
        let p = Path::new("fake.ext");
        assert_eq!(detect_magic_format(b"\x89PNG\r\n\x1a\nrest", p), "png");
        assert_eq!(detect_magic_format(b"%PDF-1.7\n", p), "pdf");
        assert_eq!(detect_magic_format(&[0xff, 0xd8, 0xff, 0xe0], p), "jpeg");
        assert_eq!(detect_magic_format(b"GIF87a...", p), "gif");
        assert_eq!(detect_magic_format(b"GIF89a...", p), "gif");
        assert_eq!(detect_magic_format(b"RIFF\x24\x00\x00\x00WEBP", p), "webp");
        assert_eq!(detect_magic_format(b"PK\x03\x04\x14\x00", p), "zip");
        assert_eq!(detect_magic_format(b"\x00\x00\x00\x18ftypmp42", p), "mp4");
        assert_eq!(
            detect_magic_format(b"  <svg xmlns=\"http://www.w3.org/2000/svg\"/>", p),
            "svg"
        );
        assert_eq!(
            detect_magic_format(b"<?xml version=\"1.0\"?><svg></svg>", p),
            "svg"
        );
        assert_eq!(detect_magic_format(b"{\"ok\":true}", p), "json");
        assert_eq!(detect_magic_format(b"[1, 2, 3]", p), "json");
        assert_eq!(detect_magic_format(b"{not-valid-json", p), "text");
        assert_eq!(
            detect_magic_format(b"plain text pretending to be png", Path::new("fake.png")),
            "text"
        );
        assert_eq!(detect_magic_format(&[0x00, 0xff, 0xfe, 0x80], p), "binary");
    }

    #[test]
    fn live_capture_writes_immutable_bundle_and_inspect_verifies_artifacts() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let png_bytes = include_bytes!("../../spec/cases/30-preview-capture-dry-run.in/frame.png");
        fs::write(tmp.path().join("frame.png"), png_bytes).expect("write frame.png");

        let req = PreviewCaptureRequest {
            app: "blender".to_string(),
            recipe: "hero".to_string(),
            artifact: "frame.png".to_string(),
            summary: Some("Camera 1".to_string()),
            session_dir: None,
            out_root: Some("bundles".to_string()),
            dry_run: false,
        };
        let xdg = test_xdg(tmp.path());
        let captured = capture_with_xdg(&req, tmp.path(), &xdg).expect("live capture");
        assert_eq!(captured["dry_run"], false);
        assert_eq!(captured["protocol"], "preview-bundle/v1");
        assert_eq!(captured["bundle_id"], "02a3e298f153_hero");
        assert_eq!(captured["artifact"]["magic_format"], "png");
        assert!(captured["session"].is_null());

        let bundle_rel = "bundles/02a3e298f153_hero";
        let bundle_dir = tmp.path().join(bundle_rel);
        assert!(bundle_dir.join("manifest.json").is_file());
        assert!(bundle_dir.join("summary.json").is_file());
        assert!(bundle_dir.join("artifacts/frame.png").is_file());

        let inspected = inspect_with_xdg(bundle_rel, tmp.path(), &xdg).expect("inspect bundle");
        assert_eq!(inspected["kind"], "bundle");
        assert_eq!(inspected["verified"], true);
        assert_eq!(inspected["summary"], "Camera 1");
        assert_eq!(inspected["artifact_count"], 1);
        assert_eq!(inspected["artifacts"][0]["sha256_match"], true);

        // Tampering with the artifact causes inspect to honestly report verification failure.
        fs::write(bundle_dir.join("artifacts/frame.png"), b"tampered-bytes").expect("tamper");
        let tampered = inspect_with_xdg(bundle_rel, tmp.path(), &xdg).expect("inspect tampered");
        assert_eq!(tampered["verified"], false);
        assert_eq!(tampered["artifacts"][0]["sha256_match"], false);
    }

    #[test]
    fn session_capture_appends_trajectory_and_inspect_returns_compact_summary() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let xdg = test_xdg(tmp.path());

        for i in 1..=7u8 {
            let fname = format!("shot_{i}.png");
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.extend_from_slice(&[0, 0, 0, i, b'I', b'H', b'D', b'R']);
            fs::write(tmp.path().join(&fname), &bytes).expect("write shot");

            let req = PreviewCaptureRequest {
                app: "blender".to_string(),
                recipe: format!("step{i}"),
                artifact: fname,
                summary: Some(format!("Pass {i}")),
                session_dir: Some("live-session".to_string()),
                out_root: Some("out".to_string()),
                dry_run: false,
            };
            let res = capture_with_xdg(&req, tmp.path(), &xdg).expect("capture step");
            assert_eq!(res["session"]["step"], i);
            assert_eq!(res["session"]["total_steps"], i);
        }

        // trajectory.json holds all 7 append-only entries.
        let traj_raw = fs::read_to_string(tmp.path().join("live-session/trajectory.json"))
            .expect("read trajectory");
        let traj: Vec<Value> = serde_json::from_str(&traj_raw).expect("parse trajectory");
        assert_eq!(traj.len(), 7);
        assert_eq!(traj[0]["step"], 1);
        assert_eq!(traj[6]["step"], 7);

        // preview inspect on session returns compact summary (capped recent_steps) without raw trajectory array.
        let inspected = inspect_with_xdg("live-session", tmp.path(), &xdg).expect("inspect");
        assert_eq!(inspected["kind"], "session");
        assert_eq!(inspected["head_verified"], true);
        assert_eq!(inspected["head"]["step"], 7);
        assert_eq!(inspected["trajectory_summary"]["total_steps"], 7);
        assert_eq!(
            inspected["trajectory_summary"]["recent_steps"]
                .as_array()
                .expect("recent_steps")
                .len(),
            RECENT_STEPS_LIMIT
        );
        assert!(inspected.get("trajectory").is_none());
    }

    #[test]
    fn inspect_missing_or_empty_dir_returns_bundle_not_found() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let xdg = test_xdg(tmp.path());

        let err_missing = inspect_with_xdg("does-not-exist", tmp.path(), &xdg)
            .expect_err("missing dir must fail");
        assert_eq!(err_missing.exit_code, ExitCode::NotFound);
        assert_eq!(err_missing.code, "BUNDLE_NOT_FOUND");

        fs::create_dir(tmp.path().join("empty-dir")).expect("create empty dir");
        let err_empty = inspect_with_xdg("empty-dir", tmp.path(), &xdg)
            .expect_err("dir without manifest/session must fail");
        assert_eq!(err_empty.exit_code, ExitCode::NotFound);
        assert_eq!(err_empty.code, "BUNDLE_NOT_FOUND");
    }

    #[test]
    fn live_capture_uses_xdg_state_dir_by_default() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let xdg = test_xdg(tmp.path());
        fs::write(tmp.path().join("doc.pdf"), b"%PDF-1.7\nbody").expect("write pdf");

        let req = PreviewCaptureRequest {
            app: "pandoc".to_string(),
            recipe: "draft".to_string(),
            artifact: "doc.pdf".to_string(),
            summary: None,
            session_dir: None,
            out_root: None,
            dry_run: false,
        };
        let res = capture_with_xdg(&req, tmp.path(), &xdg).expect("capture xdg");
        let bundle_dir = PathBuf::from(res["bundle_dir"].as_str().expect("bundle_dir"));
        assert!(bundle_dir.starts_with(xdg.state_dir.join("previews/pandoc/draft")));
        assert!(bundle_dir.join("manifest.json").is_file());
        assert_eq!(res["artifact"]["magic_format"], "pdf");
    }
}
