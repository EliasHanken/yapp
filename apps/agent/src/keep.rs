//! Where an agent's two secrets lie: its token for YAPP and its own key. On a Mac in the keychain. On a
//! server, where nobody unlocks one, in files that only their person can read.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow};
use keyring_core::{CredentialStore, Entry};
use serde::{Deserialize, Serialize};
use yapp_bot::BotToken;

use crate::config::Config;
use crate::key::KeyPair;
use crate::own::{Kind, Own};

const SERVICE: &str = "yapp-agent";
const TOKEN: &str = "token";
const KEY: &str = "key";

/// Which of the two it is, as it's written in the agent's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Keychain,
    File,
}

impl Place {
    /// Where they go if nobody says another.
    pub fn usual() -> Place {
        match cfg!(target_os = "macos") {
            true => Place::Keychain,
            false => Place::File,
        }
    }
}

/// The secrets of the agent in `own`.
pub struct Keep {
    own: Own,
    /// The keychain, if they lie there.
    store: Option<Arc<CredentialStore>>,
}

impl Keep {
    pub fn at(own: &Own, place: Place) -> Result<Keep> {
        let store = match place {
            Place::File => None,
            Place::Keychain => Some(keychain()?),
        };
        Ok(Keep {
            own: own.clone(),
            store,
        })
    }

    #[cfg(test)]
    fn in_store(own: &Own, store: Arc<CredentialStore>) -> Keep {
        Keep {
            own: own.clone(),
            store: Some(store),
        }
    }

    pub fn put(&self, token: &BotToken, key: &KeyPair) -> Result<()> {
        self.write(KEY, &hex(key.kept()))?;
        self.write(TOKEN, token.expose())
    }

    pub fn token(&self) -> Result<BotToken> {
        // Of a file it's looked too whether others can read it.
        let Some(_) = &self.store else {
            return Ok(BotToken::from_file(&self.own.token())?);
        };
        Ok(BotToken::new(self.read(TOKEN)?)?)
    }

    /// The token of the agent in `own`, wherever that lies.
    pub fn token_of(own: &Own, config: &Config) -> Result<BotToken> {
        match &config.ai {
            Some(ai) => Keep::at(own, ai.secrets)?.token(),
            None => Ok(BotToken::from_file(&own.token())?),
        }
    }

    pub fn key(&self) -> Result<KeyPair> {
        let kept = unhex(self.read(KEY)?.trim());
        KeyPair::read(&kept.context("The agent's key can't be read. Connect it anew")?)
    }

    fn entry(&self, store: &Arc<CredentialStore>, what: &str) -> Result<Entry> {
        // The folder is one agent's on this computer, whatever its server calls it.
        let account = format!("{what} {}", self.own.path().display());
        Entry::new_in_store(store, SERVICE, &account).map_err(|e| no_keychain(&e))
    }

    fn write(&self, what: &str, secret: &str) -> Result<()> {
        match &self.store {
            Some(store) => {
                let entry = self.entry(store, what)?;
                let put = entry.set_secret(secret.as_bytes());
                put.map_err(|e| no_keychain(&e))
            }
            None => self
                .own
                .put(&self.file(what), &format!("{secret}\n"), Kind::Kept),
        }
    }

    fn read(&self, what: &str) -> Result<String> {
        match &self.store {
            Some(store) => {
                let kept = self.entry(store, what)?.get_secret();
                String::from_utf8(kept.map_err(|e| no_keychain(&e))?)
                    .map_err(|_| anyhow!("The agent's {what} can't be read. Connect it anew"))
            }
            None => read(&self.file(what)),
        }
    }

    fn file(&self, what: &str) -> PathBuf {
        match what {
            TOKEN => self.own.token(),
            what => self.own.path().join(what),
        }
    }
}

fn read(file: &Path) -> Result<String> {
    std::fs::read_to_string(file).with_context(|| format!("Can't read {}", file.display()))
}

/// Its words name no secret.
fn no_keychain(e: &keyring_core::Error) -> anyhow::Error {
    anyhow!(
        "This computer's keychain doesn't help: {e}. Unlock it and try again. Where nobody sits, \
         connect with --keep-in-a-file"
    )
}

#[cfg(target_os = "macos")]
fn keychain() -> Result<Arc<CredentialStore>> {
    let store = apple_native_keyring_store::keychain::Store::new();
    let store: Arc<CredentialStore> = store.map_err(|e| no_keychain(&e))?;
    Ok(store)
}

#[cfg(not(target_os = "macos"))]
fn keychain() -> Result<Arc<CredentialStore>> {
    anyhow::bail!("Only a Mac keeps an agent's secrets in its keychain. Connect it anew")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let pairs = text.as_bytes().chunks(2);
    let byte = |pair: &[u8]| {
        let pair = std::str::from_utf8(pair).ok().filter(|p| p.len() == 2)?;
        u8::from_str_radix(pair, 16).ok()
    };
    pairs.map(byte).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Token-shaped and never real.
    const MADE_UP: &str = "yapp_b_T3st0nly-n0t-a-real-t0ken_q8Zr4VxW2mKp9LdYcA";

    fn reads_back(keep: &Keep) {
        let (token, key) = (BotToken::new(MADE_UP).unwrap(), KeyPair::new().unwrap());
        assert!(keep.token().is_err() && keep.key().is_err());
        keep.put(&token, &key).unwrap();
        assert_eq!(keep.token().unwrap().expose(), MADE_UP);
        assert_eq!(keep.key().unwrap().fingerprint(), key.fingerprint());
    }

    #[test]
    fn in_a_keychain_nothing_lies_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let own = |name: &str| Own::named(dir.path(), name).unwrap();
        let store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        own("atlas").make().unwrap();
        reads_back(&Keep::in_store(&own("atlas"), store.clone()));
        let left = std::fs::read_dir(own("atlas").path()).unwrap().count();
        assert_eq!(left, 0);
        // Another agent has its own.
        reads_back(&Keep::in_store(&own("forge"), store));
    }

    #[test]
    fn in_files_they_are_for_their_person_alone() {
        let dir = tempfile::tempdir().unwrap();
        let own = Own::named(dir.path(), "atlas").unwrap();
        own.make().unwrap();
        reads_back(&Keep::at(&own, Place::File).unwrap());
        #[cfg(unix)]
        for file in std::fs::read_dir(own.path()).unwrap() {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = file.unwrap().metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
