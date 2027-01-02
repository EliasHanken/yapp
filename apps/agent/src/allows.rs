//! `yapp-agent models` and `yapp-agent computer`: which models an agent's owner may choose from with an
//! order, and what its computer is called in YAPP. Both are said here, at the computer, and nothing from
//! YAPP changes them. How hard a model may think ([`efforts`]), and which one is Fast and which Deep
//! ([`picks`]), is said here too. Without them the agent works as it always did, with its AI tool's own model.

mod efforts;
mod picks;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use yapp_bot::types::{
    AgentEffortDto, AgentModelDto, COMPUTER_LABEL_CHARS, MODEL_ID_CHARS, MODEL_NAME_CHARS,
    MOST_MODELS, wrong_with_models,
};
use yapp_domain::has_hidden_characters;

use crate::config::{Ai, Config};
use crate::job::shown::{plainly, quoted};
use crate::own::{Kind, Own};
use crate::setup::{self, Talk};

pub use efforts::{Said as SaidOfEffort, effort, unknown};
pub use picks::{Picks, at_the_start, once_connected, picks};

/// So many of the AI tool's are kept to choose from.
const KEPT: usize = 50;

const WHAT_IT_COSTS: &str = "You choose one of them in YAPP with an order, and the first is the usual \
    one. A larger model can use up more of your plan, or cost more. Orders aren't signed yet, so \
    whoever runs your YAPP server or has your session can choose among these too.";

/// A model by its id, and how hard it can think, the weakest first.
pub type Learned = (String, Vec<AgentEffortDto>);

/// A model that the AI tool has, as it's kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct There {
    id: String,
    name: String,
    /// None: nobody knows yet. The tool tells it only of the model that a session has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    efforts: Option<Vec<AgentEffortDto>>,
}

/// What the AI tool had when a session was opened last. Only these can be allowed: any other word would
/// go to the tool as it is.
fn there_are(own: &Own) -> Vec<There> {
    let kept = std::fs::read_to_string(file(own)).ok();
    kept.and_then(|kept| serde_json::from_str(&kept).ok())
        .unwrap_or_default()
}

/// The AI tool has these `models`, by its own words, and some of them these `efforts`. They're strangers'
/// until they read right.
pub fn keeps(own: &Own, models: &[AgentModelDto], efforts: &[Learned]) -> Result<()> {
    let before = there_are(own);
    let model = |one: &AgentModelDto| {
        let (id, name) = right(&one.id, &one.name)?;
        let learned = efforts.iter().find(|(model, _)| *model == id);
        let effort = |one: &AgentEffortDto| {
            let (id, name) = right(&one.id, &one.name)?;
            Some(AgentEffortDto { id, name })
        };
        let efforts = match learned {
            Some((_, efforts)) => Some(efforts.iter().filter_map(effort).collect()),
            None => before
                .iter()
                .find(|one| one.id == id)
                .and_then(|one| one.efforts.clone()),
        };
        Some(There { id, name, efforts })
    };
    let models: Vec<_> = models.iter().filter_map(model).take(KEPT).collect();
    if models.is_empty() || models == before {
        return Ok(());
    }
    own.put(&file(own), &serde_json::to_string(&models)?, Kind::Kept)
}

/// The id and the name of a model or an effort as they're kept, if its id can be said at all.
fn right(id: &str, name: &str) -> Option<(String, String)> {
    let name: String = plainly(name).chars().take(MODEL_NAME_CHARS).collect();
    let name = match name.trim() {
        "" => id,
        name => name,
    };
    let one = AgentModelDto {
        id: id.to_owned(),
        name: name.to_owned(),
        ..AgentModelDto::default()
    };
    let is_right = id.chars().count() <= MODEL_ID_CHARS
        && !id.starts_with('-')
        && wrong_with_models(std::slice::from_ref(&one), Some(id)).is_none();
    is_right.then_some((one.id, one.name))
}

