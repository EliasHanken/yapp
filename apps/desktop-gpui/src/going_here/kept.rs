//! What somebody said yes to starting on this computer: a small file in the app's data folder.
//! Only what's in it is ever started without asking.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use yapp_domain::InstallationId;

const FILE: &str = "started-here.json";

/// One bot or panel, and what starting it means.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// Whose it is, and on which server.
    pub account: String,
    pub installation: InstallationId,
    pub is_bot: bool,
    /// Picked in the system's dialog.
    pub folder: PathBuf,
    /// The program they were shown and what it's started with.
    pub run: Vec<String>,
    /// The same of a game's program beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<Vec<String>>,
    /// The server's address, as the folder knows it.
    pub server: String,
    /// It starts when YAPP does.
    pub with_yapp: bool,
}

/// `account` as [`Kept`] has it.
pub(crate) fn account(server: &str, user: impl std::fmt::Display) -> String {
    format!("{server} {user}")
}

impl Kept {
    fn is_at(&self, server: &str) -> bool {
        (self.account.rsplit_once(' ')).is_some_and(|(at, _)| at == server)
    }

    /// Whether a yes to this is one to `other` too.
    pub(crate) fn starts_the_same(&self, other: &Kept) -> bool {
        let same = self.run == other.run && self.game == other.game;
        same && self.is_bot == other.is_bot && self.folder == other.folder
    }
}

pub(crate) struct Yeses {
    file: PathBuf,
}

impl Yeses {
    pub(crate) fn in_dir(dir: &Path) -> Yeses {
        Yeses {
            file: dir.join(FILE),
        }
    }

    /// All of them. From a file that can't be read, none: it asks again.
    fn all(&self) -> Vec<Kept> {
        let bytes = std::fs::read(&self.file).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub(crate) fn of(&self, account: &str) -> Vec<Kept> {
        let all = self.all().into_iter();
        all.filter(|kept| kept.account == account).collect()
    }

    /// `account` has just `yeses` from now on.
    pub(crate) fn keep(&self, account: &str, yeses: &[Kept]) -> io::Result<()> {
        let mut all = self.all();
        all.retain(|kept| kept.account != account);
        all.extend_from_slice(yeses);
        self.write(&all)
    }

    /// Forget those at `server`, or all where there's none, but for `account`'s.
    pub(crate) fn forget_at(&self, server: Option<&str>, but: Option<&str>) -> io::Result<()> {
        let mut all = self.all();
        let before = all.len();
        all.retain(|kept| {
            Some(kept.account.as_str()) == but || server.is_some_and(|server| !kept.is_at(server))
        });
        match all.len() == before {
            true => Ok(()),
            false => self.write(&all),
        }
    }

    fn write(&self, all: &[Kept]) -> io::Result<()> {
        if all.is_empty() {
            return match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        // Written whole beside it first, so that a crash can't leave half a file.
        let new = self.file.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(all)?)?;
        std::fs::rename(&new, &self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(account: &str) -> Kept {
        Kept {
            account: account.into(),
            installation: InstallationId::new(),
            is_bot: true,
            folder: "/bots/plants".into(),
            run: vec!["python3".into(), "bot.py".into()],
            game: None,
            server: "https://yapp.example".into(),
            with_yapp: false,
        }
    }

    #[test]
    fn each_account_has_its_own() {
        let dir = tempfile::tempdir().expect("a folder");
        let yeses = || Yeses::in_dir(dir.path());
        let (ada, bo) = (kept("ada"), kept("bo"));
        yeses().keep("ada", std::slice::from_ref(&ada)).unwrap();
        yeses().keep("bo", std::slice::from_ref(&bo)).unwrap();
        assert_eq!(yeses().of("ada"), std::slice::from_ref(&ada));
        yeses().keep("ada", &[]).unwrap();
        assert_eq!((yeses().of("ada"), yeses().of("bo")), (vec![], vec![bo]));
        yeses().keep("bo", &[]).unwrap();
        assert!(!dir.path().join(FILE).exists());
    }

    /// One is signed in at each server at most, so the others' are over.
    #[test]
    fn those_at_a_server_go_with_its_session() {
        let dir = tempfile::tempdir().expect("a folder");
        let yeses = Yeses::in_dir(dir.path());
        let all = [
            "https://a.example ada",
            "https://a.example bo",
            "https://b.example ada",
        ];
        let fill = || {
            for who in all {
                yeses.keep(who, &[kept(who)]).unwrap();
            }
        };
        let left = || all.map(|who| yeses.of(who).len());
        fill();
        yeses
            .forget_at(Some("https://a.example"), Some(all[1]))
            .unwrap();
        assert_eq!(left(), [0, 1, 1]);
        yeses.forget_at(Some("https://a.example"), None).unwrap();
        assert_eq!(left(), [0, 0, 1]);
        yeses.forget_at(None, None).unwrap();
        assert_eq!(left(), [0, 0, 0]);
    }

    #[test]
    fn a_file_nobody_can_read_is_no_yes() {
        let dir = tempfile::tempdir().expect("a folder");
        std::fs::write(dir.path().join(FILE), "[{ half").unwrap();
        assert!(Yeses::in_dir(dir.path()).of("ada").is_empty());
    }

    #[test]
    fn a_yes_is_to_this_program_in_this_folder() {
        let yes = kept("ada");
        let mut other = yes.clone();
        other.with_yapp = true;
        assert!(yes.starts_the_same(&other));
        other.run.push("--more".into());
        assert!(!yes.starts_the_same(&other));
        // Nor to a game that came beside it since.
        let with_a_game = Kept {
            game: Some(vec!["python3".into(), "game.py".into()]),
            ..yes.clone()
        };
        assert!(!yes.starts_the_same(&with_a_game));
        let elsewhere = Kept {
            folder: "/bots/other".into(),
            ..yes.clone()
        };
        assert!(!yes.starts_the_same(&elsewhere));
    }
}
