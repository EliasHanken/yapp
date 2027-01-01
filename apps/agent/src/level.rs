//! How much an agent may do on its computer. The word is ours and holds for every AI tool: what it
//! comes to for one is in that tool's settings ([`crate::settings`]).
//!
//! **It's raised only at the agent's computer, by its owner**, and lies in its settings there
//! ([`crate::config::Ai`]), which no message reaches. Lowering needs nobody: whoever else may give an
//! order makes it [`Level::Careful`] before that order is begun.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

use crate::config::{self, Config};
use crate::job::shown::{plainly, quoted};
use crate::own::Own;
use crate::own_git;
use crate::setup::{self, Talk};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Its folder alone and no internet, and it asks before most commands. For an agent that others
    /// may ask, and what each was before there were levels.
    #[default]
    Careful,
    /// It works freely in its folder, and asks before anything outside it. Only its owner orders it.
    Builder,
}

/// What its person is told of a Builder before they choose it. Each sentence is something that it can
/// cost them.
pub const WHAT_IT_COSTS: &str = "As a Builder it works in its folder without asking, reads the \
    project's .env, and reaches the web and the usual places for packages. So a bad package or page \
    could send that project and its keys away: use test keys with a limit. Orders aren't signed yet, so \
    whoever runs your YAPP server or has your session can order it as you, and what's in the project can \
    get out without a question here. Messages in its channel, pages in Docs and files of the project can \
    steer it too. Its commands can also talk \
    to programs on this computer that listen on a port, such as a database without a password. Before \
    a command runs outside its sandbox it asks you here, each time.";

/// Whether an agent can be a Builder on this system. Elsewhere one only reads, until walls were tried.
pub const IS_HERE: bool = cfg!(target_os = "macos");

/// Right as the program of the agent in `own` starts: one from before there were levels is careful from
/// now on, and its person hears once that there's more.
pub fn at_the_start(own: &Own, config: &mut Config) -> Result<Option<String>> {
    let Some(ai) = config.ai.as_mut().filter(|ai| ai.level.is_none()) else {
        return Ok(None);
    };
    ai.level = Some(Level::Careful);
    config.keep(own)?;
    let name = own.path().file_name().unwrap_or_default();
    Ok(IS_HERE.then(|| told_once(&plainly(&name.to_string_lossy()))))
}

/// For an agent from before there were levels, once.
pub fn told_once(agent: &str) -> String {
    format!(
        "New: an agent that only you can order can be a Builder. Then it works freely in its folder, \
         with the web and packages, and asks before anything outside. This one stays careful, as it \
         was. To change that, end it and type: yapp-agent level {agent} --builder"
    )
}

/// What's said once somebody else than its owner gets to order it.
pub fn becomes_careful(name: &str) -> String {
    format!(
        "Somebody else may order {name} now, so {name} becomes Careful. Or make a second agent for them."
    )
}

/// What Enter alone gives. The Builder, once its person has tried it.
const ENTER: Level = Level::Careful;

/// The question for a new agent, called `name`, that works in `folder`. Anything but the one or the
/// other is no answer.
pub fn ask(name: &str, folder: &Path, talk: &mut Talk<impl BufRead, impl Write>) -> Result<Level> {
    let (name, folder) = (quoted(name), folder.file_name().unwrap_or_default());
    let folder = quoted(&folder.to_string_lossy());
    talk.say(&format!(
        "How much may {name} do on this computer?\n\
         1  Build things. It works freely in {folder}, and asks before it does anything outside it.\n\
         2  Be careful. Only this folder, no internet. Choose this if others may ask it too.\n\
         {WHAT_IT_COSTS}"
    ))?;
    setup::forget_what_was_typed();
    let enter = match ENTER {
        Level::Builder => "1",
        Level::Careful => "2",
    };
    match talk.ask(&format!("1 or 2? [{enter}]"))?.trim() {
        "" => Ok(ENTER),
        "1" => Ok(Level::Builder),
        "2" => Ok(Level::Careful),
        _ => bail!("That's neither of the two. Nothing was set up."),
    }
}

/// `yapp-agent level`: what the agent called `name` may do from its next start on.
pub fn choose(
    agents: &Path,
    name: &str,
    level: Level,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    if level == Level::Builder && !IS_HERE {
        bail!("An agent can be a Builder only on a Mac so far.");
    }
    let own = Own::find(agents, name)?;
    let _held = own.hold()?;
    let mut config = Config::read(&own)?;
    let folder = config.folder.clone();
    let Some(ai) = &mut config.ai else {
        bail!("Levels are for an agent that yapp-agent run starts. This one has a console.");
    };
    if level == Level::Builder && ai.level() != Level::Builder {
        config::has_its_folder_alone(&own, &folder)?;
        talk.say(WHAT_IT_COSTS)?;
        if let Some(word) = own_git::word() {
            talk.say(&word)?;
        }
        setup::forget_what_was_typed();
        let answer = talk.ask("Make it a Builder? Type yes:")?;
        if answer.trim().to_lowercase() != "yes" {
            bail!("It stays careful.");
        }
    }
    ai.level = Some(level);
    config.keep(&own)?;
    talk.say(match level {
        Level::Builder => {
            "It's a Builder from its next start on. Its walls have to be tried once on this \
             computer: yapp-agent check --builder"
        }
        Level::Careful => "It's careful from its next start on.",
    })
}

