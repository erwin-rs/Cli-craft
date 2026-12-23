use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::core::error::AppError;

const APP_DIR: &str = "cli-craft";

/// Resolved XDG Base Directory v0.8 locations (never writes dotfiles into `$HOME`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XdgPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

/// Resolve the user's home directory cross-platform (`HOME` on Unix, `USERPROFILE` on Windows).
#[must_use]
pub fn user_home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// Resolve the OS-native default installation directory for generated CLIs.
///
/// - Windows: `%LOCALAPPDATA%\cli-craft\bin` (fallback `%USERPROFILE%\.local\bin`)
/// - Unix (Linux/macOS): `$HOME/.local/bin`
#[must_use]
pub fn default_bin_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(local_app_data) = env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(local_app_data).join(APP_DIR).join("bin"));
        }
        user_home_dir().map(|h| h.join(".local").join("bin"))
    }
    #[cfg(not(windows))]
    {
        user_home_dir().map(|h| h.join(".local").join("bin"))
    }
}

/// Resolve the OS-native default directory for generated CLI source projects.
#[must_use]
pub fn default_projects_dir() -> Option<PathBuf> {
    user_home_dir().map(|h| h.join("cli-projects"))
}

/// Resolve the directory for optional project-local or user-local temporary tools
/// (such as portable Node/REA or isolated toolchains) without polluting global OS state.
#[must_use]
pub fn local_tools_dir() -> PathBuf {
    env::var_os("CLI_CRAFT_TOOLS_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| XdgPaths::resolve().data_dir.join("tools"))
}

impl XdgPaths {
    #[must_use]
    pub fn resolve() -> Self {
        let home = user_home_dir().unwrap_or_else(env::temp_dir);

        #[cfg(windows)]
        {
            let roaming_base = env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData").join("Roaming"));
            let local_base = env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData").join("Local"));

            let config_dir = env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(|p| PathBuf::from(p).join(APP_DIR))
                .unwrap_or_else(|| roaming_base.join(APP_DIR));

            let data_dir = env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(|p| PathBuf::from(p).join(APP_DIR))
                .unwrap_or_else(|| local_base.join(APP_DIR).join("data"));

            let state_dir = env::var_os("XDG_STATE_HOME")
                .filter(|v| !v.is_empty())
                .map(|p| PathBuf::from(p).join(APP_DIR))
                .unwrap_or_else(|| local_base.join(APP_DIR).join("state"));

            let cache_dir = env::var_os("XDG_CACHE_HOME")
                .filter(|v| !v.is_empty())
                .map(|p| PathBuf::from(p).join(APP_DIR))
                .unwrap_or_else(|| local_base.join(APP_DIR).join("cache"));

            let runtime_base = env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    env::temp_dir().join(format!("cli-craft-runtime-{}", current_uid_suffix()))
                });

            return Self {
                config_dir,
                data_dir,
                state_dir,
                cache_dir,
                runtime_dir: runtime_base.join(APP_DIR),
            };
        }

        #[cfg(not(windows))]
        {
            let config_base = env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));

            let data_base = env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("share"));

            let state_base = env::var_os("XDG_STATE_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("state"));

            let cache_base = env::var_os("XDG_CACHE_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".cache"));

            let runtime_base = env::var_os("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    env::temp_dir().join(format!("cli-craft-runtime-{}", current_uid_suffix()))
                });

            Self {
                config_dir: config_base.join(APP_DIR),
                data_dir: data_base.join(APP_DIR),
                state_dir: state_base.join(APP_DIR),
                cache_dir: cache_base.join(APP_DIR),
                runtime_dir: runtime_base.join(APP_DIR),
            }
        }
    }

    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    #[must_use]
    pub fn idempotency_file(&self) -> PathBuf {
        self.state_dir.join("idempotency.json")
    }
}

#[must_use]
pub fn current_uid_suffix() -> String {
    #[cfg(unix)]
    {
        rustix::process::getuid().as_raw().to_string()
    }
    #[cfg(not(unix))]
    {
        env::var("USER")
            .or_else(|_| env::var("USERNAME"))
            .unwrap_or_else(|_| "user".to_string())
    }
}

