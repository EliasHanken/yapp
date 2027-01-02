//! An agent's own folder, beside every project: its token, its settings, the script that
//! starts it. For its person alone, `0700`, and each file `0600`.

use std::fs::{self, File, TryLockError};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use panel_helper::secrets::create_private_dir;

/// How long the console before may take to let go of the folder.
const LETS_GO: Duration = Duration::from_secs(2);

/// Who may use a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Read and written by its person, `0600`.
    Kept,
    /// Run by them too, `0700`.
    Runs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Own(PathBuf);

impl Own {
    /// Where all agents of this person on this computer have theirs.
    pub fn of_all() -> Result<PathBuf> {
        // One that stays here: Windows takes the other one along to a work computer.
        let data = dirs::data_local_dir().context("This computer names no folder for app data")?;
        Ok(data.join("yapp-agent"))
    }

    /// The folder of the agent that goes by `username`. The name is the server's word, and
    /// becomes a folder's.
    pub fn named(all: &Path, username: &str) -> Result<Own> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        if username.is_empty() || username.len() > 64 || !username.chars().all(plain) {
            bail!("The bot's username can't be the name of a folder.");
        }
        Ok(Own(all.join(username.to_ascii_lowercase())))
    }

    /// The agent that goes by `name`, with or without the ending that every bot gets.
    pub fn find(all: &Path, name: &str) -> Result<Own> {
        let name = name.trim_start_matches('@');
        for name in [name.to_owned(), format!("{name}-bot")] {
            let own = Own::named(all, &name)?;
            if own.config().exists() {
                return Ok(own);
            }
        }
        bail!("There's no agent called {name} on this computer. Set it up with: yapp-agent setup")
    }

    pub fn at(path: PathBuf) -> Own {
        Own(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Where the others have theirs.
    pub fn all(&self) -> &Path {
        self.0.parent().unwrap_or(&self.0)
    }

    /// What it was set up with.
    pub fn config(&self) -> PathBuf {
        self.0.join("agent.toml")
    }

    pub fn token(&self) -> PathBuf {
        self.0.join("token")
    }

    /// What Claude Code's hook says to be known, new at each start.
    pub fn secret(&self) -> PathBuf {
        self.0.join("secret")
    }

    /// Claude Code's settings.
    pub fn settings(&self) -> PathBuf {
        self.0.join("claude.json")
    }

    /// The one MCP server it gets: us.
    pub fn servers(&self) -> PathBuf {
        self.0.join("mcp.json")
    }

    /// The script a person starts it with.
    pub fn start(&self) -> PathBuf {
        self.0.join("start")
    }

    /// There while its person's Stop holds, for a `yapp-agent` that Claude Code starts again.
    pub fn stopped(&self) -> PathBuf {
        self.0.join("stopped")
    }

    /// There once a `yapp-agent` ran in the console that's open, with how far it read the channel,
    /// or when it began if it heard nothing yet.
    /// The next one that finds it was started again in the middle of something.
    pub fn read_up_to(&self) -> PathBuf {
        self.0.join("read")
    }

    /// There if its person started this console with `--auto`: the Claude Code whose walls were
    /// tried for it. No word from YAPP makes this file.
    pub fn auto(&self) -> PathBuf {
        self.0.join("auto")
    }

    /// There while a console that may work in Auto asks its person all the same.
    pub fn asks(&self) -> PathBuf {
        self.0.join("asks")
    }

    /// Which `.git` were there further down at the start, or `null` where the sandbox keeps
    /// commands from making one.
    pub fn gits(&self) -> PathBuf {
        self.0.join("gits.json")
    }

    /// The pages of jobs that say they're worked on ([`crate::job_page::AtWork`]). Whoever finds some at
    /// the start knows that the one before was ended in the middle.
    pub fn at_work(&self) -> PathBuf {
        self.0.join("at-work.json")
    }

    /// The pages that jobs made ([`crate::job_page::Made`]).
    pub fn made(&self) -> PathBuf {
        self.0.join("job-pages.json")
    }

    /// Where those that couldn't be read are set aside, each beside the ones before. While one is
    /// there, some of the pages are missing.
    pub fn made_unread(&self) -> [PathBuf; 9] {
        std::array::from_fn(|n| match n {
            0 => self.0.join("job-pages.unread.json"),
            n => self.0.join(format!("job-pages.unread-{}.json", n + 1)),
        })
    }

    /// The talks of an agent that we start, which go on with the next order: a careful one's, and a
    /// Builder's.
    pub fn sessions(&self) -> [PathBuf; 2] {
        ["session", "session-builder"].map(|file| self.0.join(file))
    }

    /// Make the folder, or make it private again.
    pub fn make(&self) -> Result<()> {
        create_private_dir(self.all())?;
        create_private_dir(&self.0)
    }

    /// Put `text` in `file`, all of it or nothing, and never readable by others.
    pub fn put(&self, file: &Path, text: &str, kind: Kind) -> Result<()> {
        let new = file.with_extension("new");
        // Left by a start that was cut off.
        let _ = fs::remove_file(&new);
        let write = || {
            let mut out = open_private(&new, kind)?;
            out.write_all(text.as_bytes())?;
            fs::rename(&new, file)
        };
        write().with_context(|| format!("Can't write {}", file.display()))
    }

    /// Keep the folder for one console, until the file is dropped.
    pub fn hold(&self) -> Result<File> {
        let file = self.0.join("running");
        let mut how = File::options();
        let held = how.create(true).truncate(false).write(true).open(&file);
        let held = held.with_context(|| format!("Can't write in {}", self.0.display()))?;
        let tries = 20;
        for _ in 0..tries {
            match held.try_lock() {
                Ok(()) => return Ok(held),
                Err(TryLockError::WouldBlock) => std::thread::sleep(LETS_GO / tries),
                Err(TryLockError::Error(e)) => {
                    return Err(e).context("Can't tell whether this agent is open already");
                }
            }
        }
        Err(anyhow!(
            "This agent is open already, in another window. Close that one first."
        ))
    }

    /// Whether others could look in.
    pub fn check_private(&self) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let there = fs::metadata(&self.0);
            let there = there.with_context(|| format!("Can't read {}", self.0.display()))?;
            let mode = there.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                bail!(
                    "{} is open to others (mode {mode:o}). Run: chmod 700 {}",
                    self.0.display(),
                    crate::start::word(&self.0.display().to_string())
                );
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn open_private(path: &Path, kind: Kind) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mode = match kind {
        Kind::Kept => 0o600,
        Kind::Runs => 0o700,
    };
    File::options()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path, _: Kind) -> std::io::Result<File> {
    // A person's own folders are private to them through their ACLs.
    File::options().write(true).create_new(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_the_server_stays_in_our_folder() {
        let all = Path::new("/data/yapp-agent");
        let atlas = Own::named(all, "Atlas_2").unwrap();
        assert_eq!(atlas.path(), all.join("atlas_2"));
        for name in [
            "",
            "..",
            "../forge",
            "a/b",
            "a b",
            "é",
            ".",
            &"a".repeat(65),
        ] {
            assert!(Own::named(all, name).is_err(), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn its_files_are_for_its_person_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let data = tempfile::tempdir().unwrap();
        let own = Own::named(&data.path().join("yapp-agent"), "atlas").unwrap();
        own.make().unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(own.all()), mode(own.path())), (0o700, 0o700));
        // An older file that's open to others is replaced, not written on.
        fs::write(own.token(), "old").unwrap();
        fs::set_permissions(own.token(), fs::Permissions::from_mode(0o644)).unwrap();
        own.put(&own.token(), "new", Kind::Kept).unwrap();
        own.put(&own.start(), "#!/bin/sh\n", Kind::Runs).unwrap();
        assert_eq!((mode(&own.token()), mode(&own.start())), (0o600, 0o700));
        assert_eq!(fs::read_to_string(own.token()).unwrap(), "new");

        own.check_private().unwrap();
        fs::set_permissions(own.path(), fs::Permissions::from_mode(0o750)).unwrap();
        let open = own.check_private().unwrap_err().to_string();
        assert!(open.contains("open to others"), "{open}");
    }

    #[test]
    fn one_console_has_it_at_a_time() {
        let data = tempfile::tempdir().unwrap();
        let own = Own::at(data.path().to_owned());
        let held = own.hold().unwrap();
        let second = own.hold().unwrap_err().to_string();
        assert!(second.contains("open already"), "{second}");
        drop(held);
        own.hold().unwrap();
    }
}
