use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=templates/native/main.rs");
    println!("cargo:rerun-if-changed=templates/native/http.rs");
    println!("cargo:rerun-if-changed=templates/native/mcp.rs");
    println!("cargo:rerun-if-changed=templates/native/process.rs");
    println!("cargo:rerun-if-changed=src/core/tree.rs");

    let template = fs::read_to_string("templates/native/main.rs")
        .expect("read templates/native/main.rs for cli-craft-runtime")
        .replace("\r\n", "\n");

    let body = template
        .split("#[cfg(test)]")
        .next()
        .expect("split template before unit tests");

    let adapted = body
        .replacen("#![forbid(unsafe_code)]\n", "", 1)
        .replacen("mod backend;\nmod secrets;\n", "use cli_craft::core::secrets;\n", 1)
        .replacen(
            "const NAME: &str = env!(\"CARGO_PKG_NAME\");",
            "const NAME: RuntimeName = RuntimeName;",
            1,
        )
        .replacen(
            "fn catalog() -> Result<Value> {\n    serde_json::from_str(include_str!(\"../commands.json\"))\n        .map_err(|_| failure(\"invalid embedded catalog\"))\n}",
            "fn catalog() -> Result<Value> {\n    Ok(bundle().catalog.clone())\n}",
            1,
        )
        .replacen(
            "\"version\": env!(\"CARGO_PKG_VERSION\"),",
            "\"version\": bundle().version.as_str(),",
            1,
        )
        .replacen("fn main() {", "fn run_packed_cli() {", 1);

    assert!(
        adapted.contains("const NAME: RuntimeName = RuntimeName;"),
        "build.rs failed to adapt NAME in templates/native/main.rs"
    );
    assert!(
        adapted.contains("Ok(bundle().catalog.clone())"),
        "build.rs failed to adapt catalog() in templates/native/main.rs"
    );
    assert!(
        adapted.contains("\"version\": bundle().version.as_str(),"),
        "build.rs failed to adapt the version in templates/native/main.rs"
    );

    assert!(
        adapted.contains("use cli_craft::core::secrets;"),
        "build.rs failed to adapt the modules of templates/native/main.rs"
    );
    assert!(
        adapted.contains("fn run_packed_cli() {"),
        "build.rs failed to adapt fn main() in templates/native/main.rs"
    );

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("runtime_engine.rs"), adapted)
        .expect("write generated runtime_engine.rs");
}