/// What an order of `by` leaves of the agent's level, kept before the order is begun. Whoever isn't
/// its owner never orders a Builder, whichever way they were let in.
pub fn for_an_order(own: &Own, by: UserId) -> Result<Level> {
    let mut config = Config::read(own)?;
    let owner = config.owner;
    let Some(ai) = &mut config.ai else {
        return Ok(Level::Careful);
    };
    if by == owner || ai.level() == Level::Careful {
        return Ok(ai.level());
    }
    ai.level = Some(Level::Careful);
    config.keep(own)?;
    Ok(Level::Careful)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(level: Option<&str>) -> (tempfile::TempDir, Own, UserId) {
        let dir = tempfile::tempdir().unwrap();
        let own = Own::at(dir.path().join("atlas-bot"));
        own.make().unwrap();
        let owner = UserId::new();
        let mut config = serde_json::json!({
            "server": "https://yapp.example.com", "owner": owner,
            "channel": yapp_domain::ChannelId::new(), "folder": "/shop",
            "ai": { "tool": "claude", "program": "/claude", "pays": "key", "secrets": "file" },
        });
        if let Some(level) = level {
            config["ai"]["level"] = level.into();
        }
        let config: Config = serde_json::from_value(config).unwrap();
        config.keep(&own).unwrap();
        (dir, own, owner)
    }

    fn kept(own: &Own) -> Option<Level> {
        Config::read(own).unwrap().ai.unwrap().level
    }

    #[test]
    fn an_order_of_anybody_else_makes_it_careful_for_good() {
        let (_dir, own, owner) = agent(Some("builder"));
        assert_eq!(for_an_order(&own, owner).unwrap(), Level::Builder);
        assert_eq!(for_an_order(&own, UserId::new()).unwrap(), Level::Careful);
        assert_eq!(kept(&own), Some(Level::Careful));
        assert_eq!(for_an_order(&own, owner).unwrap(), Level::Careful);
    }

    /// Then there's no answer, and the order isn't begun.
    #[test]
    fn what_cant_be_kept_isnt_said_to_be_so() {
        let (_dir, own, _) = agent(Some("builder"));
        std::fs::remove_dir_all(own.path()).unwrap();
        for_an_order(&own, UserId::new()).unwrap_err();
    }

    #[test]
    fn one_from_before_is_careful_and_told_once() {
        let (_dir, own, _) = agent(None);
        let mut config = Config::read(&own).unwrap();
        let told = at_the_start(&own, &mut config).unwrap();
        assert_eq!(told.is_some(), IS_HERE);
        assert_eq!(kept(&own), Some(Level::Careful));
        assert_eq!(at_the_start(&own, &mut config).unwrap(), None);
    }

    #[test]
    fn only_a_whole_yes_raises_it() {
        let (dir, own, _) = agent(Some("careful"));
        let choose = |level, typed: &str| {
            let mut talk = Talk {
                input: typed.as_bytes(),
                out: Vec::new(),
            };
            choose(dir.path(), "atlas-bot", level, &mut talk).is_ok()
        };
        // Another works in there by now, and could steer this one.
        let (theirs, other) = (dir.path().join("other"), Own::at(dir.path().join("other")));
        other.make().unwrap();
        let mut config = Config::read(&own).unwrap();
        config.folder = "/shop/web".into();
        config.keep(&other).unwrap();
        assert!(!choose(Level::Builder, "yes\n"));
        assert_eq!(kept(&own), Some(Level::Careful));
        std::fs::remove_dir_all(theirs).unwrap();
        for no in ["", "y\n", "no\n", "yes please\n"] {
            assert!(!choose(Level::Builder, no), "{no}");
            assert_eq!(kept(&own), Some(Level::Careful));
        }
        assert_eq!(choose(Level::Builder, "yes\n"), IS_HERE);
        // Down it goes without a question, but not under one that's running.
        let held = own.hold().unwrap();
        assert!(!choose(Level::Careful, ""));
        drop(held);
        assert!(choose(Level::Careful, ""));
        assert_eq!(kept(&own), Some(Level::Careful));
    }
}
