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

/// Read `reader` to the end and pass each line to `emit`, [`scrub`]bed. A line longer
/// than `max_line` bytes keeps only its start, marked `[truncated]`, and the rest of it is
/// discarded unread by anyone: so a stream without newlines can't grow the buffer, and a
/// secret cut at the limit is never emitted in two halves that each escape the scrubber.
pub fn scrubbed_lines(
    mut reader: impl std::io::BufRead,
    max_line: u64,
    id: &Identity,
    mut emit: impl FnMut(&str),
) {
    use std::io::{BufRead as _, Read as _};
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut reader).take(max_line).read_until(b'\n', &mut line);
        if line.is_empty() {
            break; // the end, or an error with nothing read
        }
        let whole = line.ends_with(b"\n") || matches!(read, Ok(n) if (n as u64) < max_line);
        if whole {
            emit(&scrub(&String::from_utf8_lossy(&line), id));
        } else {
            emit(&format!("{} [truncated]\n", scrub_cut(&line, id)));
            // Drop the rest of the line.
            loop {
                let mut rest = Vec::new();
                match (&mut reader).take(max_line).read_until(b'\n', &mut rest) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if rest.ends_with(b"\n") => break,
                    Ok(_) => {}
                }
            }
        }
        if !matches!(read, Ok(n) if n > 0) {
            break;
        }
    }
}

/// [`scrub`] for text cut off at an arbitrary byte: also drops a trailing part that could
/// be the start of a secret (and a character split by the cut), since the scrubber can't
/// recognise half a secret.
fn scrub_cut(bytes: &[u8], id: &Identity) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = scrub(text.trim_end_matches('\u{FFFD}'), id);
    let secrets: Vec<&str> = id
        .homes
        .iter()
        .chain(&id.hosts)
        .chain(&id.user)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    loop {
        let partial = secrets
            .iter()
            .flat_map(|s| s.char_indices().skip(1).map(|(k, _)| &s[..k]))
            .filter(|prefix| out.ends_with(prefix))
            .map(str::len)
            .max();
        match partial {
            Some(n) => out.truncate(out.len() - n),
            None => return out,
        }
    }
}
