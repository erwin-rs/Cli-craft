#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)]
//! Precompiled native runtime for zero-compiler standalone CLIs created by Cli-craft.
//!
//! When packed via `cli-craft generate --install` (default `--build-mode pack`),
//! this executable reads its `CLICRAFT_PACK_V1` trailer (or sibling `<name>.clicraft.json`)
//! and runs the generated CLI with zero external compiler or Cli-craft runtime dependency.

use cli_craft::generate::pack::{PackedBundle, load_bundle_for_exe};
use cli_craft::mcp;
use serde::Serialize;
use std::fmt;
use std::sync::OnceLock;

static BUNDLE: OnceLock<PackedBundle> = OnceLock::new();

#[derive(Clone, Copy)]
struct RuntimeName;

impl fmt::Display for RuntimeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            BUNDLE
                .get()
                .map_or("cli-craft-runtime", |b| b.name.as_str()),
        )
    }
}

impl Serialize for RuntimeName {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(
            BUNDLE
                .get()
                .map_or("cli-craft-runtime", |b| b.name.as_str()),
        )
    }
}

fn bundle() -> &'static PackedBundle {
    BUNDLE.get().expect("packed CLI bundle initialized")
}

mod backend {
    use super::*;

    mod http {
        use super::super::*;
        include!("../templates/native/http.rs");
    }

    mod mcp_backend {
        use super::super::*;
        include!("../templates/native/mcp.rs");
    }

    mod process {
        use super::super::*;
        fn adapter_source() -> &'static str {
            crate::bundle().adapter.as_str()
        }
        include!("../templates/native/process.rs");
        include!("core/tree.rs");
    }

    pub(super) fn plan(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
        match string(&data["backend"]) {
            "openapi" => http::plan(data, op, params, opts),
            "mcp" => mcp_backend::plan(data, op, params, opts),
            _ => process::plan(data, op, params, opts),
        }
    }

    pub(super) fn run(data: &Value, op: &Value, params: &Value, opts: &Options) -> Result<Value> {
        match string(&data["backend"]) {
            "openapi" => http::run(data, op, params, opts),
            "mcp" => mcp_backend::run(data, op, params, opts),
            "app" | "cli" | "blender" | "script" => process::run(data, op, params, opts),
            other => Err(failure_code(
                "UNSUPPORTED_BACKEND",
                &format!("unsupported runtime backend '{other}'"),
            )),
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/runtime_engine.rs"));

fn main() {
    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "{}",
                json!({
                    "ok": false,
                    "error": {
                        "type": "urn:cli-craft-runtime:error:operational",
                        "code": "RUNTIME_EXE_UNAVAILABLE",
                        "category": "operational",
                        "message": format!("failed to locate running executable: {e}"),
                        "retryable": false,
                        "retry_after_ms": null,
                        "recovery_hint": "Invoke the executable via a valid filesystem path.",
                        "next_actions": []
                    }
                })
            );
            std::process::exit(1);
        }
    };

    match load_bundle_for_exe(&exe) {
        Ok(Some(loaded)) => {
            let _ = BUNDLE.set(loaded);
            let mut args = env::args().skip(1);
            if args.next().as_deref() == Some("--mcp-daemon-serve")
                && let Some(name) = args.next()
            {
                let served =
                    mcp::sessions::serve(&bundle().catalog["profile"], &bundle().name, &name);
                std::process::exit(i32::from(served.is_err()));
            }
            run_packed_cli();
        }
        Ok(None) => {
            let info = json!({
                "name": "cli-craft-runtime",
                "version": env!("CARGO_PKG_VERSION"),
                "bundle_format": "cli-craft-bundle/v1",
                "backends": ["openapi", "mcp", "app", "cli", "blender", "script"],
                "status": "unpacked",
                "usage": "Place alongside cli-craft so `cli-craft generate --install` can pack standalone native CLIs without Rust or a C compiler."
            });
            println!("{info}");
        }
        Err(err) => {
            eprintln!(
                "{}",
                json!({
                    "ok": false,
                    "error": {
                        "type": "urn:cli-craft-runtime:error:operational",
                        "code": "PACKED_BUNDLE_INVALID",
                        "category": "operational",
                        "message": format!("failed to load packed CLI bundle: {err}"),
                        "retryable": false,
                        "retry_after_ms": null,
                        "recovery_hint": "Regenerate the standalone CLI with `cli-craft generate --install`.",
                        "next_actions": []
                    }
                })
            );
            std::process::exit(1);
        }
    }
}
