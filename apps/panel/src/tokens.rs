//! Bots' tokens outside their folders: an AI works in those, and people zip them, sync them and
//! send them to friends. So the token stays in the helper's own folder on this computer, for this
//! person alone. Another program of theirs could still read it.
//!
//! **A folder is somebody's word.** Whoever hands a person one wrote all that's in it: which
//! server, which app. So nothing in it says enough to get at a token of another folder:
//! - Each token has a place that only its own folder names, by a number nobody can guess. A
//!   folder without the number has no token here.
//! - Beside it stands what it's for. It's given for that server and that app, and for nothing
//!   else.
//! - Also where its folder was. Somebody may have had a copy of it, number and all, and hand it
//!   back changed: from another place it's only given once its person says that it's theirs.
//! - A place is made anew each time and never written over, so nothing pushes out a token that's
//!   there.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;
use yapp_bot::BotToken;
use yapp_domain::InstallationId;

use crate::link::Link;
use crate::secrets;

/// Where they are.
#[derive(Debug, Clone)]
pub struct Tokens(PathBuf);

/// What a token is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Purpose {
    server: Url,
    installation_id: InstallationId,
    /// Where its folder is.
    folder: String,
}

impl Purpose {
    fn of(link: &Link, folder: &Path) -> Purpose {
        Purpose {
            server: link.server.clone(),
            installation_id: link.installation_id,
            folder: name_of(folder),
        }
    }

    fn is_for(&self, link: &Link) -> bool {
        self.server == link.server && self.installation_id == link.installation_id
    }
}

impl Tokens {
    /// In `own`, the helper's folder.
    pub fn in_own(own: &Path) -> Tokens {
        Tokens(own.join("tokens"))
    }

    /// The one for `link`, if it's here.
    pub fn of(&self, link: &Link) -> Option<BotToken> {
        self.purpose(link)?;
        BotToken::from_file(&self.place(link.kept?).join("bot-token")).ok()
    }

    /// Whether the one for `link` was kept for `folder`, where that is now.
    pub fn is_of_folder(&self, link: &Link, folder: &Path) -> bool {
        (self.purpose(link)).is_some_and(|purpose| purpose == Purpose::of(link, folder))
    }

    /// Keep `token` for `link` in `folder`, in a place of its own, and read it back as it will be.
    /// The number of that place is for the folder to keep.
    pub fn keep(&self, link: &Link, folder: &Path, token: &BotToken) -> Result<Uuid> {
        let number = Uuid::new_v4();
        let place = self.place(number);
        let kept = self
            .write(&place, &Purpose::of(link, folder))
            .and_then(|()| secrets::write(&place.join("bot-token"), token.expose()))
            .and_then(|()| Ok(BotToken::from_file(&place.join("bot-token"))?));
        match kept {
            Ok(kept) if kept == *token => Ok(number),
            wrong => {
                let _ = std::fs::remove_dir_all(&place);
                wrong?;
                anyhow::bail!("it reads otherwise than it was written")
            }
        }
    }

    /// The folder of `link` is `folder` now: its person says so.
    pub fn moved(&self, link: &Link, folder: &Path) -> Result<()> {
        match (link.kept, self.purpose(link)) {
            (Some(number), Some(_)) => self.write(&self.place(number), &Purpose::of(link, folder)),
            _ => Ok(()),
        }
    }

    /// The one for `link` isn't needed any more, if it's the one of `folder`.
    pub fn forget(&self, link: &Link, folder: &Path) {
        if let Some(number) = link.kept.filter(|_| self.is_of_folder(link, folder)) {
            let _ = std::fs::remove_dir_all(self.place(number));
        }
    }

    /// Whether one can be kept: tried before a code is spent on it.
    pub fn can_keep(&self) -> Result<()> {
        secrets::create_private_dir(&self.0)?;
        secrets::try_out(&self.0.join(format!("trial-{}", std::process::id())))
            .context("The helper's own folder can't keep a secret")
    }

    /// What the place that `link` names is for, if that's `link`.
    fn purpose(&self, link: &Link) -> Option<Purpose> {
        let file = self.place(link.kept?).join("for.toml");
        let purpose: Purpose = toml::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        purpose.is_for(link).then_some(purpose)
    }

    fn write(&self, place: &Path, purpose: &Purpose) -> Result<()> {
        secrets::create_private_dir(&self.0)?;
        secrets::write(&place.join("for.toml"), &toml::to_string(purpose)?)
    }

    fn place(&self, number: Uuid) -> PathBuf {
        self.0.join(number.to_string())
    }
}

/// `folder`, however it was named.
fn name_of(folder: &Path) -> String {
    let real = std::fs::canonicalize(folder).or_else(|_| std::path::absolute(folder));
    let real = real.unwrap_or_else(|_| folder.to_owned());
    real.to_string_lossy().into_owned()
}
