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
        "NOTICE",
    ] {
        assert!(files.join(f).is_file(), "missing generated file {f}");
    }
    let license_text = fs::read_to_string(files.join("LICENSE")).unwrap();
    assert!(license_text.contains("[name of copyright owner]"));
    assert!(!license_text.contains("Federico Clavero"));
    let notice_text = fs::read_to_string(files.join("NOTICE")).unwrap();
    assert!(notice_text.contains("Cli-craft"));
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
    fs::write(dir.join("input.json"),r##"{"openapi":"3.0.0","paths":{"/a":{"get":{"parameters":[{"$ref":"https://example.com/other.json#/bad"}]}}}}"##).unwrap();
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

#[cfg(unix)]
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

#[test]
fn tolerant_openapi_records_unsupported_operations_as_gaps_and_preserves_descriptions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let spec = json!({
        "openapi": "3.1.0",
        "info": { "title": "Mixed API", "version": "1.0.0" },
        "servers": [{
            "url": "https://{env}.example.com/v1",
            "variables": { "env": { "default": "api" } }
        }],
        "paths": {
            "/items": {
                "get": {
                    "operationId": "listItems",
                    "summary": "List catalog items",
                    "parameters": [{
                        "name": "limit",
                        "in": "query",
                        "description": "Maximum rows to return",
                        "schema": { "type": "integer", "default": 25 }
                    }],
                    "responses": { "200": { "description": "ok" } }
                }
            },
            "/upload": {
                "post": {
                    "operationId": "uploadFile",
                    "requestBody": {
                        "required": true,
                        "content": { "multipart/form-data": { "schema": { "type": "object" } } }
                    },
                    "responses": { "200": { "description": "ok" } }
                }
            },
            "/session": {
                "get": {
                    "operationId": "getSession",
                    "parameters": [{
                        "name": "sid",
                        "in": "cookie",
                        "schema": { "type": "string" }
                    }],
                    "responses": { "200": { "description": "ok" } }
                }
            },
            "/matrix/{id}": {
                "get": {
                    "parameters": [{ "name": "id", "in": "path", "required": true, "style": "matrix",
                                     "schema": { "type": "string" } }]
                }
            },
            "/digest": { "get": { "security": [{ "digest": [] }] } }
        },
        "components": { "securitySchemes": { "digest": { "type": "http", "scheme": "digest" } } }
    });
    fs::write(dir.join("mixed.json"), spec.to_string()).unwrap();
    let res = run(
        dir,
        &["generate", "--openapi", "mixed.json", "--name", "mixed"],
        true,
    );
    assert_eq!(res["command_count"], 3);
    assert_eq!(res["gaps"], 2);

    let proj = dir.join("cli-projects/mixed");
    let catalog: Value =
        serde_json::from_slice(&fs::read(proj.join("commands.json")).unwrap()).unwrap();
    assert_eq!(catalog["commands"][0]["base"], "https://api.example.com/v1");
    assert_eq!(
        catalog["commands"][0]["input_schema"]["properties"]["limit"]["description"],
        "Maximum rows to return"
    );
    assert_eq!(
        catalog["commands"][0]["input_schema"]["properties"]["limit"]["default"],
        25
    );
    let coverage: Value =
        serde_json::from_slice(&fs::read(proj.join("coverage.json")).unwrap()).unwrap();
    let gaps: Vec<_> = coverage["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["status"] == "gap")
        .collect();
    assert_eq!(gaps.len(), 2);
    assert!(
        gaps.iter()
            .all(|g| g["reason"].as_str().is_some_and(|s| !s.is_empty()))
    );
}

#[test]
fn app_validates_verify_output_magic_formats() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let bad = json!({
        "binary": "echo",
        "commands": {
            "export": {
                "argv": ["ok"],
                "params": { "out": { "type": "path", "required": true } },
                "verify_output": { "param": "out", "expected_magic": "nonexistent_fmt" }
            }
        }
    });
    fs::write(dir.join("bad.json"), bad.to_string()).unwrap();
    run(
        dir,
        &["generate", "--app", "bad.json", "--name", "bad-magic"],
        false,
    );

    let good = json!({
        "binary": "echo",
        "commands": {
            "export": {
                "argv": ["ok"],
                "params": { "out": { "type": "path", "required": true } },
                "verify_output": { "param": "out", "expected_magic": "blend" }
            }
        }
    });
    fs::write(dir.join("good.json"), good.to_string()).unwrap();
    run(
        dir,
        &["generate", "--app", "good.json", "--name", "good-magic"],
        true,
    );
}

