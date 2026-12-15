//! What gets committed (report paths, the app's stderr) never carries the home
//! directory, user name or host name.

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

/// [`report_path`] against the current directory and `$HOME` (`%USERPROFILE%` on Windows),
/// then [`scrub`]bed (Git Bash's `$HOME` doesn't prefix a Windows path).
pub fn for_report(path: &Path) -> String {
    let root = std::env::current_dir().unwrap_or_default();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    scrub(
        &report_path(path, &root, home.as_deref()),
        &Identity::current(),
    )
}

/// What identifies the person and machine in free text: the home directory, the user
/// name and the host name (`scripts/xplat/run.sh` and `run.ps1` scrub the same three
/// from their logs).
#[derive(Debug, Clone, Default)]
pub struct Identity {
    /// The home directory as text may show it: as given, with doubled backslashes (`{:?}`)
    /// and with forward slashes. Longest first.
    pub homes: Vec<String>,
    pub user: Option<String>,
    /// The host name, and its short form before the first dot.
    pub hosts: Vec<String>,
}

impl Identity {
    /// `homes` with their spellings added; a home shorter than two characters (`/`) is
    /// left out, since scrubbing it would mangle every path.
    pub fn with_homes(homes: &[&str], user: Option<String>, hosts: Vec<String>) -> Identity {
        let mut all: Vec<String> = homes
            .iter()
            .filter(|h| h.len() >= 2)
            .flat_map(|h| [h.to_string(), h.replace('\\', "\\\\"), h.replace('\\', "/")])
            .collect();
        all.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
        all.dedup();
        Identity {
            homes: all,
            user,
            hosts,
        }
    }

    /// This machine's: `$HOME` and `%USERPROFILE%`, `$USER` / `%USERNAME%` (`id -un` as a
    /// fallback), and the OS host name plus `%COMPUTERNAME%`.
    pub fn current() -> Identity {
        let var = |names: &[&str]| {
            names
                .iter()
                .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
        };
        let user = var(&["USER", "USERNAME", "LOGNAME"]).or_else(id_un);
        let mut hosts: Vec<String> = sysinfo::System::host_name()
            .into_iter()
            .chain(var(&["COMPUTERNAME"]))
            .collect();
        let short: Vec<String> = hosts
            .iter()
            .filter_map(|h| h.split_once('.').map(|(s, _)| s.to_owned()))
            .collect();
        hosts.extend(short);
        let homes: Vec<String> = ["HOME", "USERPROFILE"]
            .iter()
            .filter_map(|n| var(&[n]))
            .collect();
        let homes: Vec<&str> = homes.iter().map(String::as_str).collect();
        Identity::with_homes(&homes, user, hosts)
    }
}

#[cfg(unix)]
fn id_un() -> Option<String> {
    let out = std::process::Command::new("id").arg("-un").output().ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !name.is_empty()).then_some(name)
}

#[cfg(not(unix))]
fn id_un() -> Option<String> {
    None
}

/// `text` with the home directory as `~`, host names as `<host>` and the user name as
/// `<user>`, in that order (a home path usually contains the user name). Empty parts
/// are skipped.
pub fn scrub(text: &str, id: &Identity) -> String {
    let mut hosts: Vec<&str> = id.hosts.iter().map(String::as_str).collect();
    // The longer form first, so `laptop.local` doesn't become `<host>.local`.
    hosts.sort_by_key(|h| std::cmp::Reverse(h.len()));
    let replacements = id
        .homes
        .iter()
        .map(|h| (h.as_str(), "~"))
        .chain(hosts.into_iter().map(|h| (h, "<host>")))
        .chain(id.user.as_deref().map(|u| (u, "<user>")));
    let mut out = text.to_owned();
    for (secret, with) in replacements {
        if !secret.is_empty() {
            out = out.replace(secret, with);
        }
    }
    out
}
