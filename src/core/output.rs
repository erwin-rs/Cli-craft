use std::env;
use std::io::{self, IsTerminal};

use clap::ValueEnum;
use serde_json::{Map, Value, json};

use crate::core::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Json,
    Ndjson,
    Toon,
    Plain,
}

#[derive(Debug, Clone)]
pub struct OutputOptions {
    pub format: OutputFormat,
    pub fields: Option<Vec<String>>,
    pub limit: usize,
    pub cursor: Option<String>,
    pub max_bytes: Option<usize>,
    pub full: bool,
    pub quiet: bool,
    pub verbose: bool,
}

impl OutputOptions {
    pub fn validate_budget(&self) -> Result<(), AppError> {
        if !self.full && self.max_bytes.is_some_and(|n| n < 19) {
            return Err(AppError::validation(
                "OUTPUT_BUDGET_TOO_SMALL",
                "The minimum output budget is 19 bytes including the final newline.",
                "Raise --max-bytes before running the command.",
            ));
        }
        Ok(())
    }

    // Reserve the final newline even for raw text commands and empty lists.
    pub fn bounded(&self, value: String) -> String {
        let Some(max) = self.max_bytes.filter(|&n| !self.full && value.len() >= n) else {
            return value;
        };
        if matches!(self.format, OutputFormat::Plain | OutputFormat::Toon) {
            return "truncated: true".into();
        }
        let notice =
            json!({"truncated":true,"size_hint":{"max_bytes":max},"recovery_hint":"Raise limit"})
                .to_string();
        if notice.len() < max {
            notice
        } else {
            r#"{"truncated":true}"#.into()
        }
    }
}

/// Resolve output format with strict 2026 precedence:
/// 1. Explicit `--json` (highest priority, infallible switch)
/// 2. Explicit `--format`
/// 3. `CLI_CRAFT_OUTPUT_FORMAT` / `OUTPUT_FORMAT` env vars
/// 4. `!isatty(stdout)` -> compact `Json`; interactive TTY -> `Plain`
#[must_use]
pub fn resolve_format(force_json: bool, explicit: Option<OutputFormat>) -> OutputFormat {
    if force_json {
        return OutputFormat::Json;
    }
    if let Some(fmt) = explicit {
        return fmt;
    }
    for var in ["CLI_CRAFT_OUTPUT_FORMAT", "OUTPUT_FORMAT"] {
        if let Ok(val) = env::var(var) {
            match val.trim().to_ascii_lowercase().as_str() {
                "json" => return OutputFormat::Json,
                "ndjson" | "jsonl" => return OutputFormat::Ndjson,
                "toon" => return OutputFormat::Toon,
                "plain" => return OutputFormat::Plain,
                _ => {}
            }
        }
    }
    if io::stdout().is_terminal() {
        OutputFormat::Plain
    } else {
        OutputFormat::Json
    }
}

/// Check if ANSI styling is allowed (never in non-TTY, `NO_COLOR`, or `TERM=dumb`).
#[must_use]
pub fn color_allowed() -> bool {
    if env::var("NO_COLOR").is_ok_and(|v| !v.is_empty()) {
        return false;
    }
    if env::var("TERM").is_ok_and(|v| v.eq_ignore_ascii_case("dumb")) {
        return false;
    }
    if env::var("FORCE_COLOR").is_ok_and(|v| !v.is_empty() && v != "0") {
        return true;
    }
    io::stdout().is_terminal()
}

/// Parse an opaque `offset:<N>` pagination cursor.
pub fn parse_cursor(cursor: Option<&str>) -> Result<usize, AppError> {
    let Some(raw) = cursor else {
        return Ok(0);
    };
    let rest = raw.strip_prefix("offset:").ok_or_else(|| {
        AppError::validation(
            "INVALID_CURSOR",
            format!("Invalid pagination cursor '{raw}'"),
            "Pass a cursor returned by a previous call's next_cursor field (format: offset:<N>).",
        )
        .with_details(json!({ "cursor": raw }))
    })?;
    rest.parse::<usize>().map_err(|_| {
        AppError::validation(
            "INVALID_CURSOR",
            format!("Invalid pagination cursor '{raw}'"),
            "Pass a cursor returned by a previous call's next_cursor field (format: offset:<N>).",
        )
        .with_details(json!({ "cursor": raw }))
    })
}

/// Parse comma-separated `--fields` values.
#[must_use]
pub fn parse_fields(raw: Option<&str>) -> Option<Vec<String>> {
    raw.map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(ToString::to_string)
            .collect()
    })
}

