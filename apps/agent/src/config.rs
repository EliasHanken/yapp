//! `agent.toml`, beside the token and never in the project: what the owner decided at this
//! computer. Nothing from YAPP changes it.

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow};
use serde::{Deserialize, Serialize};
use url::Url;
use yapp_domain::{ChannelId, UserId};

use crate::own::{Kind, Own};

/// What it doesn't know it refuses: a setting that's passed over in silence is one its owner
/// believes in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub server: Url,
    /// Whose word is an order: an account, never a name.
    pub owner: UserId,
    /// The one channel it listens and speaks in.
    pub channel: ChannelId,
    /// The one folder it works in, by its real path.
    pub folder: PathBuf,
    #[serde(default)]
    pub list: List,
    /// The one other agent it may ask, and that may ask it. Only `yapp-agent together` writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub works_with: Option<Partner>,
}

/// Another agent of the same owner, as the server named it when its owner put the two together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Partner {
    /// Who it is: an account. The name beside it is only what's written in the channel.
    pub agent: UserId,
    pub username: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// The commands that run without a question ([`crate::list`]).
    #[serde(default)]
    pub runs: Vec<String>,
}

impl Config {
    pub fn read(own: &Own) -> Result<Config> {
        let file = own.config();
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("Can't read {}", file.display()))?;
        let config: Config = toml::from_str(&text)
            .map_err(|e| anyhow!("{} doesn't read right: {}", file.display(), e.message()))?;
        for command in &config.list.runs {
            crate::list::check(command)?;
        }
        Ok(config)
    }

    pub fn keep(&self, own: &Own) -> Result<()> {
        own.put(&own.config(), &toml::to_string(self)?, Kind::Kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATLAS: &str = "server = \"https://yapp.example/\"\n\
        owner = \"0193b700-0000-7000-8000-000000000001\"\n\
        channel = \"0193b700-0000-7000-8000-000000000002\"\n\
        folder = \"/Users/mira/agents/shop\"\n\n[list]\nruns = [\"cargo test *\"]\n";

    fn read(text: &str) -> Result<Config> {
        let data = tempfile::tempdir().unwrap();
        let own = Own::at(data.path().to_owned());
        std::fs::write(own.config(), text).unwrap();
        Config::read(&own)
    }

    #[test]
    fn it_reads_back_as_it_was_kept() {
        let config = read(ATLAS).unwrap();
        assert_eq!(config.list.runs, ["cargo test *"]);
        let data = tempfile::tempdir().unwrap();
        let own = Own::at(data.path().to_owned());
        config.keep(&own).unwrap();
        assert_eq!(std::fs::read_to_string(own.config()).unwrap(), ATLAS);
        assert_eq!(Config::read(&own).unwrap(), config);
        assert_eq!(config.works_with, None);

        let forge = Partner {
            agent: UserId::new(),
            username: "forge-bot".into(),
        };
        let config = Config {
            works_with: Some(forge),
            ..config
        };
        config.keep(&own).unwrap();
        assert_eq!(Config::read(&own).unwrap(), config);
    }

    #[test]
    fn what_it_doesnt_know_is_refused() {
        for (from, to) in [
            ("[list]", "[lists]"),
            ("runs =", "run ="),
            ("cargo test *", "cargo test; rm -r x"),
            ("0193b700-0000-7000-8000-000000000001", "mira"),
            ("channel =", "chanel ="),
        ] {
            assert!(read(&ATLAS.replace(from, to)).is_err(), "{to}");
        }
    }
}
