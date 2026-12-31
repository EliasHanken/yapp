//! The three keys. The device's own (P-256) is in a chip and never here: this crate gives out
//! the bytes to sign and takes the signature. The day's key and the agent's are ed25519.
//!
//! Neither kind of signature can be turned into a second valid one for the same bytes. For
//! ed25519, ring refuses an S that isn't below the group's order and compares R as bytes. For
//! P-256, of the two values of S that are always both valid only the lower is taken.

use p256::ecdsa::Signature as P256Signature;
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey,
};
use zeroize::Zeroizing;

use crate::bytes::SIGNATURE_BYTES;
use crate::place::{hash_type, sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a device's key is 65 bytes: a 4, then x and y")]
pub struct BadKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this isn't a P-256 signature")]
pub struct BadSignature;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the random bytes for a key are all zeros: they weren't filled")]
pub struct EmptySecret;

hash_type!(
    /// Names an agent's public key.
    AgentKeyFingerprint
);
hash_type!(
    /// Names a day's public key.
    DayKeyId
);
hash_type!(
    /// Names a device's public key.
    DeviceKeyFingerprint
);

/// An ed25519 secret. On the heap, so that moving it leaves no copy behind, and wiped when
/// it's dropped. ring's own form of the key isn't wiped by ring, so it's made for each
/// signature and lives no longer than that.
struct Secret(Box<Zeroizing<[u8; 32]>>);

impl Secret {
    fn new(random: &[u8; 32]) -> Result<Secret, EmptySecret> {
        if random == &[0; 32] {
            return Err(EmptySecret);
        }
        let mut secret = Box::new(Zeroizing::new([0_u8; 32]));
        secret.copy_from_slice(random);
        Ok(Secret(secret))
    }

    fn pair(&self) -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(self.0.as_slice())
            .expect("any 32 bytes are an ed25519 seed")
    }

    fn public(&self) -> [u8; 32] {
        let mut public = [0; 32];
        public.copy_from_slice(self.pair().public_key().as_ref());
        public
    }

    fn sign(&self, bytes: &[u8]) -> [u8; SIGNATURE_BYTES] {
        let mut signature = [0; SIGNATURE_BYTES];
        signature.copy_from_slice(self.pair().sign(bytes).as_ref());
        signature
    }
}

macro_rules! ed25519_keys {
    (
        $(#[$secret_meta:meta])* $secret:ident,
        $(#[$public_meta:meta])* $public:ident,
        $(#[$name_meta:meta])* $name_it:ident -> $name:ident, $domain:literal
    ) => {
        $(#[$secret_meta])*
        ///
        /// It has no `Debug` and can't be cloned or read back, so that it stays out of logs.
        pub struct $secret(Secret);

        impl $secret {
            /// From 32 bytes of the system's secure randomness. The caller wipes its own copy.
            /// All zeros are refused: that's a buffer nobody filled.
            pub fn from_random(random: &[u8; 32]) -> Result<$secret, EmptySecret> {
                Secret::new(random).map($secret)
            }

            pub fn public(&self) -> $public {
                $public(self.0.public())
            }

            pub(crate) fn sign(&self, bytes: &[u8]) -> [u8; SIGNATURE_BYTES] {
                self.0.sign(bytes)
            }
        }

        $(#[$public_meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $public([u8; 32]);

        impl $public {
            pub const fn from_bytes(key: [u8; 32]) -> $public {
                $public(key)
            }

            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            $(#[$name_meta])*
            pub fn $name_it(&self) -> $name {
                $name::from_bytes(sha256(&[$domain.as_slice(), &self.0].concat()))
            }

            pub(crate) fn signed(&self, bytes: &[u8], signature: &[u8; SIGNATURE_BYTES]) -> bool {
                UnparsedPublicKey::new(&ED25519, self.0)
                    .verify(bytes, signature)
                    .is_ok()
            }
        }
    };
}

ed25519_keys!(
    /// The day's secret key, in the app's memory only. Drop it when the screen locks, at sleep,
    /// at sign-out and when the app quits.
    DayKey,
    /// The day's public key, which a certificate vouches for.
    DayPublicKey,
    /// What an order names the key by.
    id -> DayKeyId, b"yapp/day-key/1\0"
);
ed25519_keys!(
    /// The agent's secret key, which stays on its computer.
    AgentKey,
    /// The agent's public key. The app keeps it from when the agent was connected.
    AgentPublicKey,
    /// What an order names the agent's key by.
    fingerprint -> AgentKeyFingerprint, b"yapp/agent-key/1\0"
);

/// The public half of the key in a device's chip. The agent's computer keeps it from when it
/// was connected.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DevicePublicKey([u8; 65]);

impl std::fmt::Debug for DevicePublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.fingerprint().fmt(f)
    }
}

impl DevicePublicKey {
    /// From the uncompressed X9.63 form, `04 ‖ x ‖ y`. CryptoKit calls it `x963Representation`;
    /// on Windows it's x and y of the exported key with a 4 before them. That the point is on
    /// the curve is checked with every signature.
    pub fn from_x963(key: &[u8]) -> Result<DevicePublicKey, BadKey> {
        let key: [u8; 65] = key.try_into().map_err(|_| BadKey)?;
        if key[0] != 4 {
            return Err(BadKey);
        }
        Ok(DevicePublicKey(key))
    }

    pub const fn as_x963(&self) -> &[u8; 65] {
        &self.0
    }

    pub fn fingerprint(&self) -> DeviceKeyFingerprint {
        DeviceKeyFingerprint::from_bytes(sha256(
            &[b"yapp/device-key/1\0".as_slice(), &self.0].concat(),
        ))
    }

    /// Whether `signature` (r, then the lower s) over `bytes` is by this key.
    pub(crate) fn signed(&self, bytes: &[u8], signature: &[u8; SIGNATURE_BYTES]) -> bool {
        let lower = P256Signature::from_slice(signature).is_ok_and(|s| s.normalize_s() == s);
        lower
            && UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, self.0)
                .verify(bytes, signature)
                .is_ok()
    }
}

/// A signature by a device's chip, in the one form that travels: r and s, 32 bytes each, with
/// the lower of the two possible s. Chips promise neither, so it's brought to that form here,
/// on the owner's device, and any other form is refused when it's checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceSignature([u8; SIGNATURE_BYTES]);

impl DeviceSignature {
    /// From DER, as macOS's `SecKeyCreateSignature` and CryptoKit's `derRepresentation` give it.
    pub fn from_der(der: &[u8]) -> Result<DeviceSignature, BadSignature> {
        P256Signature::from_der(der)
            .map(DeviceSignature::lower)
            .map_err(|_| BadSignature)
    }

    /// From r and s, 32 bytes each, as Windows's `NCryptSignHash` and CryptoKit's
    /// `rawRepresentation` give it.
    pub fn from_raw(raw: &[u8]) -> Result<DeviceSignature, BadSignature> {
        P256Signature::from_slice(raw)
            .map(DeviceSignature::lower)
            .map_err(|_| BadSignature)
    }

    fn lower(signature: P256Signature) -> DeviceSignature {
        let mut raw = [0; SIGNATURE_BYTES];
        raw.copy_from_slice(signature.normalize_s().to_bytes().as_slice());
        DeviceSignature(raw)
    }

    pub const fn as_bytes(&self) -> &[u8; SIGNATURE_BYTES] {
        &self.0
    }
}
