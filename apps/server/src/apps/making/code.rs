//! The code that links a computer: short enough to read out, with no two characters that look
//! or sound the same.

use crate::error::AppError;
use crate::two_factor::Key;

/// No I, L, O or U, and no 0 or 1.
const LETTERS: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 30^8 is over 650 billion: with [`crate::app::Config::link_codes_per_ip`] and ten minutes,
/// too many to guess.
const LENGTH: usize = 8;

/// A code, as it's kept: capital letters and digits only.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Code([u8; LENGTH]);

impl Code {
    pub fn random() -> Result<Code, AppError> {
        let mut code = [0; LENGTH];
        let mut at = 0;
        while at < LENGTH {
            let mut bytes = [0; LENGTH * 2];
            getrandom::fill(&mut bytes)
                .map_err(|e| AppError::Internal(anyhow::anyhow!("os rng failed: {e}")))?;
            // Past the last whole round of the letters, the first ones would come up more often.
            let even = bytes.iter().filter(|b| usize::from(**b) < 256 / 30 * 30);
            for (place, byte) in code[at..].iter_mut().zip(even) {
                *place = LETTERS[usize::from(*byte) % LETTERS.len()];
                at += 1;
            }
        }
        Ok(Code(code))
    }

    /// What someone typed or pasted. Small letters, spaces and dashes don't matter.
    pub fn parse(typed: &str) -> Option<Code> {
        let mut letters = typed
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| u8::try_from(c.to_ascii_uppercase()).ok());
        let mut code = [0; LENGTH];
        for place in &mut code {
            *place = letters.next()?.filter(|c| LETTERS.contains(c))?;
        }
        letters.next().is_none().then_some(Code(code))
    }

    /// As people read it: `K7QM-4M2B`.
    pub fn shown(&self) -> String {
        let (first, second) = self.0.split_at(LENGTH / 2);
        [first, b"-", second]
            .concat()
            .into_iter()
            .map(char::from)
            .collect()
    }

    /// What the database keeps of it.
    pub fn fingerprint(&self, key: &Key) -> Vec<u8> {
        key.fingerprint("app link code", &self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_back_however_its_typed() {
        for _ in 0..200 {
            let code = Code::random().unwrap();
            let shown = code.shown();
            assert_eq!(shown.len(), LENGTH + 1);
            assert!(Code::parse(&shown) == Some(code.clone()), "{shown}");
            let sloppy = format!(" {} ", shown.to_lowercase().replace('-', " - "));
            assert!(Code::parse(&sloppy) == Some(code), "{sloppy}");
        }
    }

    #[test]
    fn whatever_else_is_no_code() {
        for typed in [
            "",
            "K7QM",
            "K7QM-4M2",
            "K7QM-4M2BB",
            "K7QM-4M20",
            "K7QM-4M2ß",
            "K7QM-4M2\0",
            "ĲĲĲĲ-ĲĲĲĲ",
        ] {
            assert!(Code::parse(typed).is_none(), "{typed:?}");
        }
    }

    #[test]
    fn a_fingerprint_is_the_servers_own() {
        let code = Code::parse("K7QM-4M2B").unwrap();
        let (one, other) = (Key::random().unwrap(), Key::random().unwrap());
        assert_eq!(code.fingerprint(&one), code.fingerprint(&one));
        assert_ne!(code.fingerprint(&one), code.fingerprint(&other));
        assert_ne!(
            code.fingerprint(&one),
            one.fingerprint("something else", b"K7QM4M2B")
        );
    }
}
