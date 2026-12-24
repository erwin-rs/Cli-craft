//! Refresh a generated project. The engine is replaced only while it is byte-identical to
//! what some Cli-craft release wrote. Edited engines are preserved and reported.
use super::*;
use sha2::{Digest, Sha256};

/// Files that belong to the generator. Adapters, contracts and guides belong to the user.
const ENGINE: &[&str] = &[
    "src/main.rs",
    "src/backend.rs",
    "src/secrets.rs",
    "src/core/error.rs",
    "src/mcp/client.rs",
    "src/mcp/mod.rs",
];

/// Engines written by 0.4.0, 0.4.1 and 0.5.0, which did not record their own fingerprints.
const RELEASED: &[&str] = &[
    "d3f16e2cf4ed490732f32d2427427836", // src/backend.rs
    "31170e0c84ed4028a7ee2be58ba4dc4b", // src/backend.rs
    "54b1e036042f5c54a58d983bc7e62c4d", // src/backend.rs
    "998b4b8942b52bd6bae02c361a83f287", // src/backend.rs
    "2041a3758bf0b45bd138864a1e500893", // src/backend.rs
    "551495a09b84fabf279093f4ca5dca19", // src/backend.rs
    "247e7682a96cf5d28c7753c4a5081c1a", // src/backend.rs
    "ffc7f987fc757e743bffa1463a2acf65", // src/backend.rs
    "8f07e51ccb6f3bdd287f06021e2ea606", // src/backend.rs
    "ca2cbc2327eaf2ac6c3c9182d5692702", // src/backend.rs
    "2c722e35c35db10e3bc3c5effbc97b1c", // src/backend.rs
    "4b27adc76b878cd4cc608b97dd6497c0", // src/backend.rs
    "d31a1a8d20e35837dbb45a21d607b80e", // src/core/error.rs
    "62ff4b708a5961fd169b610b4f6c636e", // src/main.rs
    "1865c5999681653f758914e4c58ea5ab", // src/main.rs
    "53f6caf251e7f843861f84b6936cd6a7", // src/main.rs
    "578872efb5a3f96faf169b8e2f304119", // src/main.rs
    "0d70831a1d06b49f0aa934d94a0d6d84", // src/mcp/client.rs
    "cf36ed0a25e8cb3f76b37a5fa1a250c6", // src/mcp/client.rs
    "ae3897ffe81566bdfb3ad34b8f7bbf36", // src/mcp/mod.rs
];

fn fingerprint(text: &str, name: &str) -> String {
    let neutral = text
        .replace("\r\n", "\n")
        .replace(&format!(r#""name": "{name}""#), r#""name": "@""#)
        .replace(&format!("urn:{name}:error:"), "urn:@:error:")
        .replace(&format!("{name} "), "@ ");
    format!("{:x}", Sha256::digest(neutral))[..32].to_owned()
}

/// Recorded in commands.json, so a later release can recognize an unmodified engine.
pub(super) fn engine_record(files: &[(String, String)], name: &str) -> Value {
    let mut out = json!({});
    for (path, text) in files {
        if ENGINE.contains(&path.as_str()) {
            out[path] = json!(fingerprint(text, name));
        }
    }
    out
}

/// Guides that a user may rewrite. Their fingerprints tell an edited one from a generated one.
const GUIDES: &[&str] = &["SKILL.md", "README.md", "TEST.md"];

pub(super) fn guide_record(files: &[(String, String)]) -> Value {
    let mut out = json!({});
    for (path, text) in files {
        if GUIDES.contains(&path.as_str()) {
            out[path] = json!(fingerprint(text, ""));
        }
    }
    out
}

/// After a rebuild, bring back what the generator does not own: extra files, edited guides
/// and the version of the client. Everything else stays in the backup.
pub(super) fn carry_over(old: &Path, new: &Path) -> Result<Vec<String>> {
    let previous = document(&old.join("commands.json")).unwrap_or(Value::Null);
    let mut kept = vec![];
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let (from, to) = (entry.path(), new.join(&name));

        // Without a record, nobody can tell whether the user wrote it. Losing it is worse.
        let edited = GUIDES.contains(&name.as_str())
            && previous["guides"][&name].as_str().is_none_or(|sha| {
                fs::read_to_string(&from).is_ok_and(|text| fingerprint(&text, "") != sha)
            });
        if name == "target" || name == ".git" || (to.exists() && !edited) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            fs::create_dir(&to)?;
            copy_tree(&from, &to, &mut vec![], &from)?;
        } else if entry.file_type()?.is_file() {
            fs::copy(&from, &to)?;
        } else {
            continue;
        }
        kept.push(name);
    }
    if let Some(version) = package_version(old).filter(|v| v != "0.1.0") {
        for file in ["Cargo.toml", "Cargo.lock"] {
            let path = new.join(file);
            let text = with_version(&fs::read_to_string(&path)?, file, &version);
            fs::write(path, text)?;
        }
    }
    kept.sort();
    Ok(kept)
}

pub(super) fn predates_guide_records(project: &Path) -> bool {
    document(&project.join("commands.json")).is_ok_and(|doc| doc["guides"].is_null())
}

/// The generated package is the only one in these files without a registry source.
fn with_version(text: &str, file: &str, version: &str) -> String {
    let new = format!("version = \"{version}\"");
    if file == "Cargo.toml" {
        return text.replacen("version = \"0.1.0\"", &new, 1);
    }

    let text = text.replace("\r\n", "\n");
    let mut blocks: Vec<String> = text.split("\n\n").map(str::to_owned).collect();
    for block in &mut blocks {
        if block.contains("[[package]]") && !block.contains("source = ") {
            *block = block.replacen("version = \"0.1.0\"", &new, 1);
        }
    }
    blocks.join("\n\n")
}

