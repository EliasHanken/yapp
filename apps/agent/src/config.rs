//! `agent.toml`, beside the token and never in the project: what the owner decided at this
//! computer. Nothing from YAPP changes it.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use url::Url;
use yapp_bot::types::AgentModelDto;
use yapp_domain::{ChannelId, DocId, UserId};

use crate::folder::is_there;
use crate::keep::Place;
use crate::level::Level;
use crate::own::{Kind, Own};
use crate::tool::Pays;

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
    /// Whether its jobs may have tabs in the channel, where that's allowed. Only `yapp-agent tabs`
    /// writes it.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub tabs: bool,
    #[serde(default)]
    pub list: List,
    /// The page in Docs that each of its jobs gets one inside of. Only `yapp-agent pages-in` writes
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages_in: Option<PagesIn>,
    /// How we start its AI, if `connect` made it. One from `setup` is started by its person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<Ai>,
    /// The one other agent it may ask, and that may ask it. Only `yapp-agent together` writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub works_with: Option<Partner>,
}

/// The AI tool of an agent that we start ourselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ai {
    /// Which one ([`crate::tool::by_id`]).
    pub tool: String,
    /// Where it was when the agent was connected.
    pub program: PathBuf,
    /// Its person's settings folder for it, if they keep it elsewhere than usual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<PathBuf>,
    /// Who pays, as it was then. The tool is asked again at each start, and this counts only if it
    /// doesn't say.
    pub pays: Pays,
    /// Where the agent's token and key lie.
    pub secrets: Place,
    /// How much it may do. Only its owner raises it, at this computer. Nothing is there for an agent
    /// from before there were levels, until its next start told of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<Level>,
    /// Pause the AI once the server wasn't heard for so many minutes, since no Stop could come
    /// through either.
    #[serde(default = "pause_without_server")]
    pub pause_without_server: u32,
    /// What its owner calls this computer, for themselves. Only `yapp-agent computer` writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    /// The ids of the model for what's small and of the one for what's hard. Read them by
    /// [`Picks::of`](crate::allows::Picks::of).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_model: Option<String>,
    /// Its owner was asked for the two, or told how to say them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked_for_picks: bool,
    /// The models that its owner may choose from with an order, the usual one first. None: its tool's
    /// own, which is never touched then. Only `yapp-agent models` writes it, and
    /// `yapp-agent effort` how hard each may think.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<AgentModelDto>,
}

impl Ai {
    pub fn level(&self) -> Level {
        self.level.unwrap_or_default()
    }
}

/// Unless its owner said something else.
fn yes() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)] // As serde asks for it.
fn is_yes(tabs: &bool) -> bool {
    *tabs
}

/// Unless its owner wrote something else.
pub fn pause_without_server() -> u32 {
    10
}

/// A page in Docs, and who could see it when its owner chose it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PagesIn {
    pub page: DocId,
    /// Everybody in the community, whoever that will be.
    pub everyone: bool,
    /// The server's word for just those people ([`yapp_bot::types::AgentReadersDto::digest`]).
    pub readers: String,
    /// Also for what's asked where not everybody can read.
    #[serde(default)]
    pub from_closed: bool,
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

/// What an agent's owner chose for it at this computer before it's set up or connected anew, as far as
/// it holds back what leaves it.
#[derive(Debug, PartialEq, Eq)]
pub struct Before {
    pub tabs: bool,
    /// How long it goes on without its server, if it was one that we start.
    pub pause_without_server: Option<u32>,
    /// The same one, with the rest that its owner said here: without its models it would take one
    /// that they didn't allow.
    pub ai: Option<Ai>,
    /// For the owner, before their yes: why there are no tabs.
    pub word: Option<String>,
}

impl Before {
    /// `config` as it's written over what's there now. Its owner may have said no in another window
    /// after they were asked, so call this only while the agent is held ([`Own::hold`]).
    pub fn kept_in(own: &Own, config: &Config) -> Config {
        let now = Before::of(own);
        let mut config = config.clone();
        config.tabs &= now.tabs;
        if let (Some(ai), Some(now)) = (&mut config.ai, now.ai) {
            ai.pause_without_server = now.pause_without_server;
            (ai.models, ai.computer) = (now.models, now.computer);
            (ai.quick_model, ai.deep_model) = (now.quick_model, now.deep_model);
            ai.asked_for_picks = now.asked_for_picks;
        }
        config
    }

    /// Settings that are there and can't be read may have held a no, so that's no yes.
    pub fn of(own: &Own) -> Before {
        let old = is_there(&own.config()).then(|| Config::read(own));
        let agent = own.path().file_name().unwrap_or_default().display();
        let on = format!("To have some, end it and type: yapp-agent tabs {agent} --on");
        let (tabs, word) = match &old {
            None => (true, None),
            Some(Ok(old)) if old.tabs => (true, None),
            Some(Ok(_)) => (
                false,
                Some(format!(
                    "Its jobs have no tabs in the channel, as before. {on}"
                )),
            ),
            Some(Err(why)) => (
                false,
                Some(format!(
                    "Its jobs have no tabs in the channel, as you may have turned them off: {why:#}. \
                     {on}"
                )),
            ),
        };
        let ai = old.and_then(Result::ok).and_then(|old| old.ai);
        Before {
            tabs,
            pause_without_server: ai.as_ref().map(|ai| ai.pause_without_server),
            ai,
            word,
        }
    }
}

