//! Zero-compiler native CLI packing (`CLICRAFT_PACK_V1`) and sidecar bundle I/O.
//!
//! A packed standalone executable is a byte-for-byte copy of the precompiled
//! `cli-craft-runtime` binary followed by an integrity-checked trailer:
//! `[payload_json (N bytes)][u64_le N (8 bytes)][sha256(payload) (32 bytes)][b"CLICRAFT_PACK_V1" (16 bytes)]`.
//!
//! Alternatively, `--bundle sidecar` keeps the runtime binary completely untouched
//! and places `<name>.clicraft.json` beside it.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const PACK_MAGIC: &[u8; 16] = b"CLICRAFT_PACK_V1";
pub const BUNDLE_FORMAT: &str = "cli-craft-bundle/v1";
pub const FOOTER_LEN: usize = 8 + 32 + 16;
pub const MAX_BUNDLE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedBundle {
    pub format: String,
    pub name: String,
    pub version: String,
    pub catalog: Value,
    #[serde(default)]
    pub adapter: String,
}

impl PackedBundle {
    #[must_use]
    pub fn new(name: impl Into<String>, catalog: Value, adapter: Option<String>) -> Self {
        Self {
            format: BUNDLE_FORMAT.to_string(),
            name: name.into(),
            version: "0.1.0".to_string(),
            catalog,
            adapter: adapter.unwrap_or_default(),
        }
    }

    #[must_use]
    pub fn with_version(mut self, version: Option<String>) -> Self {
        if let Some(version) = version {
            self.version = version;
        }
        self
    }
}

/// Write a single self-contained native executable by copying `runtime_bin` and
/// appending a SHA-256 verified `CLICRAFT_PACK_V1` trailer.
pub fn write_single_binary(runtime_bin: &Path, dest: &Path, bundle: &PackedBundle) -> Result<()> {
    let parent = dest.parent().context("missing destination directory")?;
    fs::create_dir_all(parent)?;

    let payload = serde_json::to_vec(bundle).context("serialize packed CLI bundle")?;
    ensure!(
        payload.len() <= MAX_BUNDLE_BYTES,
        "packed CLI bundle exceeds 64 MiB limit"
    );
    let digest: [u8; 32] = Sha256::digest(&payload).into();
    let payload_len = (payload.len() as u64).to_le_bytes();

    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut src = File::open(runtime_bin)
            .with_context(|| format!("open runtime binary {}", runtime_bin.display()))?;
        std::io::copy(&mut src, &mut tmp)?;
        tmp.write_all(&payload)?;
        tmp.write_all(&payload_len)?;
        tmp.write_all(&digest)?;
        tmp.write_all(PACK_MAGIC)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        tmp.as_file().sync_all()?;
    }

    tmp.persist_noclobber(dest).map_err(|e| {
        anyhow::anyhow!("destination already exists or cannot persist: {}", e.error)
    })?;

    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;

    // On macOS (especially Apple Silicon), modifying a Mach-O binary invalidates its
    // code signature; re-apply an ad-hoc signature when `codesign` is present.
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(dest)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    Ok(())
}

/// Write an unmodified copy of `runtime_bin` plus a sibling `<name>.clicraft.json` sidecar bundle.
pub fn write_sidecar_bundle(
    runtime_bin: &Path,
    dest: &Path,
    bundle: &PackedBundle,
) -> Result<PathBuf> {
    let parent = dest.parent().context("missing destination directory")?;
    fs::create_dir_all(parent)?;

    let sidecar = sidecar_path_for(dest)?;
    ensure!(
        !sidecar.try_exists()? && !sidecar.is_symlink(),
        "sidecar bundle already exists: {}",
        sidecar.display()
    );

    let payload = serde_json::to_vec_pretty(bundle).context("serialize sidecar CLI bundle")?;
    ensure!(
        payload.len() <= MAX_BUNDLE_BYTES,
        "sidecar CLI bundle exceeds 64 MiB limit"
    );

    // Stage sidecar first, then binary; roll back sidecar if binary persist fails.
    let mut side_tmp = tempfile::NamedTempFile::new_in(parent)?;
    side_tmp.write_all(&payload)?;
    side_tmp.as_file().sync_all()?;
    side_tmp
        .persist_noclobber(&sidecar)
        .map_err(|e| anyhow::anyhow!("cannot write sidecar bundle: {}", e.error))?;

    let mut bin_tmp = tempfile::NamedTempFile::new_in(parent)?;
    let copy_res = (|| -> Result<()> {
        let mut src = File::open(runtime_bin)
            .with_context(|| format!("open runtime binary {}", runtime_bin.display()))?;
        std::io::copy(&mut src, &mut bin_tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            bin_tmp
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        bin_tmp.as_file().sync_all()?;
        bin_tmp
            .persist_noclobber(dest)
            .map_err(|e| anyhow::anyhow!("destination already exists: {}", e.error))?;
        Ok(())
    })();

    if let Err(err) = copy_res {
        let _ = fs::remove_file(&sidecar);
        return Err(err);
    }

    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;

    Ok(sidecar)
}

/// Compute the sibling sidecar path (`<dir>/<exe_stem>.clicraft.json`) for an executable path.
pub fn sidecar_path_for(exe_path: &Path) -> Result<PathBuf> {
    let parent = exe_path.parent().context("executable has no parent dir")?;
    let stem = exe_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .context("executable has invalid filename")?;
    Ok(parent.join(format!("{stem}.clicraft.json")))
}

/// Read an embedded `CLICRAFT_PACK_V1` bundle from the trailer of `exe_path`, if present.
pub fn read_bundle_from_exe(exe_path: &Path) -> Result<Option<PackedBundle>> {
    let mut file = File::open(exe_path)?;
    let total_len = file.metadata()?.len();
    if total_len < FOOTER_LEN as u64 {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))?;
    let mut footer = [0u8; FOOTER_LEN];
    file.read_exact(&mut footer)?;

    if &footer[40..56] != PACK_MAGIC {
        return Ok(None);
    }

    let payload_len = u64::from_le_bytes(footer[0..8].try_into().unwrap()) as usize;
    ensure!(
        payload_len > 0
            && payload_len <= MAX_BUNDLE_BYTES
            && (payload_len as u64) <= total_len - FOOTER_LEN as u64,
        "corrupt packed CLI trailer length"
    );
    let expected_digest = &footer[8..40];

    let start = total_len - FOOTER_LEN as u64 - payload_len as u64;
    file.seek(SeekFrom::Start(start))?;
    let mut payload = vec![0u8; payload_len];
    file.read_exact(&mut payload)?;

    let actual_digest = Sha256::digest(&payload);
    if actual_digest.as_slice() != expected_digest {
        bail!("packed CLI integrity check failed (SHA-256 mismatch)");
    }

    let bundle: PackedBundle =
        serde_json::from_slice(&payload).context("invalid packed CLI bundle JSON")?;
    ensure!(
        bundle.format == BUNDLE_FORMAT,
        "unsupported packed bundle format: {}",
        bundle.format
    );
    Ok(Some(bundle))
}

