//! TOTP secrets at rest: sealed with XChaCha20-Poly1305 under a 32-byte key that lives
//! in a file, never in the database, with the account's id as associated data. A dump of
//! the database alone reads no secret, and a sealed secret moved to another account's row
//! doesn't open.

use std::path::Path;

use anyhow::Context as _;
use chacha20poly1305::aead::{Aead as _, Payload};
use chacha20poly1305::{KeyInit as _, XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use yapp_domain::UserId;

/// Bytes in the key.
pub const KEY_BYTES: usize = 32;
/// Bytes in a nonce: XChaCha's 192 bits, so random nonces never repeat in practice.
pub const NONCE_BYTES: usize = 24;
/// The key file's name in the data directory, unless `--two-factor-key-file` says.
pub const KEY_FILE: &str = "two-factor.key";

/// The server's key for TOTP secrets. Its `Debug` shows nothing of it.
#[derive(Clone)]
pub struct Key([u8; KEY_BYTES]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(<redacted>)")
    }
}

/// A secret as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub ciphertext: Vec<u8>,
    pub nonce: [u8; NONCE_BYTES],
}

impl Key {
    /// A key from the OS's random numbers: for tests, and for a key file made now.
    pub fn random() -> anyhow::Result<Key> {
        let mut key = [0u8; KEY_BYTES];
        getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
        Ok(Key(key))
    }

    /// Seal `secret` for `user`'s row, under a new random nonce.
    pub fn seal(&self, user: UserId, secret: &[u8]) -> anyhow::Result<Sealed> {
        self.seal_for(user.as_uuid().as_bytes(), secret)
    }

    /// Open `user`'s sealed secret. Fails if it was sealed for someone else, changed, or
    /// sealed under another key.
    pub fn open(&self, user: UserId, sealed: &Sealed) -> anyhow::Result<Vec<u8>> {
        self.open_for(user.as_uuid().as_bytes(), sealed)
            .map_err(|_| {
                anyhow::anyhow!(
                    "user {user}'s two-step secret doesn't open: is the two-factor key file \
                 the one it was sealed with?"
                )
            })
    }

    /// Seal another kind of secret, bound to `aad`: what it belongs to, with a prefix
    /// of its own (`webhook:<id>`), so it never opens as a two-step secret or anything
    /// else's.
    pub fn seal_for(&self, aad: &[u8], secret: &[u8]) -> anyhow::Result<Sealed> {
        let mut nonce = [0u8; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
        let payload = Payload { msg: secret, aad };
        let ciphertext = self
            .cipher()
            .encrypt(&XNonce::from(nonce), payload)
            .map_err(|_| anyhow::anyhow!("sealing a secret failed"))?;
        Ok(Sealed { ciphertext, nonce })
    }

    /// A fingerprint of a `secret` too short for a plain hash: without this key, a dump of the
    /// database can't be tried against every one there is. `what` it is keeps one kind's
    /// apart from another's.
    pub fn fingerprint(&self, what: &str, secret: &[u8]) -> Vec<u8> {
        #[allow(clippy::expect_used)] // HMAC takes a key of any length.
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC takes any key length");
        for part in [what.as_bytes(), &[0], secret] {
            mac.update(part);
        }
        mac.finalize().into_bytes().to_vec()
    }

    /// Open what [`Self::seal_for`] sealed for `aad`.
    pub fn open_for(&self, aad: &[u8], sealed: &Sealed) -> anyhow::Result<Vec<u8>> {
        let payload = Payload {
            msg: &sealed.ciphertext,
            aad,
        };
        self.cipher()
            .decrypt(&XNonce::from(sealed.nonce), payload)
            .map_err(|_| {
                anyhow::anyhow!(
                    "a sealed secret doesn't open: is the key file the one it was sealed with?"
                )
            })
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&self.0.into())
    }
}