/// Where each agent that's set up in `agents` works, by its real path. One whose settings can't be
/// read could work anywhere, so that's an error, which says how to go on.
pub fn folders(agents: &Path) -> Result<Vec<PathBuf>> {
    let all = all(agents)?.into_iter();
    Ok(all.map(|(_, folder)| folder).collect())
}

/// The same, with whose it is.
pub fn all(agents: &Path) -> Result<Vec<(Own, PathBuf)>> {
    let entries = match std::fs::read_dir(agents) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(|| format!("Can't read {}", agents.display()))?,
    };
    let mut folders = Vec::new();
    for entry in entries {
        let own = Own::at(entry?.path());
        if !is_there(&own.config()) {
            continue;
        }
        let config = Config::read(&own).with_context(|| {
            format!(
                "Nobody can tell where one of your agents works, so nothing starts. Mend its \
                 file, or delete {} if you don't need that agent any more",
                own.path().display()
            )
        })?;
        let folder = config.folder.canonicalize().unwrap_or(config.folder);
        folders.push((own, folder));
    }
    Ok(folders)
}

/// Whether no other agent works in `folder`, or in one around it or below. Two would write over each other,
/// and each could steer the other.
pub fn has_its_folder_alone(own: &Own, folder: &Path) -> Result<()> {
    let real = folder.canonicalize();
    let mine = real.as_deref().unwrap_or(folder);
    for (whose, theirs) in all(own.all())? {
        if whose != *own && (mine.starts_with(&theirs) || theirs.starts_with(mine)) {
            bail!(
                "Another of your agents works in {}. Give this one a folder of its own.",
                theirs.display()
            );
        }
    }
    Ok(())
}

/// The agent called `name`, or the only one that `connect` made here.
pub fn one(agents: &Path, name: Option<&str>) -> Result<Own> {
    if let Some(name) = name {
        return Own::named(agents, name.trim_start_matches('@'));
    }
    let mut ours = Vec::new();
    for (own, _) in all(agents)? {
        if Config::read(&own)?.ai.is_some() {
            ours.push(own);
        }
    }
    match (ours.pop(), ours.is_empty()) {
        (Some(own), true) => Ok(own),
        (Some(_), false) => anyhow::bail!("There's more than one agent here. Say which."),
        (None, _) => anyhow::bail!("No agent was connected on this computer yet."),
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
        assert!(config.tabs);
        let config = Config {
            tabs: false,
            works_with: Some(forge),
            pages_in: Some(PagesIn {
                page: DocId::new(),
                everyone: false,
                readers: "5f1c".to_owned(),
                from_closed: true,
            }),
            ..config
        };
        config.keep(&own).unwrap();
        assert_eq!(Config::read(&own).unwrap(), config);
    }

    /// Set up anew, nothing turns the tabs on that its owner turned off.
    #[test]
    fn a_no_to_its_tabs_stays_one() {
        let data = tempfile::tempdir().unwrap();
        let own = Own::at(data.path().join("atlas-bot"));
        std::fs::create_dir(own.path()).unwrap();
        let before = |text: &str| {
            std::fs::write(own.config(), text).unwrap();
            Before::of(&own)
        };
        let is_new = Before::of(&own);
        assert_eq!((is_new.tabs, is_new.word), (true, None));
        assert!(before(ATLAS).tabs);
        let off = before(&format!("tabs = false\n{ATLAS}"));
        assert!(!off.tabs && off.word.unwrap().contains("tabs atlas-bot --on"));
        for broken in ["", "tabs = maybe", &format!("{ATLAS}[more]\n")] {
            let unknown = before(broken);
            let word = unknown.word.unwrap();
            assert!(
                !unknown.tabs && word.contains("doesn't read right"),
                "{word}"
            );
        }
        std::fs::remove_file(own.config()).unwrap();
        std::fs::create_dir(own.config()).unwrap();
        let unknown = Before::of(&own);
        assert!(!unknown.tabs && unknown.word.unwrap().contains("Can't read"));
    }

    #[test]
    fn how_its_ai_is_started_reads_back() {
        let ai = "\n[ai]\ntool = \"claude\"\nprogram = \"/opt/claude\"\npays = \"key\"\n\
            secrets = \"keychain\"\npause_without_server = 5\n";
        let config = read(&format!("{ATLAS}{ai}")).unwrap();
        assert_eq!(toml::to_string(&config).unwrap(), format!("{ATLAS}{ai}"));
        // Its owner took the line away, or it's from before there was one.
        let without = ai.replace("pause_without_server = 5\n", "");
        let config = read(&format!("{ATLAS}{without}")).unwrap();
        assert_eq!(config.ai.unwrap().pause_without_server, 10);
        assert!(read(&format!("{ATLAS}{ai}may = \"all\"\n")).is_err());
        // With what its owner said of the models and the computer.
        let more = "computer = \"Mac mini\"\nquick_model = \"haiku\"\nasked_for_picks = true\n\n\
            [[ai.models]]\nid = \"opus\"\nname = \"Opus\"\nusual_effort = \"low\"\n\n\
            [[ai.models.efforts]]\nid = \"low\"\nname = \"Low\"\n\n\
            [[ai.models]]\nid = \"haiku\"\nname = \"Haiku\"\n";
        let config = read(&format!("{ATLAS}{ai}{more}")).unwrap();
        assert_eq!(
            toml::to_string(&config).unwrap(),
            format!("{ATLAS}{ai}{more}")
        );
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
