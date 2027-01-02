//! Which of the allowed models is Fast, for what's small, and which is Deep, for what's hard. The AI
//! tool says nothing of it that could be relied on, so its owner says it here, or nobody does.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Result, bail};
use yapp_bot::types::{AgentModelDto, wrong_with_picks};

use super::no_ai;
use crate::config::{Ai, Config};
use crate::job::shown::{plainly, quoted};
use crate::own::Own;
use crate::setup::Talk;

/// The ids of the two, as far as somebody said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub fast: Option<String>,
    pub deep: Option<String>,
}

impl Picks {
    /// Those of `ai`, if they're right: its settings are a file that can be written by hand.
    pub fn of(ai: &Ai) -> Picks {
        let picks = Picks {
            fast: ai.quick_model.clone(),
            deep: ai.deep_model.clone(),
        };
        match picks.wrong(&ai.models) {
            Some(_) => Picks::default(),
            None => picks,
        }
    }

    fn wrong(&self, models: &[AgentModelDto]) -> Option<&'static str> {
        wrong_with_picks(models, self.fast.as_deref(), self.deep.as_deref())
    }

    /// Ask for them, where there's something to tell apart.
    pub(super) fn ask(
        models: &[AgentModelDto],
        talk: &mut Talk<impl BufRead, impl Write>,
    ) -> Result<Picks> {
        if models.len() < 2 {
            return Ok(Picks::default());
        }
        let mut one = |question: &str| {
            let id = talk.ask(question)?;
            Ok::<_, anyhow::Error>((!id.is_empty()).then_some(id))
        };
        let picks = Picks {
            fast: one("Which of them is Fast, for what's small? Its id, or only Enter for none:")?,
            deep: one("Which is Deep, for what's hard? Its id, or only Enter for none:")?,
        };
        picks.check(models)?;
        Ok(picks)
    }

    fn check(&self, models: &[AgentModelDto]) -> Result<()> {
        for id in [&self.fast, &self.deep].into_iter().flatten() {
            if !models.iter().any(|one| one.id == *id) {
                bail!(
                    "You didn't allow a model {}. Nothing was changed.",
                    quoted(id)
                );
            }
        }
        match self.wrong(models) {
            Some(_) => bail!("Fast and Deep are two different models. Nothing was changed."),
            None => Ok(()),
        }
    }

    pub(super) fn into(self, ai: &mut Ai) {
        (ai.quick_model, ai.deep_model) = (self.fast, self.deep);
        ai.asked_for_picks = true;
    }
}

/// `yapp-agent picks`: those that are said, or asked for if none is. With `none` there are none.
pub fn picks(
    agents: &Path,
    name: &str,
    said: Picks,
    none: bool,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let own = Own::find(agents, name)?;
    let _held = own.hold()?;
    let mut config = Config::read(&own)?;
    let ai = config.ai.as_mut().ok_or_else(no_ai)?;
    if !none && ai.models.len() < 2 {
        bail!(
            "That's for two models or more. First type yapp-agent models, its name and the models."
        );
    }
    let picks = match (none, said == Picks::default()) {
        (true, _) => said,
        (false, true) => {
            talk.say(&super::all(&ai.models))?;
            Picks::ask(&ai.models, talk)?
        }
        (false, false) => {
            // One that isn't said stays.
            let now = Picks::of(ai);
            let picks = Picks {
                fast: said.fast.or(now.fast),
                deep: said.deep.or(now.deep),
            };
            picks.check(&ai.models)?;
            picks
        }
    };
    let told = told(&picks, &ai.models);
    picks.into(ai);
    config.keep(&own)?;
    talk.say(&told)
}

fn told(picks: &Picks, models: &[AgentModelDto]) -> String {
    let name = |id: &Option<String>| {
        let one = models.iter().find(|one| Some(&one.id) == id.as_ref());
        one.map_or_else(|| "none".to_owned(), |one| plainly(&one.name))
    };
    let (fast, deep) = (name(&picks.fast), name(&picks.deep));
    format!("Fast: {fast}. Deep: {deep}. YAPP shows it so once the agent runs again.")
}

fn nobody_asked(ai: &Ai) -> bool {
    ai.models.len() > 1 && !ai.asked_for_picks
}