/// `yapp-agent models`: those of `ids`, the usual one first. Without any it says which there are. With
/// `none` it's the AI tool's own again.
pub fn models(
    agents: &Path,
    name: &str,
    ids: &[String],
    none: bool,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let own = Own::find(agents, name)?;
    let there = there_are(&own);
    if ids.is_empty() && !none {
        return talk.say(&listed(&there, &ai_of(&Config::read(&own)?)?.models));
    }
    let _held = own.hold()?;
    let mut config = Config::read(&own)?;
    let ai = config.ai.as_mut().ok_or_else(no_ai)?;
    if none {
        ai.models.clear();
        (ai.quick_model, ai.deep_model) = (None, None);
        config.keep(&own)?;
        // A session keeps the model that it had last.
        for session in own.sessions() {
            let _ = std::fs::remove_file(session);
        }
        return talk.say(
            "There's no model to choose any more: it takes your AI tool's own. Its next order \
             begins a new talk.",
        );
    }
    if ids.len() > MOST_MODELS {
        bail!("{MOST_MODELS} models at most.");
    }
    let mut models = Vec::new();
    for id in ids {
        let Some(one) = there.iter().find(|one| one.id == *id) else {
            bail!(
                "There's no model {}.\n{}",
                quoted(id),
                listed(&there, &ai.models)
            );
        };
        // How hard it may think stays as it was said before.
        let before = ai.models.iter().find(|one| one.id == *id);
        models.push(AgentModelDto {
            id: one.id.clone(),
            name: one.name.clone(),
            usual_effort: before.and_then(|one| one.usual_effort.clone()),
            efforts: before.map(|one| one.efforts.clone()).unwrap_or_default(),
        });
    }
    if let Some(why) = wrong_with_models(&models, models.first().map(|one| one.id.as_str())) {
        bail!("{why}");
    }
    talk.say(WHAT_IT_COSTS)?;
    talk.say(&all(&models))?;
    let picks = Picks::ask(&models, talk)?;
    setup::forget_what_was_typed();
    if talk.ask("Allow these? Type yes:")?.trim().to_lowercase() != "yes" {
        bail!("Nothing was changed.");
    }
    let told = match &models[..] {
        [_] => "",
        _ => " To change only which is Fast and which is Deep: yapp-agent picks.",
    };
    ai.models = models;
    picks.into(ai);
    config.keep(&own)?;
    talk.say(&format!(
        "You can choose among them in YAPP once it runs again. To say how hard one may think: \
         yapp-agent effort.{told}"
    ))
}

/// `yapp-agent computer`: what this computer is called in YAPP, for the agent's owner alone.
pub fn computer(
    agents: &Path,
    name: &str,
    computer: Option<&str>,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let own = Own::find(agents, name)?;
    let _held = own.hold()?;
    let mut config = Config::read(&own)?;
    let ai = config.ai.as_mut().ok_or_else(no_ai)?;
    let computer = computer.map(str::trim);
    let wrong = |name: &str| {
        name.is_empty()
            || name.chars().count() > COMPUTER_LABEL_CHARS
            || has_hidden_characters(name)
    };
    if computer.is_some_and(wrong) {
        bail!("A name has 1 to {COMPUTER_LABEL_CHARS} characters, on one line.");
    }
    ai.computer = computer.map(str::to_owned);
    config.keep(&own)?;
    talk.say(match computer {
        Some(_) => {
            "That's what you read of this computer in YAPP once it runs again. Nobody else does."
        }
        None => "This computer has no name in YAPP any more, once it runs again.",
    })
}

fn no_ai() -> anyhow::Error {
    anyhow::anyhow!("That's for an agent that yapp-agent run starts. This one has a console.")
}

fn ai_of(config: &Config) -> Result<&Ai> {
    config.ai.as_ref().ok_or_else(no_ai)
}

fn line(id: &str, name: &str) -> String {
    format!("  {}  {}", plainly(id), plainly(name))
}

fn all(models: &[AgentModelDto]) -> String {
    let lines = models.iter().map(|one| line(&one.id, &one.name));
    lines.collect::<Vec<_>>().join("\n")
}

fn listed(there: &[There], allowed: &[AgentModelDto]) -> String {
    if there.is_empty() {
        return "Nobody knows yet which models there are. Start it with yapp-agent run, give it an \
            order, end it, and try this again."
            .to_owned();
    }
    let now = match allowed {
        [] => "None is allowed by now, so it takes your AI tool's own.".to_owned(),
        allowed => format!(
            "You allowed these, the first is the usual one:\n{}",
            all(allowed)
        ),
    };
    let there = there.iter().map(|one| line(&one.id, &one.name));
    format!(
        "There are:\n{}\n{now}",
        there.collect::<Vec<_>>().join("\n")
    )
}

