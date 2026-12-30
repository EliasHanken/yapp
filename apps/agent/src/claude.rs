//! The person's own Claude Code: where it is, and which version. We ask it for its version
//! and nothing else. The person starts it.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use tokio::process::Command;
use tokio::time::timeout;

use crate::empty::Empty;

const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

/// An older one passes over some of our settings without a word. The last that came with this
/// one hides sign-ins such as `~/.ssh` from commands.
pub const LOWEST: Version = Version(2, 1, 341);
/// For Auto, which needs this one from February 2027 on.
pub const LOWEST_FOR_AUTO: Version = Version(2, 1, 345);

impl Version {
    /// From `2.1.358`, or what `claude --version` says: `2.1.358 (Claude Code)`.
    pub fn read(said: &str) -> Option<Version> {
        let mut numbers = said.split_whitespace().next()?.split('.');
        let mut next = || numbers.next()?.parse().ok();
        let version = Version(next()?, next()?, next()?);
        numbers.next().is_none().then_some(version)
    }

    /// Whether all our settings mean something to it.
    pub fn check(self) -> Result<()> {
        if self < LOWEST {
            bail!(
                "This needs Claude Code {LOWEST} or newer, and here is {self}. An older one \
                 passes over some of the walls without a word. Run: claude update"
            );
        }
        Ok(())
    }

    /// Whether it can work in Auto.
    pub fn check_for_auto(self) -> Result<()> {
        if self < LOWEST_FOR_AUTO {
            bail!(
                "Auto needs Claude Code {LOWEST_FOR_AUTO} or newer, and here is {self}. Run: \
                 claude update"
            );
        }
        Ok(())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The `claude` that a terminal with this `PATH` starts. A folder there that isn't written in
/// full means another one in each project, so it's passed over.
pub fn find(path: &OsStr) -> Result<PathBuf> {
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("claude"))
        .find(|file| runs(file))
        .context("Claude Code isn't installed here, or not on the PATH.")
}

#[cfg(unix)]
fn runs(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    file.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(file: &Path) -> bool {
    file.is_file()
}

/// Which version `claude` is. **This starts it, outside every wall.** So whoever asks has looked
/// first that no agent can change it, or what it's started by. For that long there's an empty
/// folder in `agents`, where all agents have theirs.
pub async fn version(claude: &Path, agents: &Path) -> Result<Version> {
    let empty = Empty::new(agents)?;
    let asked = Command::new(claude)
        .arg("--version")
        // What a console gets of the terminal's, and nothing else.
        .env_clear()
        .envs(crate::start::names().filter_map(|name| Some((name, std::env::var_os(name)?))))
        // Neither in the project nor where others can write: there could be settings for it.
        .current_dir(empty.path())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let said = timeout(PATIENCE, asked)
        .await
        .map_err(|_| anyhow!("{} doesn't say its version.", claude.display()))?
        .with_context(|| format!("Can't start {}", claude.display()))?;
    let said = String::from_utf8_lossy(&said.stdout);
    Version::read(&said).with_context(|| format!("{} doesn't say its version.", claude.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_claude_is_refused() {
        // Each that brought one of the settings, and the one just before the last of them.
        for old in [
            "1.9.999", "2.0.400", "2.1.99", "2.1.223", "2.1.224", "2.1.257", "2.1.285", "2.1.314",
            "2.1.328", "2.1.340",
        ] {
            let refused = Version::read(old).unwrap().check().unwrap_err().to_string();
            assert!(
                refused.contains(old) && refused.contains("2.1.341"),
                "{refused}"
            );
        }
        for good in ["2.1.341", "2.1.358 (Claude Code)\n", "2.2.0", "3.0.0"] {
            Version::read(good).unwrap().check().unwrap();
        }
    }

    /// It says a version only where nobody else can put settings for it.
    #[cfg(unix)]
    #[tokio::test]
    async fn its_asked_in_an_empty_folder_of_our_own() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let agents = dir.path().canonicalize().unwrap().join("agents");
        let claude = dir.path().join("claude");
        let script = format!(
            "#!/bin/sh\ncase $(pwd -P) in '{}'/*) ;; *) exit;; esac\n\
             [ -z \"$(ls -A)\" ] && echo 2.1.358\n",
            agents.display()
        );
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let version = version(&claude, &agents).await.unwrap();
        assert_eq!(version.to_string(), "2.1.358");
        // And nothing of it stays.
        assert_eq!(std::fs::read_dir(&agents).unwrap().count(), 0);
    }

    #[test]
    fn what_isnt_a_version_isnt_taken_for_one() {
        for said in [
            "",
            "claude",
            "2.1",
            "2.1.x",
            "2.1.341-beta",
            "2.1.341.1",
            "v2.1.341",
            "2..341",
        ] {
            assert_eq!(Version::read(said), None, "{said}");
        }
    }
}
