//! Which machine, what of it, and who may press: a small file beside the bot.

use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;

use crate::state::Id;

/// See `minecraft.toml` or `harbor.toml` beside a bot, which explain each of these.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// What people call it.
    pub name: String,
    /// How to ask the machine ([`crate::Machine::new`]).
    pub command: Vec<String>,
    /// How often to look, in seconds.
    pub every: u16,
    /// The programs it's about.
    pub programs: Vec<Id>,
    /// Its logs that people may follow on the panel, as the machine calls them. Without this
    /// there are none.
    #[serde(default)]
    pub logs: Vec<Id>,
    /// Who may press the buttons, by username.
    pub admins: Vec<String>,
}

impl Settings {
    pub fn read(path: &Path) -> Result<Settings> {
        let text = std::fs::read_to_string(path);
        let text = text.with_context(|| format!("can't read {}", path.display()))?;
        Settings::from_toml(&text).with_context(|| path.display().to_string())
    }

    pub fn from_toml(text: &str) -> Result<Settings> {
        let settings: Settings = toml::from_str(text)?;
        ensure!(settings.every >= 1, "every is at least a second");
        ensure!(!settings.programs.is_empty(), "no programs to look at");
        let named = (1..=60).contains(&settings.name.chars().count());
        ensure!(named, "a name has 1 to 60 characters");
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn settings_that_cannot_work_say_why() {
        let good =
            "name = \"Box\"\ncommand = [\"ask\"]\nevery = 5\nprograms = [\"web\"]\nadmins = []";
        let settings = Settings::from_toml(good).unwrap();
        assert_eq!((settings.programs.len(), settings.logs.len()), (1, 0));
        let with = |from: &str, to: &str| {
            let text = good.replace(from, to);
            format!("{:#}", Settings::from_toml(&text).unwrap_err())
        };
        assert!(with("5", "0").contains("at least a second"));
        assert!(with("[\"web\"]", "[]").contains("no programs"));
        assert!(with("\"web\"", "\"Web 1\"").contains("small letters"));
        assert!(with("Box", "").contains("a name has"));
        assert!(with("admins", "admin").contains("admin"));
    }
}