/// Validate `--fields` against an explicit list of allowed field names and project an object.
pub fn project_object(
    obj: &Map<String, Value>,
    fields: &[String],
    allowed: &[&str],
    schema_cmd: &str,
) -> Result<Map<String, Value>, AppError> {
    let invalid: Vec<String> = fields
        .iter()
        .filter(|f| !allowed.contains(&f.as_str()))
        .cloned()
        .collect();
    if !invalid.is_empty() {
        let first = invalid.first().cloned().unwrap_or_default();
        return Err(AppError::validation(
            "INVALID_FIELD_MASK",
            format!("Unknown field '{first}' in --fields mask"),
            format!("Use valid field names or run '{schema_cmd}' to inspect output fields."),
        )
        .with_details(json!({
            "invalid_fields": invalid,
            "allowed_fields": allowed,
        }))
        .with_next_actions(vec![schema_cmd.to_string()]));
    }

    let mut out = Map::new();
    for f in fields {
        if let Some(val) = obj.get(f) {
            out.insert(f.clone(), val.clone());
        }
    }
    Ok(out)
}

/// Render a paginated collection honoring `--fields`, `--limit`, `--cursor`,
/// `--max-bytes`/`--full`, and `--format json|ndjson|toon|plain`.
pub fn render_paginated_list(
    all_items: &[Value],
    allowed_fields: &[&str],
    schema_cmd: &str,
    opts: &OutputOptions,
) -> Result<String, AppError> {
    if opts.limit == 0 || opts.limit > 200 {
        return Err(AppError::validation(
            "INVALID_LIMIT",
            format!("--limit must be between 1 and 200 (got {})", opts.limit),
            "Pass --limit with a value from 1 to 200.",
        )
        .with_details(json!({ "limit": opts.limit, "min": 1, "max": 200 })));
    }

    // Validate fields upfront even if the list is empty so agents catch typos immediately.
    if let Some(ref fields) = opts.fields {
        let invalid: Vec<String> = fields
            .iter()
            .filter(|f| !allowed_fields.contains(&f.as_str()))
            .cloned()
            .collect();
        if !invalid.is_empty() {
            let first = invalid.first().cloned().unwrap_or_default();
            return Err(AppError::validation(
                "INVALID_FIELD_MASK",
                format!("Unknown field '{first}' in --fields mask"),
                format!("Use valid field names or run '{schema_cmd}' to inspect output fields."),
            )
            .with_details(json!({
                "invalid_fields": invalid,
                "allowed_fields": allowed_fields,
            }))
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
    }

    let offset = parse_cursor(opts.cursor.as_deref())?;
    let total = all_items.len();
    let slice: Vec<Value> = all_items
        .iter()
        .skip(offset)
        .take(opts.limit)
        .map(|item| match (&opts.fields, item) {
            (Some(fields), Value::Object(map)) => {
                let mut projected = Map::new();
                for f in fields {
                    if let Some(v) = map.get(f) {
                        projected.insert(f.clone(), v.clone());
                    }
                }
                Value::Object(projected)
            }
            _ => item.clone(),
        })
        .collect();

    let next_offset = offset.saturating_add(slice.len());
    let has_more = next_offset < total;
    let next_cursor: Option<String> = if has_more {
        Some(format!("offset:{next_offset}"))
    } else {
        None
    };

    match opts.format {
        OutputFormat::Json => {
            let full_payload = json!({
                "items": slice,
                "total": total,
                "has_more": has_more,
                "next_cursor": next_cursor,
            });
            let full_str = to_compact_json(&full_payload)?;
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && full_str.len() >= max_bytes
            {
                let full_bytes = full_str.len();
                let mut best: Option<String> = None;
                for count in (0..=slice.len()).rev() {
                    let sub_next = offset.saturating_add(count);
                    let sub_has_more = sub_next < total;
                    let sub_cursor = if sub_has_more {
                        Some(format!("offset:{sub_next}"))
                    } else {
                        None
                    };
                    let candidate = json!({
                        "items": &slice[..count],
                        "total": total,
                        "shown_items": count,
                        "truncated": true,
                        "size_hint": {
                            "max_bytes": max_bytes,
                            "full_bytes": full_bytes,
                        },
                        "has_more": sub_has_more,
                        "next_cursor": sub_cursor,
                        "recovery_hint": "Pass --full to bypass truncation or narrow with --fields / --limit.",
                    });
                    let rendered = to_compact_json(&candidate)?;
                    if rendered.len() < max_bytes || count == 0 {
                        best = Some(rendered);
                        break;
                    }
                }
                return Ok(best.unwrap_or(full_str));
            }
            Ok(full_str)
        }
        OutputFormat::Ndjson => {
            if slice.is_empty() {
                return to_compact_json(&json!({
                    "items": [],
                    "total": total,
                    "has_more": has_more,
                    "next_cursor": next_cursor,
                }));
            }
            let mut lines = Vec::with_capacity(slice.len());
            for item in &slice {
                lines.push(to_compact_json(item)?);
            }
            let full = lines.join("\n");
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && full.len() >= max_bytes
            {
                let full_bytes = full.len();
                let mut count = lines.len();
                let mut used = full_bytes;
                loop {
                    let next = offset.saturating_add(count);
                    let notice = to_compact_json(&json!({
                        "truncated":true,"shown_items":count,"total":total,
                        "next_cursor":format!("offset:{next}"),
                        "size_hint":{"max_bytes":max_bytes,"full_bytes":full_bytes},
                        "recovery_hint":"Raise --max-bytes or narrow --fields."
                    }))?;
                    if count == 0 {
                        return Ok(opts.bounded(notice));
                    }
                    if used + 1 + notice.len() < max_bytes {
                        return Ok(format!("{}\n{notice}", lines[..count].join("\n")));
                    }
                    count -= 1;
                    used = used.saturating_sub(lines[count].len() + 1);
                }
            }
            Ok(full)
        }
        OutputFormat::Toon => {
            let columns: Vec<String> = if let Some(ref f) = opts.fields {
                f.clone()
            } else if let Some(Value::Object(first)) = slice.first() {
                first.keys().cloned().collect()
            } else {
                allowed_fields.iter().map(|s| (*s).to_string()).collect()
            };
            let full = encode_toon_list(
                "items",
                &columns,
                &slice,
                total,
                has_more,
                next_cursor.as_deref(),
            );
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && full.len() >= max_bytes
            {
                let full_bytes = full.len();
                for count in (0..=slice.len()).rev() {
                    let sub_next = offset.saturating_add(count);
                    let sub_has_more = sub_next < total;
                    let sub_cursor = if sub_has_more {
                        Some(format!("offset:{sub_next}"))
                    } else {
                        None
                    };
                    let mut candidate = encode_toon_list(
                        "items",
                        &columns,
                        &slice[..count],
                        total,
                        sub_has_more,
                        sub_cursor.as_deref(),
                    );
                    candidate.push_str(&format!(
                        "\ntruncated: true\nfull_bytes: {full_bytes}\nmax_bytes: {max_bytes}\nrecovery_hint: Pass --full or narrow with --fields / --limit."
                    ));
                    if candidate.len() < max_bytes || count == 0 {
                        return Ok(candidate);
                    }
                }
            }
            Ok(full)
        }
        OutputFormat::Plain => {
            if slice.is_empty() {
                return Ok("items: 0 (empty)".to_string());
            }
            let columns: Vec<String> = if let Some(ref f) = opts.fields {
                f.clone()
            } else if let Some(Value::Object(first)) = slice.first() {
                first.keys().cloned().collect()
            } else {
                Vec::new()
            };
            let mut out = Vec::new();
            out.push(columns.join("\t"));
            for item in &slice {
                if let Value::Object(map) = item {
                    let row: Vec<String> = columns
                        .iter()
                        .map(|c| map.get(c).map(format_scalar_plain).unwrap_or_default())
                        .collect();
                    out.push(row.join("\t"));
                }
            }
            let full = out.join("\n");
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && full.len() >= max_bytes
            {
                let full_bytes = full.len();
                return Ok(format!(
                    "truncated: true (full_bytes={full_bytes}, max_bytes={max_bytes})\nhint: Pass --full or narrow with --fields / --limit."
                ));
            }
            Ok(full)
        }
    }
}

/// Render a single structured value according to `OutputOptions`.
pub fn render_value(
    value: &Value,
    allowed_fields: Option<&[&str]>,
    schema_cmd: &str,
    opts: &OutputOptions,
) -> Result<String, AppError> {
    let projected = match (&opts.fields, value, allowed_fields) {
        (Some(fields), Value::Object(map), Some(allowed)) => {
            Value::Object(project_object(map, fields, allowed, schema_cmd)?)
        }
        (Some(fields), Value::Object(map), None) => {
            let allowed: Vec<&str> = map.keys().map(String::as_str).collect();
            Value::Object(project_object(map, fields, &allowed, schema_cmd)?)
        }
        (Some(_), _, _) => {
            return Err(AppError::validation(
                "INVALID_FIELD_MASK",
                "Cannot apply --fields mask to a non-object value",
                format!("Omit --fields or run '{schema_cmd}' to inspect output shape."),
            )
            .with_next_actions(vec![schema_cmd.to_string()]));
        }
        _ => value.clone(),
    };

    match opts.format {
        OutputFormat::Json | OutputFormat::Ndjson => {
            let s = to_compact_json(&projected)?;
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && s.len() >= max_bytes
            {
                let truncated = json!({
                    "truncated": true,
                    "size_hint": {
                        "max_bytes": max_bytes,
                        "full_bytes": s.len(),
                    },
                    "recovery_hint": "Pass --full to bypass truncation or narrow with --fields.",
                });
                return to_compact_json(&truncated);
            }
            Ok(s)
        }
        OutputFormat::Toon => {
            let rendered = encode_toon_object(&projected);
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && rendered.len() >= max_bytes
            {
                return Ok(format!(
                    "truncated: true\nfull_bytes: {}\nmax_bytes: {max_bytes}\nrecovery_hint: Pass --full to bypass truncation or narrow with --fields.",
                    rendered.len()
                ));
            }
            Ok(rendered)
        }
        OutputFormat::Plain => {
            let rendered = encode_plain_object(&projected);
            if !opts.full
                && let Some(max_bytes) = opts.max_bytes
                && rendered.len() >= max_bytes
            {
                return Ok(format!(
                    "truncated: true (full_bytes={}, max_bytes={max_bytes})\nhint: Pass --full to bypass truncation or narrow with --fields.",
                    rendered.len()
                ));
            }
            Ok(rendered)
        }
    }
}

pub fn to_compact_json(value: &Value) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|e| {
        AppError::operational(
            "SERIALIZATION_FAILED",
            format!("Failed to serialize JSON output: {e}"),
            "Retry the command.",
        )
    })
}

