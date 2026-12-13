use serde_json::{Value, json};
use std::{fs, process::Command};

fn run(dir: &std::path::Path, args: &[&str], ok: bool) -> Value {
    let r = Command::new(env!("CARGO_BIN_EXE_cli-craft"))
        .current_dir(dir)
        .env("HOME", dir)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(
        r.status.success(),
        ok,
        "{}",
        String::from_utf8_lossy(&r.stderr)
    );
    serde_json::from_slice(if ok { &r.stdout } else { &r.stderr }).unwrap()
}
#[test]
fn generation_is_atomic_and_non_overwriting() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(
        dir.join("spec.json"),
        include_str!("../examples/petstore.json"),
    )
    .unwrap();
    let args = ["generate", "--openapi", "spec.json", "--name", "pets"];
    let result = run(dir, &args, true);
    assert_eq!(result["command_count"], 3);
    let files = dir.join("cli-projects/pets");
    for f in [
        "src/main.rs",
        "src/backend.rs",
        "Cargo.toml",
        "Cargo.lock",
        "SKILL.md",
        "coverage.json",
        "TEST.md",
        "LICENSE",
    ] {
        assert!(files.join(f).is_file());
    }
    assert!(
        !fs::read_to_string(files.join("Cargo.toml"))
            .unwrap()
            .contains("cli-craft")
    );
    let commands: Value =
        serde_json::from_slice(&fs::read(files.join("commands.json")).unwrap()).unwrap();
    assert_eq!(
        commands["commands"][0]["input_schema"]["properties"]["limit"]["type"],
        "integer"
    );
    assert_eq!(
        commands["commands"][1]["input_schema"]["properties"]["body"]["properties"]["name"]["type"],
        "string"
    );
    fs::write(files.join("README.md"), "custom").unwrap();
    run(dir, &args, false);
    assert_eq!(
        fs::read_to_string(files.join("README.md")).unwrap(),
        "custom"
    );
}
#[test]
fn dry_run_does_not_probe_or_create() {
    let temp = tempfile::tempdir().unwrap();
    for kind in ["--cli", "--mcp", "--app", "--openapi"] {
        let r = run(
            temp.path(),
            &["generate", kind, "nonexistent", "--install", "--dry-run"],
            true,
        );
        assert_eq!(r["dry_run"], true);
    }
    run(
        temp.path(),
        &[
            "research",
            "absent",
            "--rea",
            "desktop",
            "--output",
            "report",
            "--dry-run",
        ],
        true,
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}
#[test]
fn rejects_ambiguous_or_unsafe_input() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    run(
        dir,
        &["generate", "--cli", "wc", "--openapi", "test.json"],
        false,
    );
    run(
        dir,
        &["generate", "--cli", "wc", "--name", "../escape"],
        false,
    );
    fs::write(
        dir.join("input.json"),
        r#"{"command":"missing","args":[],"env":{"SECRET":"sensitive"}}"#,
    )
    .unwrap();
    let err = run(dir, &["generate", "--mcp", "input.json"], false);
    assert!(!err.to_string().contains("sensitive"));
    fs::write(dir.join("input.json"),r##"{"openapi":"3.0.0","paths":{"/a":{"get":{"parameters":[{"$ref":"#/bad"}]}}},"bad":{"name":"x","in":"query","schema":{"$ref":"#/bad"}}}"##).unwrap();
    run(dir, &["generate", "--openapi", "input.json"], false);
    assert!(!dir.join("cli-projects/input-cli").exists());
}
#[test]
fn observations_win_over_conflicting_documentation() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("observations.json"),json!([
        {"method":"GET","path":"/a","status":200,"query":{"n":1},"response":{"x":"never-store-this-value"}},
        {"method":"GET","path":"/a","status":200,"response":{"x":null}},
        {"method":"GET","path":"/b","status":403,"response":{"error":"permission denied"}}
    ]).to_string()).unwrap();
    fs::write(dir.path().join("api.yaml"),"openapi: 3.1.0\npaths:\n  /a:\n    get:\n      responses:\n        '200':\n          content:\n            application/json:\n              schema:\n                type: object\n                properties:\n                  x: {type: integer}\n  /c:\n    post: {}\n").unwrap();
    let r = run(
        dir.path(),
        &[
            "research",
            "https://example.com",
            "--observations",
            "observations.json",
            "--docs",
            "api.yaml",
            "--output",
            "study",
        ],
        true,
    );
    assert_eq!(r["candidates"], 3);
    let report = fs::read_to_string(dir.path().join("study/research.json")).unwrap();
    assert!(report.contains("type_mismatch") && !report.contains("never-store-this-value"));
    let res = run(
        dir.path(),
        &["generate", "study", "--inventory", "study/inventory.json"],
        true,
    );
    assert_eq!(res["command_count"], 1);
    assert_eq!(res["gaps"], 2);
}
#[test]
fn manifest_and_help_discovery() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(
        dir.join("cli-craft.json"),
        include_str!("../examples/words.json"),
    )
    .unwrap();
    run(dir, &["generate", ".", "--name", "words"], true);
    fs::write(
        dir.join("cli-craft.json"),
        r#"{"binary":"wc","shell":true,"commands":{}}"#,
    )
    .unwrap();
    run(dir, &["generate", ".", "--name", "bad"], false);
    let r = run(dir, &["generate", "--cli", "git"], true);
    assert!(r["command_count"].as_u64().unwrap() > 2);
}

#[test]
fn app_converts_legacy_scalar_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let app = json!({"binary":"echo","commands":{"render":{"argv":["--size={size}","--color={color}"],"params":{"size":{"type":"integer","default":"1200"},"color":{"type":"boolean","default":"false"}}}}});
    fs::write(dir.join("app.json"), app.to_string()).unwrap();
    run(
        dir,
        &["generate", "--app", "app.json", "--name", "render-cli"],
        true,
    );
    let catalog: Value = serde_json::from_slice(
        &fs::read(dir.join("cli-projects/render-cli/commands.json")).unwrap(),
    )
    .unwrap();
    let cmd = &catalog["commands"][0];
    assert_eq!(cmd["defaults"], json!({"size":1200,"color":false}));
    assert_eq!(cmd["input_schema"]["properties"]["color"]["default"], false);
}

#[test]
fn discovers_stderr_help_and_bare_subcommands() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let binary = t.path().join("sample");
    fs::write(&binary,"#!/bin/sh\nprintf 'CORE COMMANDS\\n  issue:  Work with issues\\n  build\\n  help\\nFLAGS\\n  --json\\n' >&2\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let out = run(
        t.path(),
        &[
            "generate",
            "--cli",
            binary.to_str().unwrap(),
            "--name",
            "test-client",
        ],
        true,
    );
    assert_eq!(out["command_count"], 4);
}