fn file(own: &Own) -> PathBuf {
    own.path().join("models.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn model(id: &str, name: &str) -> AgentModelDto {
        AgentModelDto {
            id: id.to_owned(),
            name: name.to_owned(),
            ..AgentModelDto::default()
        }
    }

    pub fn agent() -> (tempfile::TempDir, Own) {
        let dir = tempfile::tempdir().unwrap();
        let own = Own::at(dir.path().join("atlas-bot"));
        own.make().unwrap();
        let config = serde_json::json!({
            "server": "https://yapp.example.com", "owner": yapp_domain::UserId::new(),
            "channel": yapp_domain::ChannelId::new(), "folder": "/shop",
            "ai": { "tool": "claude", "program": "/claude", "pays": "key", "secrets": "file" },
        });
        let config: Config = serde_json::from_value(config).unwrap();
        config.keep(&own).unwrap();
        (dir, own)
    }

    pub fn says(
        typed: &str,
        does: impl FnOnce(&mut Talk<&[u8], Vec<u8>>) -> Result<()>,
    ) -> (bool, String) {
        let mut talk = Talk {
            input: typed.as_bytes(),
            out: Vec::new(),
        };
        let done = does(&mut talk);
        let why = done.as_ref().err().map(ToString::to_string);
        let out = String::from_utf8(talk.out).unwrap();
        (done.is_ok(), out + &why.unwrap_or_default())
    }

    pub fn ai(own: &Own) -> Ai {
        Config::read(own).unwrap().ai.unwrap()
    }

    #[test]
    fn a_model_is_allowed_by_a_whole_yes_and_only_one_that_there_is() {
        let (dir, own) = agent();
        let allow = |ids: &[&str], typed: &str| {
            let ids: Vec<_> = ids.iter().map(|id| (*id).to_owned()).collect();
            says(typed, |talk| {
                models(dir.path(), "atlas-bot", &ids, false, talk)
            })
        };
        assert!(allow(&[], "").1.contains("Nobody knows yet"));
        assert!(!allow(&["opus"], "yes\n").0);
        let long = "O".repeat(60);
        let offered = [
            model("opus", "Opus"),
            model("haiku", &long),
            model("--none", "A switch"),
            model("bad\nid", "Two lines"),
        ];
        keeps(&own, &offered, &[]).unwrap();
        let (_, listed) = allow(&[], "");
        assert!(
            listed.contains("opus  Opus") && !listed.contains("switch"),
            "{listed}"
        );
        for (ids, typed) in [
            (&["opus"][..], "y\n"),
            (&["opus"], ""),
            (&["sonnet"], "yes\n"),
            (&["--none"], "yes\n"),
            (&["opus", "opus"], "yes\n"),
        ] {
            assert!(!allow(ids, typed).0, "{ids:?}");
            assert!(ai(&own).models.is_empty());
        }
        // Each of Fast and Deep may be left open, and neither is one that isn't allowed.
        assert!(!allow(&["haiku", "opus"], "sonnet\n\nyes\n").0);
        assert!(ai(&own).models.is_empty());
        let (well, said) = allow(&["haiku", "opus"], "haiku\n\nyes\n");
        assert!(well, "{said}");
        let now = ai(&own);
        assert_eq!(
            (now.quick_model.as_deref(), now.deep_model),
            (Some("haiku"), None)
        );
        let allowed = ai(&own).models;
        assert_eq!(
            allowed,
            [model("haiku", &long[..40]), model("opus", "Opus")]
        );
        // Not under one that runs.
        let held = own.hold().unwrap();
        assert!(!allow(&["opus"], "yes\n").0);
        drop(held);

        for session in own.sessions() {
            std::fs::write(session, "s-1").unwrap();
        }
        let none = says("", |talk| models(dir.path(), "atlas-bot", &[], true, talk));
        assert!(none.0 && ai(&own).models.is_empty());
        assert!(own.sessions().iter().all(|session| !session.exists()));
    }

    #[test]
    fn the_computers_name_is_one_line() {
        let (dir, own) = agent();
        let named =
            |name: Option<&str>| says("", |talk| computer(dir.path(), "atlas-bot", name, talk)).0;
        for wrong in ["", " ", "a\nb", "Mac\u{202e}", &"a".repeat(41)] {
            assert!(!named(Some(wrong)), "{wrong:?}");
        }
        assert!(named(Some(" Mac mini ")));
        assert_eq!(ai(&own).computer.as_deref(), Some("Mac mini"));
        assert!(named(None));
        assert_eq!(ai(&own).computer, None);
    }
}