/// Encode a uniform array of objects in TOON (Token-Oriented Object Notation).
#[must_use]
pub fn encode_toon_list(
    name: &str,
    columns: &[String],
    items: &[Value],
    total: usize,
    has_more: bool,
    next_cursor: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("{name}[{}]{{{}}}:", items.len(), columns.join(",")));
    for item in items {
        if let Value::Object(map) = item {
            let cells: Vec<String> = columns
                .iter()
                .map(|col| map.get(col).map(format_toon_cell).unwrap_or_default())
                .collect();
            lines.push(format!("  {}", cells.join(",")));
        }
    }
    lines.push(format!("total: {total}"));
    lines.push(format!("has_more: {has_more}"));
    match next_cursor {
        Some(c) => lines.push(format!("next_cursor: {c}")),
        None => lines.push("next_cursor: null".to_string()),
    }
    lines.join("\n")
}

#[must_use]
pub fn encode_toon_object(value: &Value) -> String {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| format!("{k}: {}", format_toon_cell(v)))
            .collect::<Vec<_>>()
            .join("\n"),
        other => format_toon_cell(other),
    }
}

#[must_use]
pub fn encode_plain_object(value: &Value) -> String {
    match value {
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| format!("{k}: {}", format_scalar_plain(v)))
            .collect::<Vec<_>>()
            .join("\n"),
        other => format_scalar_plain(other),
    }
}