/// Read a sibling `<exe_stem>.clicraft.json` bundle next to `exe_path`, if present.
pub fn read_bundle_from_sidecar(exe_path: &Path) -> Result<Option<PackedBundle>> {
    let sidecar = sidecar_path_for(exe_path)?;
    if !sidecar.is_file() {
        return Ok(None);
    }
    let meta = fs::metadata(&sidecar)?;
    ensure!(
        meta.len() <= MAX_BUNDLE_BYTES as u64,
        "sidecar CLI bundle exceeds 64 MiB limit"
    );
    let raw = fs::read(&sidecar)?;
    let bundle: PackedBundle =
        serde_json::from_slice(&raw).context("invalid sidecar CLI bundle JSON")?;
    ensure!(
        bundle.format == BUNDLE_FORMAT,
        "unsupported sidecar bundle format: {}",
        bundle.format
    );
    Ok(Some(bundle))
}

/// Load a packed CLI bundle from the running executable's trailer or sibling sidecar file.
pub fn load_bundle_for_exe(exe_path: &Path) -> Result<Option<PackedBundle>> {
    if let Some(bundle) = read_bundle_from_exe(exe_path)? {
        return Ok(Some(bundle));
    }
    read_bundle_from_sidecar(exe_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn single_binary_pack_and_roundtrip_verifies_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let fake_runtime = dir.path().join("cli-craft-runtime");
        fs::write(&fake_runtime, b"FAKE-ELF-OR-PE-STUB-BYTES").unwrap();

        let bundle = PackedBundle::new(
            "demo-tool",
            json!({"backend": "openapi", "commands": []}),
            Some("console.log('ok')".into()),
        );
        let dest = dir.path().join("demo-tool");
        write_single_binary(&fake_runtime, &dest, &bundle).unwrap();

        let loaded = read_bundle_from_exe(&dest)
            .unwrap()
            .expect("embedded bundle present");
        assert_eq!(loaded.name, "demo-tool");
        assert_eq!(loaded.adapter, "console.log('ok')");
        assert_eq!(loaded.catalog["backend"], "openapi");

        // Corrupt a payload byte and verify integrity failure
        let mut bytes = fs::read(&dest).unwrap();
        let idx = b"FAKE-ELF-OR-PE-STUB-BYTES".len() + 2;
        bytes[idx] ^= 0xFF;
        fs::write(&dest, bytes).unwrap();
        assert!(read_bundle_from_exe(&dest).is_err());
    }

    #[test]
    fn sidecar_bundle_keeps_runtime_binary_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let fake_runtime = dir.path().join("cli-craft-runtime");
        let stub = b"UNMODIFIED-NATIVE-RUNTIME";
        fs::write(&fake_runtime, stub).unwrap();

        let bundle = PackedBundle::new(
            "sidecar-tool",
            json!({"backend": "app", "commands": []}),
            None,
        );
        let dest = dir.path().join("sidecar-tool");
        let sidecar = write_sidecar_bundle(&fake_runtime, &dest, &bundle).unwrap();

        assert_eq!(fs::read(&dest).unwrap(), stub);
        assert!(sidecar.is_file());
        let loaded = load_bundle_for_exe(&dest)
            .unwrap()
            .expect("sidecar bundle loaded");
        assert_eq!(loaded.name, "sidecar-tool");
    }
}
