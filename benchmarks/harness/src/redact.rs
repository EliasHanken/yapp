//! Paths written into reports that get committed: never the user's home directory.

use std::path::Path;

/// `path` relative to the repository `root` when inside it, `~/…` when under `home`,
/// otherwise unchanged.
pub fn report_path(path: &Path, root: &Path, home: Option<&Path>) -> String {
    if let Ok(rel) = path.strip_prefix(root) {
        return rel.display().to_string();
    }
    if let Some(rel) = home.and_then(|h| path.strip_prefix(h).ok()) {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

/// [`report_path`] against the current directory and `$HOME` (`%USERPROFILE%` on Windows).
pub fn for_report(path: &Path) -> String {
    let root = std::env::current_dir().unwrap_or_default();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    report_path(path, &root, home.as_deref())
}
