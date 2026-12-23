//! Update only known generator-owned fragments. Never overwrite a customized region.
use super::*;
use std::io::Write;

fn upgrade_main(mut source: String) -> Result<String> {
    let mut patch = |old: &str, start: &str, end: &str| -> Result<()> {
        let (_, tail) = emit::MAIN
            .split_once(start)
            .context("missing template anchor")?;
        let (body, _) = tail.split_once(end).context("missing template boundary")?;
        ensure!(
            source.matches(old).count() == 1,
            "customized or ambiguous src/main.rs near {start:?}. Review this change manually"
        );
        source = source.replacen(old, &format!("{start}{body}"), 1);
        Ok(())
    };
    patch(
        "    result_file: Option<String>,\n",
        "    result_file: Option<String>,\n",
        "}\nimpl Options",
    )?;
    patch(
        r#"    let mut result = backend::run(&data, op, &params, opts).map_err(|mut e| {
        if e.exit == 5
            && !(matches!(op["method"].as_str(), Some("GET" | "HEAD" | "OPTIONS"))
                || op["annotations"]["readOnlyHint"] == true)
        {
"#,
        "    let may_write = ",
        "            e.retryable = false;",
    )?;
    patch(
        "    redact(&mut result);\n",
        "    redact(&mut result);\n",
        "    Ok(Some(result))",
    )?;
    patch(
        "    let total = v.as_array().map(Vec::len);\n",
        "    if let Some(receipt) = &opts.completion",
        "    let mut meta = json!",
    )?;
    patch(
        "    let mut file = None;\n",
        "    if let Some(size) = opts.capture {",
        "    if !opts.dry\n",
    )?;
    patch(
        "    let result = (|| {\n",
        "    let result: Result<()> = (|| {\n",
        "        if let Some(v) = execute",
    )?;
    patch(
        "    result\n}\n\nfn main() {",
        "    result.map_err(|error| {",
        "\n    if let Err(e) = start()",
    )?;
    patch(
        "            \"--max-bytes\" => {\n",
        "            \"--capture-bytes\" => {",
        "                opts.bytes = Some(",
    )?;
    patch(
        "fn budget_error() -> CliError {\n",
        "// A standalone process performs one call.",
        "    invalid_code(",
    )?;
    patch(
        "    out[\"deadline_ms\"] = json!(op[\"timeout_ms\"].as_u64().unwrap_or(30000));\n",
        "    out[\"capture_bytes\"]",
        "    if data[\"backend\"] == \"openapi\" {",
    )?;
    Ok(source.replace(
        "--max-bytes N --result-file",
        "--max-bytes N --capture-bytes N --result-file",
    ))
}

pub(super) fn capture_source(s: &str) -> String {
    s.replace(
        ".take(16777217)",
        ".take(crate::capture_bytes() as u64 + 1)",
    )
    .replace(
        "if bytes.len() > 16777216 {",
        "if bytes.len() > crate::capture_bytes() {",
    )
    .replace("output exceeds 16 MiB", "output exceeds --capture-bytes")
    .replace(
        ".limit(16 * 1024 * 1024)",
        ".limit(crate::capture_bytes() as u64)",
    )
    .replace("const MAX_RPC_LINE_BYTES: usize = 16 * 1024 * 1024;\n", "")
    .replace("const MAX_HTTP_BODY_BYTES: u64 = 16 * 1024 * 1024;\n", "")
    .replace(
        "read_bounded_line(&mut reader, MAX_RPC_LINE_BYTES)",
        "read_bounded_line(&mut reader, crate::capture_bytes())",
    )
    .replace(
        ".limit(MAX_HTTP_BODY_BYTES)",
        ".limit(crate::capture_bytes() as u64)",
    )
}

fn copy_tree(from: &Path, to: &Path, skipped: &mut Vec<String>, root: &Path) -> Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let n = name.to_string_lossy();
        if matches!(
            n.as_ref(),
            "target" | ".git" | "node_modules" | "__pycache__" | ".coverage.json.lock"
        ) || n == ".env"
            || n.starts_with(".env.")
        {
            skipped.push(path.strip_prefix(root)?.display().to_string());
            continue;
        }
        let dest = to.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&dest)?;
            copy_tree(&path, &dest, skipped, root)?;
        } else {
            ensure!(
                kind.is_file(),
                "cannot stage link or special file: {}",
                path.display()
            );
            fs::copy(&path, &dest)?;
            fs::File::open(&dest)?.sync_all()?;
        }
    }
    Ok(())
}

pub(super) fn stage(
    project: &Path,
    output: &Path,
    doc: &Value,
    report: Option<&Value>,
    result: &mut Value,
) -> Result<()> {
    let root = project.canonicalize()?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let ancestor = parent
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(Path::new("."));
    ensure!(
        !ancestor.canonicalize()?.starts_with(&root),
        "choose an output outside the source project"
    );
    let sdk = result["previous_sdk"]
        .as_str()
        .context("unknown SDK. Review a clean generation alongside the existing project")?
        .to_owned();
    ensure!(
        sdk == "0.4.0" || sdk == "0.4.1" || sdk == env!("CARGO_PKG_VERSION"),
        "unsupported SDK version for staged update: {sdk}"
    );
    let mut skipped = vec![];
    emit::stage_dir(output, |dir| {
        ensure!(
            !dir.canonicalize()?.starts_with(&root),
            "output nested in source"
        );
        copy_tree(&root, dir, &mut skipped, &root)?;
        let save = |name: &str, text: &str| -> Result<()> {
            let mut file = fs::File::create(dir.join(name))?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            Ok(())
        };
        if sdk == "0.4.0" {
            let main = fs::read_to_string(dir.join("src/main.rs"))?;
            save("src/main.rs", &upgrade_main(main)?)?;
            let runtime = if doc["backend"] == "mcp" {
                "src/mcp/client.rs"
            } else {
                "src/backend.rs"
            };
            let source = fs::read_to_string(dir.join(runtime))?;
            let updated = capture_source(&source);
            ensure!(
                updated.contains("crate::capture_bytes()"),
                "customized capture logic in {runtime}, review manually"
            );
            save(runtime, &updated)?;
            save(
                "commands.json",
                &format!("{}\n", serde_json::to_string_pretty(doc)?),
            )?;
        }
        if let Some(report) = report {
            save("coverage.json", &serde_json::to_string_pretty(report)?)?;
        }
        Ok(())
    })?;
    result["skipped_paths"] = json!(skipped);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuse_conflicting_edits() {
        assert!(upgrade_main("fn main() { custom() }".to_owned()).is_err());
    }

    #[test]
    fn patch_capture_and_keep_adapter_logic() {
        let patched = capture_source(
            "custom(); stdout.take(16777217); if bytes.len() > 16777216 { return; }",
        );
        assert!(patched.starts_with("custom();"));
        assert_eq!(patched.matches("crate::capture_bytes()").count(), 2);
    }
}
