//! The bot's settings: a file that only its owner writes.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Where the songs are, from the settings' own folder on.
    pub folder: Option<PathBuf>,
    /// The voice room whose music the page shows, while everybody in the community sees that room.
    pub room: Option<String>,
    #[serde(default)]
    pub stations: Vec<Station>,
}

/// A radio station.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Station {
    pub name: String,
    pub address: String,
    /// It's in the owner's own network. Any other is only looked for on the internet.
    #[serde(default)]
    pub at_home: bool,
}

/// Without the address, which can hold a key or a password.
impl fmt::Debug for Station {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (f.debug_struct("Station").field("name", &self.name)).finish_non_exhaustive()
    }
}

impl Settings {
    pub fn read(path: &Path) -> Result<Settings> {
        let text = std::fs::read_to_string(path);
        let text = text.with_context(|| format!("can't read {}", path.display()))?;
        let mut settings = Settings::from_toml(&text)?;
        if let Some(folder) = &mut settings.folder {
            *folder = path.parent().unwrap_or(Path::new("")).join(&*folder);
        }
        Ok(settings)
    }

    fn from_toml(text: &str) -> Result<Settings> {
        let settings: Settings = toml::from_str(text).map_err(|e| wrong(text, &e))?;
        for station in &settings.stations {
            ensure!(!station.name.trim().is_empty(), "a station needs a name");
            crate::radio::address(&station.address)
                .with_context(|| format!("the address of {}", station.name))?;
        }
        Ok(settings)
    }
}

/// Where the file is wrong. Not the line itself, as the library would show it: an address with a
/// key may stand there.
fn wrong(text: &str, e: &toml::de::Error) -> anyhow::Error {
    let line = e.span().and_then(|span| text.get(..span.start));
    let line = line.map_or(1, |before| before.matches('\n').count() + 1);
    match e.message() {
        why if why.contains("://") => anyhow!("line {line} isn't right"),
        why => anyhow!("line {line}: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_that_comes_with_it_is_right() {
        let settings = Settings::from_toml(include_str!("../music.toml")).unwrap();
        assert_eq!(settings.folder, Some("songs".into()));
    }

    #[test]
    fn a_mistake_in_the_file_is_told_without_the_address() {
        let key = "never-printed-2d9a";
        for text in [
            format!("[[stations]]\nname = \"A\"\naddress = https://radio.example/{key}"),
            format!("[[stations]]\nname = \"A\"\naddress = \"https://radio.example/{key}"),
            format!("[[stations]]\nname = \"A\"\naddress = \"ftp://radio.example/{key}\""),
            format!("[[stations]]\nname = \"A\"\nat_home = \"https://radio.example/{key}\""),
        ] {
            let told = format!("{:#} {0:?}", Settings::from_toml(&text).unwrap_err());
            assert!(!told.contains(key), "{told}");
        }
    }

    #[test]
    fn a_station_needs_a_web_address() {
        let of = |address: &str| {
            let text = format!("[[stations]]\nname = \"A\"\naddress = \"{address}\"");
            Settings::from_toml(&text)
        };
        assert!(of("https://radio.example/a.mp3").is_ok());
        for wrong in ["file:///etc/passwd", "radio", "ftp://radio.example/a"] {
            assert!(of(wrong).is_err(), "{wrong}");
        }
    }
}