/// Ask whoever connected `own` anew, where it has models from before and nobody asked yet. It's
/// connected already, so nothing that they type here is a reason to stop.
pub fn once_connected(
    own: &Own,
    name: &str,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let _held = own.hold()?;
    let mut config = Config::read(own)?;
    let Some(ai) = config.ai.as_mut().filter(|ai| nobody_asked(ai)) else {
        return Ok(());
    };
    talk.say(&format!(
        "You allowed it these models:\n{}",
        super::all(&ai.models)
    ))?;
    let picks = match Picks::ask(&ai.models, talk) {
        Ok(picks) => picks,
        Err(why) => {
            talk.say(&format!(
                "{why:#}\nTo say it later: yapp-agent picks {name}"
            ))?;
            Picks::default()
        }
    };
    picks.into(ai);
    config.keep(own)
}

/// What its owner reads once, at the start of an agent that had its models before this was asked.
pub fn at_the_start(own: &Own, config: &mut Config) -> Result<Option<String>> {
    let Some(ai) = config.ai.as_mut().filter(|ai| nobody_asked(ai)) else {
        return Ok(None);
    };
    ai.asked_for_picks = true;
    config.keep(own)?;
    let name = own.path().file_name().unwrap_or_default().display();
    Ok(Some(format!(
        "You can say which of its models is Fast and which is Deep. End it, and type: yapp-agent \
         picks {name}"
    )))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{agent, ai, model, says};
    use super::*;

    fn some(fast: Option<&str>, deep: Option<&str>) -> Picks {
        Picks {
            fast: fast.map(str::to_owned),
            deep: deep.map(str::to_owned),
        }
    }

    fn with(own: &Own, ids: &[&str]) {
        let mut config = Config::read(own).unwrap();
        config.ai.as_mut().unwrap().models = ids.iter().map(|id| model(id, id)).collect();
        config.keep(own).unwrap();
    }

    #[test]
    fn only_its_owner_says_which_is_fast_and_which_is_deep() {
        let (dir, own) = agent();
        let type_in = |said: Picks, none: bool, typed: &str| {
            says(typed, |talk| {
                picks(dir.path(), "atlas-bot", said, none, talk)
            })
        };
        with(&own, &["opus"]);
        assert!(!type_in(some(None, Some("opus")), false, "").0);
        with(&own, &["opus", "haiku"]);
        for wrong in [
            some(Some("sonnet"), None),
            some(None, Some("sonnet")),
            some(Some("opus"), Some("opus")),
        ] {
            assert!(!type_in(wrong, false, "").0);
            assert_eq!(Picks::of(&ai(&own)), Picks::default());
        }
        assert!(!type_in(Picks::default(), false, "haiku\nsonnet\n").0);
        assert!(type_in(Picks::default(), false, "haiku\n\n").0);
        assert_eq!(Picks::of(&ai(&own)), some(Some("haiku"), None));
        let (_, said) = type_in(some(None, Some("opus")), false, "");
        assert!(said.contains("Fast: haiku. Deep: opus."), "{said}");
        // By hand, or from before one of them was taken away.
        with(&own, &["opus", "sonnet"]);
        assert_eq!(Picks::of(&ai(&own)), Picks::default());
        assert!(type_in(Picks::default(), true, "").0);
        assert_eq!(ai(&own).quick_model, None);
    }

    #[test]
    fn whoever_had_models_before_is_told_or_asked_once() {
        let (_dir, own) = agent();
        let start = || at_the_start(&own, &mut Config::read(&own).unwrap()).unwrap();
        let connect = |typed: &str| says(typed, |talk| once_connected(&own, "atlas-bot", talk));
        with(&own, &["opus"]);
        assert!(start().is_none() && connect("").1.is_empty());
        with(&own, &["opus", "haiku"]);
        let told = start().unwrap();
        assert!(told.contains("yapp-agent picks atlas-bot"), "{told}");
        assert!(start().is_none() && connect("").1.is_empty());

        let (_dir, own) = agent();
        let connect = |typed: &str| says(typed, |talk| once_connected(&own, "atlas-bot", talk));
        with(&own, &["opus", "haiku"]);
        assert!(connect("haiku\nopus\n").0);
        assert_eq!(Picks::of(&ai(&own)), some(Some("haiku"), Some("opus")));
        assert!(connect("").1.is_empty());
    }
}
