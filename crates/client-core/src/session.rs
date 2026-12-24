//! The saved session: one per server origin, kept either in a user-only file or in a
//! credential store (the OS keychain in the desktop app).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use keyring_core::{CredentialStore, Entry};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use yapp_protocol::http::UserDto;

use crate::error::{ClientError, Result};

/// Credential-store service name; the account is the server origin.
const SERVICE: &str = "YAPP";

/// What a client needs to resume without asking for the password. Deliberately not
/// `Debug`: it holds the bearer token.
#[derive(Serialize, Deserialize)]
pub(crate) struct SavedSession {
    pub(crate) token: String,
    pub(crate) user: UserDto,
    #[serde(with = "time::serde::rfc3339")]
    pub(crate) expires_at: OffsetDateTime,
    /// Signed up, but the recovery codes shown then weren't confirmed as saved: the app
    /// asks for new ones until they are. Saved with the session, so quitting before
    /// saving them is remembered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) recovery_codes_unsaved: bool,
}

/// Where a client keeps its saved session.
#[derive(Clone)]
pub enum TokenStore {
    /// `session.token` next to the cache, readable by the user only (CLI, tests).
    File,
    /// A credential store: the OS keychain ([`TokenStore::os_keychain`]) or, in tests,
    /// `keyring_core::mock`.
    Credentials(Arc<CredentialStore>),
}

impl TokenStore {
    /// The platform's keychain: macOS Keychain, Windows Credential Manager, or the
    /// Secret Service on Linux.
    pub fn os_keychain() -> Result<TokenStore> {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new();
        #[cfg(target_os = "windows")]
        let store = windows_native_keyring_store::Store::new();
        #[cfg(target_os = "linux")]
        let store = zbus_secret_service_keyring_store::Store::new();
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let store: keyring_core::Result<Arc<CredentialStore>> = Err(
            keyring_core::Error::NotSupportedByStore("no keychain on this platform".into()),
        );
        let store: Arc<CredentialStore> = store.map_err(keychain_error)?;
        Ok(TokenStore::Credentials(store))
    }
}

impl std::fmt::Debug for TokenStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenStore::File => f.write_str("File"),
            TokenStore::Credentials(store) => write!(f, "Credentials({})", store.vendor()),
        }
    }
}

fn keychain_error(e: keyring_core::Error) -> ClientError {
    ClientError::Keychain(e.to_string())
}

/// The saved-session slot for one server origin.
pub(crate) enum SessionStorage {
    File(PathBuf),
    Credentials {
        store: Arc<CredentialStore>,
        account: String,
    },
}

impl SessionStorage {
    /// `file` is where the [`TokenStore::File`] backend keeps it; `origin` names the
    /// credential-store entry.
    pub(crate) fn new(store: &TokenStore, file: PathBuf, origin: &url::Url) -> SessionStorage {
        match store {
            TokenStore::File => SessionStorage::File(file),
            TokenStore::Credentials(store) => SessionStorage::Credentials {
                store: store.clone(),
                account: origin.origin().ascii_serialization(),
            },
        }
    }

    fn entry(store: &Arc<CredentialStore>, account: &str) -> Result<Entry> {
        Entry::new_in_store(store, SERVICE, account).map_err(keychain_error)
    }

    pub(crate) fn save(&self, session: &SavedSession) -> Result<()> {
        let json = serde_json::to_vec(session).map_err(|e| ClientError::Corrupt(e.to_string()))?;
        match self {
            SessionStorage::File(path) => save_file(path, &json),
            SessionStorage::Credentials { store, account } => Self::entry(store, account)?
                .set_secret(&json)
                .map_err(keychain_error),
        }
    }

    /// The saved session, or `None` if there is none.
    pub(crate) fn load(&self) -> Result<Option<SavedSession>> {
        let bytes = match self {
            SessionStorage::File(path) => match std::fs::read(path) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            },
            SessionStorage::Credentials { store, account } => {
                match Self::entry(store, account)?.get_secret() {
                    Ok(b) => b,
                    Err(keyring_core::Error::NoEntry) => return Ok(None),
                    Err(e) => return Err(keychain_error(e)),
                }
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| ClientError::Corrupt("unreadable saved session".into()))
    }

    /// The same, with a corrupt one as none: it's no use to anyone.
    pub(crate) fn load_unless_corrupt(&self) -> Result<Option<SavedSession>> {
        match self.load() {
            Err(ClientError::Corrupt(_)) => Ok(None),
            saved => saved,
        }
    }

    /// Forget the saved session. Missing is fine.
    pub(crate) fn delete(&self) -> Result<()> {
        match self {
            SessionStorage::File(path) => match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            },
            SessionStorage::Credentials { store, account } => {
                match Self::entry(store, account)?.delete_credential() {
                    Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
                    Err(e) => Err(keychain_error(e)),
                }
            }
        }
    }
}

/// Write atomically with user-only permissions (dir 0700, file 0600 on Unix).
pub(crate) fn save_file(path: &Path, json: &[u8]) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    save_file_by_way_of(&tmp, path, json)
}

/// The same by way of `tmp`, a new file beside it. A save that fails leaves none.
pub(crate) fn save_file_by_way_of(tmp: &Path, path: &Path, json: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let saved = write_new(tmp, json).and_then(|()| std::fs::rename(tmp, path));
    if saved.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    Ok(saved?)
}

/// Make `dir`, for this user only, unless it's there.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        b.mode(0o700);
    }
    b.create(dir)
}

fn write_new(path: &Path, json: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(json)?;
    f.sync_all()
}
