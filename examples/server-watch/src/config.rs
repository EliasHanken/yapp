//! What to look at, how often, and who may say where it's shown: `server-watch.toml`.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;

/// See `server-watch.toml` beside this crate, which explains each of these.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub every: u32,
    pub admins: Vec<String>,
    pub watch: Vec<Thing>,
}

/// One thing to look at, with a message of its own.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thing {
    /// Names it in `/watch` and in the bot's storage: small letters, digits and `-`.
    pub id: String,
    pub name: String,
    pub command: Option<Vec<String>>,
    pub url: Option<String>,
    #[serde(default)]
    pub tell: Vec<String>,
}

impl Config {
    pub fn read(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path);
        let text = text.with_context(|| format!("can't read {}", path.display()))?;
        Config::from_toml(&text).with_context(|| path.display().to_string())
    }

    pub fn from_toml(text: &str) -> Result<Config> {
        let config: Config = toml::from_str(text)?;
        ensure!(config.every >= 1, "every is at least a second");
        ensure!(!config.watch.is_empty(), "there's nothing to watch");
        let mut ids = HashSet::new();
        for thing in &config.watch {
            let id = &thing.id;
            let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
            ensure!(
                (1..=40).contains(&id.len()) && id.chars().all(fits),
                "the id {id:?} should be 1 to 40 small letters, digits and -"
            );
            ensure!(ids.insert(id), "two things are called {id}");
            let named = (1..=60).contains(&thing.name.chars().count());
            ensure!(named, "{id}: a name has 1 to 60 characters");
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn the_file_people_copy_is_a_good_one() {
        let config = Config::from_toml(include_str!("../server-watch.toml")).unwrap();
        assert_eq!(config.watch.len(), 2);
        assert_eq!(config.watch[0].tell, ["mira"]);
    }

    #[test]
    fn a_config_that_cannot_work_says_why() {
        let with = |rest: &str| {
            let text = format!("every = 30\nadmins = []\n{rest}");
            format!("{:#}", Config::from_toml(&text).unwrap_err())
        };
        assert!(with("watch = []").contains("nothing to watch"));
        let thing = "[[watch]]\nid = \"a\"\nname = \"A\"\nurl = \"http://a\"\n";
        assert!(with(&thing.repeat(2)).contains("two things are called a"));
        assert!(with(&thing.replace("\"a\"", "\"A b\"")).contains("small letters"));
        assert!(with(&thing.replace("url", "adress")).contains("adress"));
    }
}
