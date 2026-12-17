use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct SpecCase {
    name: String,
    args: Vec<String>,
    expected_code: i32,
    env_add: BTreeMap<String, String>,
    stdin_bytes: Option<Vec<u8>>,
    expected_stdout: String,
    expected_stderr: String,
    fixture_dir: Option<PathBuf>,
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let dest_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dest_path);
        } else {
            fs::copy(entry.path(), dest_path).unwrap();
        }
    }
}

fn load_case(toml_path: &Path) -> SpecCase {
    let name = toml_path
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let content = fs::read_to_string(toml_path).unwrap();

    let mut args: Vec<String> = Vec::new();
    let mut expected_code: i32 = 0;
    let mut env_add: BTreeMap<String, String> = BTreeMap::new();
    let mut in_env_add = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_env_add = line == "[env.add]";
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if in_env_add {
                let parsed: String = serde_json::from_str(val)
                    .unwrap_or_else(|e| panic!("invalid env value in {name} for {key}: {e}"));
                env_add.insert(key.to_string(), parsed);
            } else if key == "args" {
                args = serde_json::from_str(val)
                    .unwrap_or_else(|e| panic!("invalid args in {name}: {e}"));
            } else if key == "status.code" {
                expected_code = val
                    .parse()
                    .unwrap_or_else(|e| panic!("invalid status.code in {name}: {e}"));
            }
        }
    }

    let parent = toml_path.parent().unwrap();
    let stdin_path = parent.join(format!("{name}.stdin"));
    let stdout_path = parent.join(format!("{name}.stdout"));
    let stderr_path = parent.join(format!("{name}.stderr"));
    let in_dir = parent.join(format!("{name}.in"));

    SpecCase {
        name,
        args,
        expected_code,
        env_add,
        stdin_bytes: stdin_path.is_file().then(|| fs::read(&stdin_path).unwrap()),
        expected_stdout: fs::read_to_string(&stdout_path).unwrap_or_default(),
        expected_stderr: fs::read_to_string(&stderr_path).unwrap_or_default(),
        fixture_dir: in_dir.is_dir().then_some(in_dir),
    }
}

#[test]
fn all_spec_cases_pass_byte_for_byte() {
    let cases_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("spec/cases");
    let mut toml_files: Vec<PathBuf> = fs::read_dir(&cases_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("toml"))
        .collect();
    toml_files.sort();
    assert_eq!(
        toml_files.len(),
        32,
        "expected 32 spec cases in spec/cases/"
    );

    let bin = env!("CARGO_BIN_EXE_cli-craft");
    for toml_path in toml_files {
        let case = load_case(&toml_path);
        let sandbox = tempfile::tempdir().unwrap();
        if let Some(ref src) = case.fixture_dir {
            copy_dir_recursive(src, sandbox.path());
        }

        let mut cmd = Command::new(bin);
        cmd.args(&case.args)
            .current_dir(sandbox.path())
            .env("HOME", sandbox.path())
            .env("XDG_CONFIG_HOME", sandbox.path().join(".xdg_config"))
            .env("XDG_DATA_HOME", sandbox.path().join(".xdg_data"))
            .env("XDG_STATE_HOME", sandbox.path().join(".xdg_state"))
            .env("XDG_CACHE_HOME", sandbox.path().join(".xdg_cache"))
            .env("XDG_RUNTIME_DIR", sandbox.path().join(".xdg_runtime"))
            .env_remove("CLI_CRAFT_OUTPUT_FORMAT")
            .env_remove("OUTPUT_FORMAT")
            .env_remove("FORCE_COLOR")
            .env_remove("CLICOLOR_FORCE")
            .stdin(if case.stdin_bytes.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for (k, v) in &case.env_add {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().unwrap();
        if let Some(ref bytes) = case.stdin_bytes
            && let Some(mut stdin) = child.stdin.take()
        {
            stdin.write_all(bytes).unwrap();
        }
        let output = child.wait_with_output().unwrap();
        let actual_code = output.status.code().unwrap_or(-1);
        let actual_stdout = String::from_utf8_lossy(&output.stdout);
        let actual_stderr = String::from_utf8_lossy(&output.stderr);

        assert_eq!(
            actual_code, case.expected_code,
            "[{}] exit code mismatch\nstdout: {}\nstderr: {}",
            case.name, actual_stdout, actual_stderr
        );
        assert_eq!(
            actual_stdout, case.expected_stdout,
            "[{}] stdout mismatch",
            case.name
        );
        assert_eq!(
            actual_stderr, case.expected_stderr,
            "[{}] stderr mismatch",
            case.name
        );
    }
}

#[test]
fn lockfiles_contain_zero_cmake_or_aws_lc() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for rel in ["Cargo.lock", "templates/native/lock.in"] {
        let content = fs::read_to_string(root.join(rel)).unwrap();
        assert!(
            !content.contains(r#"name = "aws-lc-sys""#)
                && !content.contains(r#"name = "aws-lc-rs""#)
                && !content.contains(r#"name = "cmake""#),
            "{rel} unexpectedly depends on aws-lc or cmake"
        );
    }
}