fn format_toon_cell(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            if s.contains(',') || s.contains('\n') || s.contains('"') {
                format!("\"{}\"", s.replace('"', "\\\"").replace('\n', "\\n"))
            } else {
                s.clone()
            }
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn format_scalar_plain(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.replace(['\n', '\t'], " "),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Emit diagnostic telemetry strictly to stderr when `--verbose` is enabled.
pub fn diag(opts: &OutputOptions, event: &str, detail: &str) {
    if opts.verbose && !opts.quiet {
        let line = json!({ "level": "debug", "event": event, "detail": detail });
        if let Ok(s) = serde_json::to_string(&line) {
            eprintln!("{s}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toon_encoding_matches_spec() {
        let items = vec![
            json!({"id": "G1", "code": "ZERO_BLOCK_HEADLESS", "blocking": true}),
            json!({"id": "G2", "code": "STDOUT_JSON_PURITY", "blocking": true}),
        ];
        let out = encode_toon_list(
            "items",
            &["id".into(), "code".into(), "blocking".into()],
            &items,
            8,
            true,
            Some("offset:2"),
        );
        assert_eq!(
            out,
            "items[2]{id,code,blocking}:\n  G1,ZERO_BLOCK_HEADLESS,true\n  G2,STDOUT_JSON_PURITY,true\ntotal: 8\nhas_more: true\nnext_cursor: offset:2"
        );
    }
}
