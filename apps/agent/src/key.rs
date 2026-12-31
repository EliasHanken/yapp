//! The agent's own key pair, made at this computer when it's connected, and what people compare of
//! a key: its fingerprint. The agent will sign with it what it says and asks. Nothing does so yet.

use std::fmt;
use std::str::FromStr;

use anyhow::{Result, anyhow};
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _};

/// 80 bits: too many to try for another key with the same.
const BYTES: usize = 10;
/// The letters and figures of RFC 4648's base32, five bits each.
const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const SIGNS: usize = BYTES * 8 / 5;
const ED25519: &str = "ed25519";

/// The beginning of a key's SHA-256, as `ABCD-EFGH-IJKL-MNOP`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; BYTES]);

impl Fingerprint {
    /// That of `public`, the bytes of a public key of this `kind`.
    pub fn of(kind: &str, public: &[u8]) -> Fingerprint {
        let all = [b"yapp/key-fingerprint/1\0", kind.as_bytes(), b"\0", public].concat();
        let mut begins = [0; BYTES];
        begins.copy_from_slice(&digest(&SHA256, &all).as_ref()[..BYTES]);
        Fingerprint(begins)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bits = self
            .0
            .iter()
            .fold(0_u128, |all, b| all << 8 | u128::from(*b));
        for n in 0..SIGNS {
            if n > 0 && n % 4 == 0 {
                f.write_str("-")?;
            }
            let five = bits >> (5 * (SIGNS - 1 - n)) & 31;
            write!(f, "{}", char::from(LETTERS[five as usize]))?;
        }
        Ok(())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Fingerprint {
    type Err = anyhow::Error;

    fn from_str(said: &str) -> Result<Fingerprint> {
        let signs: Vec<u8> = said.bytes().filter(|c| *c != b'-').collect();
        let five = |c: &u8| {
            let c = c.to_ascii_uppercase();
            LETTERS.iter().position(|letter| *letter == c)
        };
        let bits = (signs.len() == SIGNS).then_some(0_u128);
        let bits = bits.and_then(|none| {
            let mut signs = signs.iter();
            signs.try_fold(none, |all, c| Some(all << 5 | five(c)? as u128))
        });
        let bits = bits.ok_or_else(|| anyhow!("That isn't a key's fingerprint"))?;
        let mut begins = [0; BYTES];
        begins.copy_from_slice(&bits.to_be_bytes()[16 - BYTES..]);
        Ok(Fingerprint(begins))
    }
}

/// The agent's key pair. The secret half is never shown.
pub struct KeyPair {
    /// As it's kept, in PKCS #8.
    kept: Vec<u8>,
    pair: Ed25519KeyPair,
}

impl KeyPair {
    pub fn new() -> Result<KeyPair> {
        let kept = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new());
        let kept = kept.map_err(|_| anyhow!("This computer can't make a key"))?;
        KeyPair::read(kept.as_ref())
    }

    /// The one that was kept.
    pub fn read(kept: &[u8]) -> Result<KeyPair> {
        let pair = Ed25519KeyPair::from_pkcs8(kept);
        let pair = pair.map_err(|_| anyhow!("The agent's key can't be read. Connect it anew"))?;
        Ok(KeyPair {
            kept: kept.to_vec(),
            pair,
        })
    }

    pub fn kept(&self) -> &[u8] {
        &self.kept
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(ED25519, self.pair.public_key().as_ref())
    }
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyPair({})", self.fingerprint())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_reads_back_and_is_the_keys_own() {
        let one = Fingerprint::of("ed25519", b"one");
        let shown = one.to_string();
        assert_eq!(shown.len(), SIGNS + 3);
        assert_eq!(shown.parse::<Fingerprint>().unwrap(), one);
        let small = shown.to_lowercase().replace('-', "");
        assert_eq!(small.parse::<Fingerprint>().unwrap(), one);
        assert_ne!(Fingerprint::of("ed25519", b"two"), one);
        // The same bytes as another kind of key are another key.
        assert_ne!(Fingerprint::of("p256", b"one"), one);
        for not in ["", "ABCD", &shown[1..], &shown.replace(&shown[..1], "1")] {
            assert!(not.parse::<Fingerprint>().is_err(), "{not}");
        }
    }

    /// Whoever compares it elsewhere has to come to the same.
    #[test]
    fn a_fingerprint_is_made_like_this() {
        let bits = Fingerprint([0, 0, 0, 0, 0, 0, 0, 0, 0, 31]);
        assert_eq!(bits.to_string(), "AAAA-AAAA-AAAA-AAA7");
        let bits = Fingerprint([0xf8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(bits.to_string(), "7AAA-AAAA-AAAA-AAAA");
    }

    #[test]
    fn a_key_is_its_own_and_reads_back() {
        let (one, two) = (KeyPair::new().unwrap(), KeyPair::new().unwrap());
        assert_ne!(one.fingerprint(), two.fingerprint());
        let again = KeyPair::read(one.kept()).unwrap();
        assert_eq!(again.fingerprint(), one.fingerprint());
        assert_eq!(
            format!("{one:?}"),
            format!("KeyPair({})", one.fingerprint())
        );
        assert!(KeyPair::read(b"no key").is_err());
    }
}
