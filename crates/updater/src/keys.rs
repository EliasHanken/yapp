//! The public keys compiled into the app (ADR-0018 decision 2): the current one, and the
//! next one, so the founder can move to a new key without stranding anyone. Each release
//! after a rotation carries a new next key.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};

/// An ed25519 public key: 32 bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey([u8; 32]);

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", STANDARD.encode(self.0))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("an ed25519 public key is 32 bytes in base64")]
pub struct PublicKeyError;

impl PublicKey {
    /// A key as base64 (standard alphabet, padded), as the release side prints it.
    pub fn from_base64(text: &str) -> Result<PublicKey, PublicKeyError> {
        let raw = STANDARD.decode(text.trim()).map_err(|_| PublicKeyError)?;
        raw.try_into().map(PublicKey).map_err(|_| PublicKeyError)
    }

    fn signed(&self, bytes: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ED25519, self.0)
            .verify(bytes, signature)
            .is_ok()
    }
}

/// The keys an update may be signed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedKeys {
    current: PublicKey,
    next: Option<PublicKey>,
}

impl TrustedKeys {
    pub fn new(current: PublicKey, next: Option<PublicKey>) -> TrustedKeys {
        TrustedKeys { current, next }
    }

    /// Whether `signature` over `bytes` is by one of these keys.
    pub(crate) fn signed(&self, bytes: &[u8], signature: &[u8]) -> bool {
        self.current.signed(bytes, signature)
            || self.next.is_some_and(|k| k.signed(bytes, signature))
    }
}