fn customized(project: &Path, doc: &Value, name: &str) -> Vec<String> {
    let mut changed = vec![];
    for path in ENGINE {
        let recorded = doc["engine"][*path].as_str();
        let Ok(text) = fs::read_to_string(project.join(path)) else {
            if recorded.is_some() || *path == "src/main.rs" || *path == "src/backend.rs" {
                changed.push((*path).to_owned());
            }
            continue;
        };
        let actual = fingerprint(&text, name);
        let pristine = match recorded {
            Some(expected) => expected == actual,
            None => RELEASED.contains(&actual.as_str()),
        };
        if !pristine {
            changed.push((*path).to_owned());
        }
    }
    changed
}

pub(super) fn package_version(project: &Path) -> Option<String> {
    let manifest = fs::read_to_string(project.join("Cargo.toml")).ok()?;
    manifest.lines().find_map(|line| {
        let value = line
            .strip_prefix("version")?
            .trim_start()
            .strip_prefix('=')?;
        Some(value.trim().trim_matches('"').to_owned())
    })
}

pub(super) fn copy_tree(
    from: &Path,
    to: &Path,
    skipped: &mut Vec<String>,
    root: &Path,
) -> Result<()> {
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
            // Windows only flushes a handle that can write. A read-only file has no such handle.
            if let Ok(file) = fs::OpenOptions::new().write(true).open(&dest) {
                file.sync_all()?;
            }
        }
    }
    Ok(())
}

/// What the refreshed project contains.
pub(super) struct Staged {
    pub(super) customized: bool,
}

pub(super) fn stage(
    project: &Path,
    output: &Path,
    doc: &mut Value,
    report: Option<&Value>,
    result: &mut Value,
) -> Result<Staged> {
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
    let name = doc["name"]
        .as_str()
        .context("missing project name")?
        .to_owned();
    let changed = customized(&root, doc, &name);
    let current = env!("CARGO_PKG_VERSION");
    let sdk = result["previous_sdk"]
        .as_str()
        .unwrap_or("unknown")
        .to_owned();
    let mut fresh = vec![];
    if !changed.is_empty() {
        doc["generator_version"] = json!(sdk);
    } else {
        doc["generator_version"] = json!(current);
        let script = root.join("src/adapter.txt");
        let script = script
            .is_file()
            .then(|| fs::read_to_string(&script))
            .transpose()?;
        fresh = emit::files(&name, doc, script, &json!({}))?;
        doc["engine"] = engine_record(&fresh, &name);
        fresh.retain(|(path, _)| {
            ENGINE.contains(&path.as_str()) || matches!(path.as_str(), "Cargo.toml" | "Cargo.lock")
        });
        let version = package_version(&root).unwrap_or_else(|| "0.1.0".into());
        for (path, text) in &mut fresh {
            if path == "Cargo.toml" || path == "Cargo.lock" {
                *text = with_version(text, path, &version);
            }
        }
    }
    // A manifest with extra dependencies or settings is an edit too. Keep it as it is.
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    let section = |text: &str| {
        text.split_once("[dependencies]")
            .map(|(_, rest)| rest.trim().to_owned())
    };
    if let Some((_, new)) = fresh.iter().find(|(path, _)| path == "Cargo.toml")
        && section(new) != section(&manifest)
    {
        fresh.retain(|(path, _)| path != "Cargo.toml" && path != "Cargo.lock");
        result["manifest"] = json!("kept_customized");
    }
    let mut skipped = vec![];
    emit::stage_dir(output, |dir| {
        ensure!(
            !dir.canonicalize()?.starts_with(&root),
            "output nested in source"
        );
        copy_tree(&root, dir, &mut skipped, &root)?;
        let save = |name: &str, text: &str| -> Result<()> {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().context("invalid path")?)?;
            let mut file = fs::File::create(path)?;
            std::io::Write::write_all(&mut file, text.as_bytes())?;
            file.sync_all()?;
            Ok(())
        };
        for (path, text) in &fresh {
            save(path, text)?;
        }
        let contract = format!("{}\n", serde_json::to_string_pretty(doc)?);
        if fs::read_to_string(dir.join("commands.json"))
            .ok()
            .as_deref()
            != Some(&contract)
        {
            save("commands.json", &contract)?;
        }
        if let Some(report) = report {
            save("coverage.json", &serde_json::to_string_pretty(report)?)?;
        }
        Ok(())
    })?;
    result["skipped_paths"] = json!(skipped);
    result["engine"] = json!(if !changed.is_empty() {
        "kept_customized"
    } else if sdk == current {
        "current"
    } else {
        "refreshed"
    });
    if !changed.is_empty() {
        result["customized_files"] = json!(changed);
    }
    Ok(Staged {
        customized: !changed.is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_untouched_engines() {
        let dir = tempfile::tempdir().unwrap();
        let doc = json!({"backend": "app", "name": "demo", "binary": "wc", "commands": []});
        let files = emit::files("demo", &doc, None, &json!({})).unwrap();
        let mut recorded = doc.clone();
        recorded["engine"] = engine_record(&files, "demo");
        for (path, text) in &files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        assert!(customized(dir.path(), &recorded, "demo").is_empty());
        // Without a record, an engine that no release wrote counts as edited.
        assert_eq!(customized(dir.path(), &doc, "demo").len(), 3);
        fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        assert_eq!(customized(dir.path(), &recorded, "demo"), ["src/main.rs"]);
    }
}