#[test]
fn research_infers_nested_body_properties() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(
        dir.join("obs.json"),
        json!([
            {
                "method": "POST",
                "path": "/pets",
                "body": { "name": "Sol", "age": 3, "tags": ["friendly"] },
                "status": 201,
                "response": { "id": 1 }
            }
        ])
        .to_string(),
    )
    .unwrap();
    run(
        dir,
        &[
            "research",
            "https://example.com",
            "--observations",
            "obs.json",
            "--output",
            "study",
        ],
        true,
    );
    let draft: Value =
        serde_json::from_slice(&fs::read(dir.join("study/openapi.json")).unwrap()).unwrap();
    let schema =
        &draft["paths"]["/pets"]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["properties"]["name"]["type"], "string");
    assert_eq!(schema["properties"]["age"]["type"], "integer");
    assert_eq!(schema["properties"]["tags"]["type"], "array");
    assert_eq!(schema["properties"]["tags"]["items"]["type"], "string");
}

#[test]
fn zero_compiler_pack_single_and_sidecar_work_without_cargo_on_path() {
    let runtime = env!("CARGO_BIN_EXE_cli-craft-runtime");
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(
        dir.join("spec.json"),
        include_str!("../examples/petstore.json"),
    )
    .unwrap();

    // Run `generate --build-mode pack --install` with empty PATH (zero cargo/rustc/cc/git/node/python)
    let out = Command::new(env!("CARGO_BIN_EXE_cli-craft"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", "")
        .env("CLI_CRAFT_RUNTIME_BIN", runtime)
        .args([
            "generate",
            "--openapi",
            "spec.json",
            "--name",
            "packed-pets",
            "--bin-dir",
            dir.join("bin").to_str().unwrap(),
            "--build-mode",
            "pack",
            "--install",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "pack failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let res: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(res["build_mode"], "pack");
    assert_eq!(res["zero_install"], true);
    assert_eq!(res["offline_checks"], true);

    let installed = dir
        .join("bin")
        .join(format!("packed-pets{}", std::env::consts::EXE_SUFFIX));
    assert!(installed.is_file());
    let dry = Command::new(&installed)
        .env("HOME", dir)
        .env("PATH", "")
        .args(["pets", "list", "--limit", "3", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "packed binary failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let plan: Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["params"]["limit"], 3);

    // Sidecar bundle keeps runtime binary unmodified and loads sibling .clicraft.json
    let out2 = Command::new(env!("CARGO_BIN_EXE_cli-craft"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", "")
        .env("CLI_CRAFT_RUNTIME_BIN", runtime)
        .args([
            "generate",
            "--openapi",
            "spec.json",
            "--name",
            "sidecar-pets",
            "--bin-dir",
            dir.join("bin").to_str().unwrap(),
            "--build-mode",
            "pack",
            "--bundle",
            "sidecar",
            "--install",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "sidecar pack failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let sidecar_bin = dir
        .join("bin")
        .join(format!("sidecar-pets{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(fs::read(&sidecar_bin).unwrap(), fs::read(runtime).unwrap());
    assert!(dir.join("bin/sidecar-pets.clicraft.json").is_file());
    let schema_out = Command::new(&sidecar_bin)
        .env("PATH", "")
        .arg("schema")
        .output()
        .unwrap();
    assert!(schema_out.status.success());
    let schema_list: Value = serde_json::from_slice(&schema_out.stdout).unwrap();
    assert_eq!(schema_list.as_array().unwrap().len(), 3);
}

#[test]
fn research_imports_rea_evidence_combined_with_api_observations() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    fs::write(
        dir.join("rea-capture.json"),
        json!({
            "evidence_id": "ev-rea-001",
            "normalized_result": {
                "artifact_format": "javascript-bundle",
                "graph": {
                    "nodes": [{
                        "observations": [
                            {
                                "properties": {
                                    "module_path": "src/api.js",
                                    "exported_name": "fetchOrders",
                                    "callable_id": "c1"
                                }
                            },
                            {
                                "properties": {
                                    "method": "post",
                                    "endpoint": "/v2/orders"
                                }
                            }
                        ]
                    }]
                },
                "endpoints": [{"method": "GET", "path": "/v2/health"}],
                "limitations": ["dynamic eval skipped"]
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("obs.json"),
        json!([
            {"method": "GET", "path": "/v2/health", "status": 200, "response": {"ok": true}}
        ])
        .to_string(),
    )
    .unwrap();

    let res = run(
        dir,
        &[
            "research",
            "https://api.example.com",
            "--observations",
            "obs.json",
            "--rea-evidence",
            "rea-capture.json",
            "--output",
            "combined",
        ],
        true,
    );
    assert_eq!(res["rea_repo"], "https://github.com/morluto/rea");
    assert!(res["candidates"].as_u64().unwrap() >= 3);

    let inv: Value =
        serde_json::from_slice(&fs::read(dir.join("combined/inventory.json")).unwrap()).unwrap();
    let ids: Vec<&str> = inv
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(ids.contains(&"GET /v2/health"));
    assert!(ids.contains(&"src/api.js#fetchOrders"));
    assert!(ids.contains(&"POST /v2/orders"));

    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("combined/research.json")).unwrap()).unwrap();
    assert_eq!(report["rea"]["source"], "imported_evidence");
    assert_eq!(
        report["rea"]["summary"]["limitations"][0],
        "dynamic eval skipped"
    );
}

#[test]
fn missing_rea_returns_actionable_global_and_local_install_options() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("sample.bin"), b"MZdummy").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_cli-craft"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", "")
        .env("CLI_CRAFT_TOOLS_DIR", dir.join("empty-tools"))
        .env_remove("CLI_CRAFT_REA_BIN")
        .args([
            "research",
            "sample.bin",
            "--rea",
            "artifact",
            "--output",
            "study",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(6));
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["error"]["code"], "REA_NOT_FOUND");
    assert_eq!(
        err["error"]["details"]["install_options"]["reference_url"],
        "https://github.com/morluto/rea"
    );
    assert!(err["error"]["details"]["install_options"]["global"].is_string());
    assert!(err["error"]["details"]["install_options"]["local_or_temp"].is_string());
}

#[cfg(unix)]
#[test]
fn native_os_sh_script_adapter_packs_and_runs_zero_install() {
    let runtime = env!("CARGO_BIN_EXE_cli-craft-runtime");
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    fs::write(
        dir.join("sh-app.json"),
        json!({
            "binary": "sh",
            "commands": {
                "ping": {
                    "summary": "Echo command via built-in sh",
                    "argv": ["ping"],
                    "params": {
                        "msg": {"type": "string", "required": true}
                    }
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("ping.sh"),
        "body=$(cat)\nprintf '{\"cmd\":\"%s\",\"input\":%s}\\n' \"$1\" \"$body\"\n",
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_cli-craft"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", "/usr/bin:/bin")
        .env("CLI_CRAFT_RUNTIME_BIN", runtime)
        .args([
            "generate",
            "--app",
            "sh-app.json",
            "--script",
            "ping.sh",
            "--name",
            "native-sh-cli",
            "--bin-dir",
            dir.join("bin").to_str().unwrap(),
            "--build-mode",
            "pack",
            "--install",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "sh adapter pack failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let bin = dir.join("bin/native-sh-cli");
    let call = Command::new(&bin)
        .env("PATH", "/usr/bin:/bin")
        .args(["ping", "--msg", "hola"])
        .output()
        .unwrap();
    assert!(
        call.status.success(),
        "sh adapter call failed: {}",
        String::from_utf8_lossy(&call.stderr)
    );
    let parsed: Value = serde_json::from_slice(&call.stdout).unwrap();
    assert_eq!(parsed["cmd"], "ping");
    assert_eq!(parsed["input"]["msg"], "hola");
}