/// The key in `path`, made there (32 random bytes, readable only by this user) if
/// there's no file yet. Refuses a file of the wrong length, and on Unix one that others
/// may read.
pub fn load_or_create(path: &Path) -> anyhow::Result<Key> {
    match std::fs::metadata(path) {
        Ok(_) => read(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match create(path) {
            Ok(key) => {
                tracing::warn!(
                    path = %path.display(),
                    "made a new two-step sign-in key: back it up apart from the database \
                     (without it, accounts with two-step sign-in can't sign in)"
                );
                Ok(key)
            }
            // Another process made it first.
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                read(path)
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn read(path: &Path) -> anyhow::Result<Key> {
    let shown = path.display();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(path)
            .with_context(|| format!("reading {shown}"))?
            .permissions()
            .mode();
        anyhow::ensure!(
            mode & 0o077 == 0,
            "the two-factor key file {shown} may be read or changed by others \
             (mode {:o}): chmod 600 {shown}",
            mode & 0o777
        );
    }
    let bytes = std::fs::read(path).with_context(|| format!("reading {shown}"))?;
    let len = bytes.len();
    let key: [u8; KEY_BYTES] = bytes.try_into().map_err(|_| {
        anyhow::anyhow!("the two-factor key file {shown} must be {KEY_BYTES} bytes, not {len}")
    })?;
    Ok(Key(key))
}

/// A new key file at `path`, failing with an `io::Error` of `AlreadyExists` if there's one.
fn create(path: &Path) -> anyhow::Result<Key> {
    use std::io::Write as _;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("making the folder for {}", path.display()))?;
    }
    let key = Key::random()?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    // Errors stay `io::Error`s, so a file made meanwhile is told apart.
    let mut file = options.open(path)?;
    file.write_all(&key.0)?;
    file.sync_all()?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_secret_opens_for_its_account_only() {
        let key = Key::random().unwrap();
        let dana = UserId::new();
        let sealed = key.seal(dana, b"twenty bytes secret!").unwrap();
        assert_eq!(key.open(dana, &sealed).unwrap(), b"twenty bytes secret!");
        assert!(!sealed.ciphertext.windows(6).any(|w| w == b"twenty"));
        assert!(key.open(UserId::new(), &sealed).is_err(), "another account");
        assert!(
            Key::random().unwrap().open(dana, &sealed).is_err(),
            "another key"
        );
        let mut changed = sealed.clone();
        changed.ciphertext[0] ^= 1;
        assert!(key.open(dana, &changed).is_err(), "changed");
    }

    #[test]
    fn a_secret_sealed_for_something_else_opens_only_for_it() {
        let key = Key::random().unwrap();
        let hook = uuid::Uuid::now_v7();
        let aad = [b"webhook:".as_slice(), hook.as_bytes()].concat();
        let sealed = key.seal_for(&aad, b"github secret").unwrap();
        assert_eq!(key.open_for(&aad, &sealed).unwrap(), b"github secret");
        assert!(key.open_for(b"webhook:other", &sealed).is_err());
        // Never as a two-step secret, even for an account with the same id.
        assert!(key.open(UserId::from_uuid(hook), &sealed).is_err());
    }

    #[test]
    fn each_seal_takes_a_new_nonce() {
        let key = Key::random().unwrap();
        let dana = UserId::new();
        let a = key.seal(dana, b"same").unwrap();
        let b = key.seal(dana, b"same").unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.ciphertext, b.ciphertext);
    }

    #[test]
    fn debug_shows_nothing_of_the_key() {
        let key = Key([7u8; KEY_BYTES]);
        assert_eq!(format!("{key:?}"), "Key(<redacted>)");
    }

    #[test]
    fn the_key_file_is_made_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join(KEY_FILE);
        let made = load_or_create(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), KEY_BYTES as u64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        }
        let read = load_or_create(&path).unwrap();
        let dana = UserId::new();
        let sealed = made.seal(dana, b"secret").unwrap();
        assert_eq!(read.open(dana, &sealed).unwrap(), b"secret", "same key");
    }

    #[test]
    fn a_key_file_of_the_wrong_length_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(KEY_FILE);
        write_private(&path, &[1u8; 31]);
        let err = load_or_create(&path).unwrap_err().to_string();
        assert!(err.contains("32 bytes"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), [1u8; 31], "left as it was");
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_others_may_read_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(KEY_FILE);
        write_private(&path, &[1u8; KEY_BYTES]);
        for mode in [0o640, 0o604, 0o660] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            let err = load_or_create(&path).unwrap_err().to_string();
            assert!(err.contains("chmod 600"), "{mode:o}: {err}");
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(
            load_or_create(&path).is_ok(),
            "read-only for its owner is fine"
        );
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}
