//! Which key, with what held beside it, and for how long.

use std::fmt;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

/// Longer than any row of the trial needs.
const LONGEST: u64 = 30 * 60;

/// An F-key by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key(u8);

impl Key {
    /// "F8". F12 is the debugger's (RegisterHotKey's documentation).
    pub fn named(name: &str) -> Result<Key> {
        let number = name.strip_prefix(['f', 'F']).and_then(|n| n.parse().ok());
        match number {
            Some(12) => bail!("Windows keeps F12 for debuggers. Pick another."),
            Some(number @ 1..=24) => Ok(Key(number)),
            _ => bail!("{name:?} isn't a key from F1 to F24."),
        }
    }

    /// Windows' number for it.
    pub fn code(self) -> u16 {
        const VK_F1: u16 = 0x70;
        VK_F1 + u16::from(self.0) - 1
    }

    /// What may be held beside it. People run with Shift held, and a hot key belongs to an
    /// exact combination. Alt+F4 stays what closes a window.
    pub fn mixes(self) -> impl Iterator<Item = Mix> {
        (0..8)
            .map(Mix)
            .filter(move |mix| !(self.0 == 4 && mix.alt()))
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "F{}", self.0)
    }
}

/// Shift, Ctrl and Alt held or not, in RegisterHotKey's bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mix(u8);

impl Mix {
    pub const ALONE: Mix = Mix(0);

    /// From the number the hot key was given.
    pub fn numbered(id: usize) -> Option<Mix> {
        u8::try_from(id).ok().filter(|id| *id < 8).map(Mix)
    }

    pub fn number(self) -> i32 {
        self.0.into()
    }

    pub fn bits(self) -> u32 {
        self.0.into()
    }

    fn alt(self) -> bool {
        self.0 & 1 != 0
    }
}

impl fmt::Display for Mix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [(4, "Shift"), (2, "Ctrl"), (1, "Alt")];
        let held: Vec<_> = (names.iter())
            .filter(|(bit, _)| self.0 & bit != 0)
            .map(|(_, name)| *name)
            .collect();
        match held.is_empty() {
            true => f.write_str("alone"),
            false => write!(f, "with {}", held.join("+")),
        }
    }
}

/// What was asked for on the command line.
#[derive(Debug, PartialEq, Eq)]
pub struct Asked {
    pub key: Key,
    pub lasts: Duration,
    /// The tester's own words for what they try, for the log.
    pub note: String,
}

impl Asked {
    pub fn read(args: impl IntoIterator<Item = String>) -> Result<Asked> {
        let mut asked = Asked {
            key: Key(8),
            lasts: Duration::from_secs(120),
            note: "no note".to_owned(),
        };
        let mut args = args.into_iter();
        while let Some(name) = args.next() {
            let value = args
                .next()
                .with_context(|| format!("{name} needs a value"))?;
            match name.as_str() {
                "--key" => asked.key = Key::named(&value)?,
                "--seconds" => match value.parse() {
                    Ok(seconds @ 1..=LONGEST) => asked.lasts = Duration::from_secs(seconds),
                    _ => bail!("--seconds takes 1 to {LONGEST}, not {value:?}"),
                },
                "--note" => asked.note = value,
                _ => bail!("{name:?} isn't known. Use --key F8 --seconds 120 --note \"...\""),
            }
        }
        Ok(asked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Asked> {
        Asked::read(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn only_f_keys_are_taken_and_not_the_debuggers() {
        assert_eq!(Key::named("F1").unwrap().code(), 0x70);
        assert_eq!(Key::named("f8").unwrap().code(), 0x77);
        assert_eq!(Key::named("F24").unwrap().code(), 0x87);
        for name in ["F12", "F0", "F25", "F", "a", "", "8", "Space"] {
            assert!(Key::named(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_key_is_taken_with_every_mix_of_shift_ctrl_and_alt() {
        let mixes: Vec<_> = Key(8).mixes().collect();
        assert_eq!(mixes.len(), 8);
        assert_eq!(mixes[0], Mix::ALONE);
        for mix in mixes {
            assert_eq!(Mix::numbered(mix.number() as usize), Some(mix));
        }
        assert_eq!(Mix::numbered(8), None);
        assert_eq!(Mix(0).to_string(), "alone");
        assert_eq!(Mix(4).to_string(), "with Shift");
        assert_eq!(Mix(7).to_string(), "with Shift+Ctrl+Alt");
    }

    #[test]
    fn alt_f4_still_closes_a_window() {
        let mixes: Vec<_> = Key(4).mixes().map(|mix| mix.to_string()).collect();
        assert_eq!(
            mixes,
            ["alone", "with Ctrl", "with Shift", "with Shift+Ctrl"]
        );
    }

    #[test]
    fn it_always_has_an_end() {
        assert_eq!(read(&[]).unwrap().lasts, Duration::from_secs(120));
        let asked = read(&["--key", "F9", "--seconds", "5", "--note", "windowed"]).unwrap();
        assert_eq!(asked.key, Key(9));
        assert_eq!(asked.lasts, Duration::from_secs(5));
        assert_eq!(asked.note, "windowed");
        for wrong in ["0", "-1", "1801", "forever"] {
            assert!(read(&["--seconds", wrong]).is_err(), "{wrong:?}");
        }
        assert!(read(&["--key"]).is_err());
        assert!(read(&["--what", "1"]).is_err());
    }
}