/// Create a directory tree with strict `0700` permissions on Unix and verify owner UID.
pub fn ensure_private_dir(dir: &Path) -> Result<(), AppError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(dir).map_err(|e| {
            AppError::operational(
                "DIR_CREATE_FAILED",
                format!(
                    "Failed to create private directory '{}': {e}",
                    dir.display()
                ),
                "Check filesystem permissions for the target XDG or runtime directory.",
            )
        })?;
        let meta = fs::symlink_metadata(dir).map_err(|e| {
            AppError::operational(
                "DIR_STAT_FAILED",
                format!("Failed to inspect directory '{}': {e}", dir.display()),
                "Check filesystem permissions and retry.",
            )
        })?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(AppError::new(
                crate::core::error::ExitCode::Auth,
                "INSECURE_RUNTIME_DIR",
                format!(
                    "Private directory '{}' must be a real directory (not a symlink)",
                    dir.display()
                ),
                "Use a private XDG_RUNTIME_DIR owned by the current user.",
            ));
        }
        let my_uid = rustix::process::getuid().as_raw();
        if meta.uid() != my_uid {
            return Err(AppError::new(
                crate::core::error::ExitCode::Auth,
                "INSECURE_RUNTIME_DIR",
                format!(
                    "Private directory '{}' is owned by uid {}, expected {}",
                    dir.display(),
                    meta.uid(),
                    my_uid
                ),
                "Use a private XDG_RUNTIME_DIR owned by the current user.",
            ));
        }
        if (meta.permissions().mode() & 0o077) != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| {
                AppError::operational(
                    "CHMOD_FAILED",
                    format!("Failed to set 0700 permissions on '{}': {e}", dir.display()),
                    "Ensure the directory is owned by the current user.",
                )
            })?;
        }
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir).map_err(|e| {
            AppError::operational(
                "DIR_CREATE_FAILED",
                format!("Failed to create directory '{}': {e}", dir.display()),
                "Check filesystem permissions and retry.",
            )
        })?;
    }
    Ok(())
}

/// Crash-safe atomic file write: acquire lock (`File::lock`),
/// write to `NamedTempFile` in same directory, call `sync_all()`, and atomically `persist()` (rename).
pub fn atomic_write_bytes(target: &Path, bytes: &[u8], mode_0600: bool) -> Result<(), AppError> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        AppError::operational(
            "DIR_CREATE_FAILED",
            format!(
                "Failed to create parent directory '{}': {e}",
                parent.display()
            ),
            "Check filesystem permissions for the target XDG or output directory.",
        )
    })?;

    let lock_file = acquire_target_lock(target)?;
    let write_res = write_and_persist_locked(target, parent, bytes, mode_0600);
    let _ = lock_file.unlock();
    write_res
}

/// Crash-safe, concurrency-safe read-modify-write of a JSON object file:
/// holds an exclusive lock across reading, mutating, fsyncing, and atomically renaming.
pub fn atomic_update_json_map<F, T>(
    target: &Path,
    mode_0600: bool,
    mut update: F,
) -> Result<T, AppError>
where
    F: FnMut(&mut Map<String, Value>) -> Result<T, AppError>,
{
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        AppError::operational(
            "DIR_CREATE_FAILED",
            format!(
                "Failed to create parent directory '{}': {e}",
                parent.display()
            ),
            "Check filesystem permissions for the target XDG or output directory.",
        )
    })?;

    let lock_file = acquire_target_lock(target)?;
    let res = (|| -> Result<T, AppError> {
        let mut map = read_json_map(target)?;
        let out = update(&mut map)?;
        let serialized = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| {
            AppError::operational(
                "SERIALIZE_FAILED",
                format!("Failed to serialize JSON state '{}': {e}", target.display()),
                "Retry the operation.",
            )
        })?;
        write_and_persist_locked(target, parent, &serialized, mode_0600)?;
        Ok(out)
    })();
    let _ = lock_file.unlock();
    res
}

fn write_and_persist_locked(
    target: &Path,
    parent: &Path,
    bytes: &[u8],
    mode_0600: bool,
) -> Result<(), AppError> {
    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| {
        AppError::operational(
            "TEMP_FILE_FAILED",
            format!(
                "Failed to create temporary file in '{}': {e}",
                parent.display()
            ),
            "Verify free disk space and directory permissions.",
        )
    })?;

    #[cfg(unix)]
    if mode_0600 {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(tmp.path(), perms).map_err(|e| {
            AppError::operational(
                "CHMOD_FAILED",
                format!("Failed to set 0600 permissions: {e}"),
                "Verify filesystem supports POSIX permissions.",
            )
        })?;
    }

    tmp.write_all(bytes).map_err(|e| {
        AppError::operational(
            "FILE_WRITE_FAILED",
            format!("Failed to write file '{}': {e}", target.display()),
            "Verify disk space and retry.",
        )
    })?;

    tmp.as_file().sync_all().map_err(|e| {
        AppError::operational(
            "FILE_SYNC_FAILED",
            format!("Failed to fsync temporary file: {e}"),
            "Verify disk health and retry.",
        )
    })?;

    tmp.persist(target).map_err(|e| {
        AppError::operational(
            "ATOMIC_RENAME_FAILED",
            format!(
                "Failed to atomically replace '{}': {}",
                target.display(),
                e.error
            ),
            "Verify target path is writable and not a directory.",
        )
    })?;

    // Best-effort parent dir sync for rename durability.
    if let Ok(dir_handle) = File::open(parent) {
        let _ = dir_handle.sync_all();
    }
    Ok(())
}

fn acquire_target_lock(target: &Path) -> Result<File, AppError> {
    let lock_path = lock_path_for(target)?;
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let lock_file = opts.open(&lock_path).map_err(|e| {
        AppError::operational(
            "LOCK_OPEN_FAILED",
            format!("Failed to open lockfile '{}': {e}", lock_path.display()),
            "Verify runtime directory write permissions.",
        )
    })?;

    lock_file.lock().map_err(|e| {
        AppError::transient(
            "LOCK_ACQUIRE_FAILED",
            format!(
                "Failed to acquire exclusive lock on '{}': {e}",
                lock_path.display()
            ),
            "Another process holds the lock; retry shortly.",
        )
    })?;
    Ok(lock_file)
}

