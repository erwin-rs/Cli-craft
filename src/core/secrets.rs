//! Credentials from the environment, or from one private file named in the contract.

type Store = (std::path::PathBuf, Vec<String>);
static STORE: std::sync::OnceLock<Store> = std::sync::OnceLock::new();

/// Expand a leading `~`, so a contract does not carry the name of the user.
pub fn expand(path: &str) -> std::path::PathBuf {
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"));
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => std::path::PathBuf::from(home).join(rest),
        _ => std::path::PathBuf::from(path),
    }
}

/// Choose the file and the only variable names that may be read from it.
pub fn configure(path: &str, names: Vec<String>) {
    let _ = STORE.set((expand(path), names));
}

/// The environment wins. The file only answers for names that the contract declares.
#[allow(dead_code)]
pub fn lookup(name: &str) -> Option<String> {
    if let Some(value) = std::env::var(name).ok().filter(|v| !v.is_empty()) {
        return Some(value);
    }
    let (path, names) = STORE.get()?;
    if !names.iter().any(|n| n == name) || !is_private(path) {
        return None;
    }
    find(&std::fs::read_to_string(path).ok()?, name)
}

/// Why a credential could not be read, without showing any value.
#[allow(dead_code)]
pub fn problem() -> Option<String> {
    let (path, _) = STORE.get()?;
    if !path.is_file() {
        Some(format!("{} does not exist", path.display()))
    } else if !is_private(path) {
        Some(format!(
            "{} can be read by other users. Run chmod 600 on it",
            path.display()
        ))
    } else {
        None
    }
}

#[allow(dead_code)]
fn is_private(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Read `NAME=value`, `export NAME=value` and quoted values.
#[allow(dead_code)]
fn find(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let value = line
            .strip_prefix(name)?
            .trim_start()
            .strip_prefix('=')?
            .trim();
        let plain = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
            .unwrap_or(value);
        (!plain.is_empty()).then(|| plain.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_common_formats_and_exact_names() {
        let text = "# note\nOTHER_KEY=no\nexport KEY = \"a b\"\nKEY2='c'\nEMPTY=\n";
        assert_eq!(find(text, "KEY").as_deref(), Some("a b"));
        assert_eq!(find(text, "KEY2").as_deref(), Some("c"));
        assert_eq!(find(text, "EMPTY"), None);
        assert_eq!(find(text, "OTHER"), None);
    }
}