fn lock_path_for(target: &Path) -> Result<PathBuf, AppError> {
    let lock_dir = XdgPaths::resolve().runtime_dir.join("locks");
    let dir = if ensure_private_dir(&lock_dir).is_ok() {
        lock_dir
    } else {
        let fallback = env::temp_dir().join(format!("cli-craft-locks-{}", current_uid_suffix()));
        ensure_private_dir(&fallback)?;
        fallback
    };

    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let canonical_parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    let key_path = match target.file_name() {
        Some(name) => canonical_parent.join(name),
        None => canonical_parent,
    };

    let digest = Sha256::digest(key_path.to_string_lossy().as_bytes());
    let mut hex = String::with_capacity(24);
    for b in &digest[..12] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(dir.join(format!("l-{hex}.lock")))
}

/// Read a JSON object file if it exists, otherwise return an empty JSON map.
pub fn read_json_map(path: &Path) -> Result<Map<String, Value>, AppError> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let text = fs::read_to_string(path).map_err(|e| {
        AppError::operational(
            "FILE_READ_FAILED",
            format!("Failed to read '{}': {e}", path.display()),
            "Verify file permissions and path.",
        )
    })?;
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let val: Value = serde_json::from_str(&text).map_err(|e| {
        AppError::validation(
            "CORRUPT_STATE_JSON",
            format!("State file '{}' contains invalid JSON: {e}", path.display()),
            "Repair or remove the malformed JSON state file and retry.",
        )
    })?;
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(AppError::validation(
            "CORRUPT_STATE_JSON",
            format!("State file '{}' must contain a JSON object", path.display()),
            "Repair or remove the malformed JSON state file and retry.",
        )),
    }
}

fn idempotency_storage_key(namespace: &str, key: &str) -> String {
    format!("{namespace}:{key}")
}

/// Look up a namespaced idempotency key in `$XDG_STATE_HOME/cli-craft/idempotency.json`.
pub fn lookup_idempotency(
    paths: &XdgPaths,
    namespace: &str,
    key: &str,
) -> Result<Option<Value>, AppError> {
    let map = read_json_map(&paths.idempotency_file())?;
    let scoped = idempotency_storage_key(namespace, key);
    Ok(map.get(&scoped).cloned())
}

/// Record a completed mutation result under a namespaced idempotency key atomically.
pub fn record_idempotency(
    paths: &XdgPaths,
    namespace: &str,
    key: &str,
    response: &Value,
) -> Result<(), AppError> {
    let file = paths.idempotency_file();
    let scoped = idempotency_storage_key(namespace, key);
    atomic_update_json_map(&file, true, |map| {
        map.insert(scoped.clone(), response.clone());
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_persists_cleanly_under_concurrency() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("config.json");
        let mut handles = Vec::new();
        for i in 0..8 {
            let p = target.clone();
            handles.push(std::thread::spawn(move || {
                let payload = format!("{{\"worker\":{i}}}");
                atomic_write_bytes(&p, payload.as_bytes(), true).expect("atomic write");
            }));
        }
        for h in handles {
            h.join().expect("thread join");
        }
        let map = read_json_map(&target).expect("valid json after concurrent writes");
        assert!(map.contains_key("worker"));
        // Verify no stray sibling .lock file was left in the target directory.
        assert!(!tmp.path().join(".config.json.lock").exists());
    }

    #[test]
    fn atomic_update_json_map_prevents_lost_updates_under_concurrency() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("concurrent_map.json");
        let mut handles = Vec::new();
        for i in 0..8 {
            let p = target.clone();
            handles.push(std::thread::spawn(move || {
                atomic_update_json_map(&p, true, |map| {
                    map.insert(format!("k{i}"), Value::from(i));
                    Ok(())
                })
                .expect("atomic update");
            }));
        }
        for h in handles {
            h.join().expect("thread join");
        }
        let map = read_json_map(&target).expect("valid json map");
        assert_eq!(map.len(), 8, "every concurrent worker update must survive");
    }

    #[test]
    fn idempotency_namespaces_do_not_collide() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = XdgPaths {
            config_dir: tmp.path().join("cfg"),
            data_dir: tmp.path().join("data"),
            state_dir: tmp.path().join("state"),
            cache_dir: tmp.path().join("cache"),
            runtime_dir: tmp.path().join("run"),
        };
        record_idempotency(
            &paths,
            "config.set",
            "req-1",
            &serde_json::json!({"op":"config"}),
        )
        .expect("record config");
        assert!(
            lookup_idempotency(&paths, "mcp.register", "req-1")
                .expect("lookup mcp")
                .is_none()
        );
        assert_eq!(
            lookup_idempotency(&paths, "config.set", "req-1")
                .expect("lookup config")
                .expect("present")["op"],
            "config"
        );
    }
}
