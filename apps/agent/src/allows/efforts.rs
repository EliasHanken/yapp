//! `yapp-agent effort`: how hard a model that its owner allowed may think at most. An order can ask for
//! that or less. Without a word here it thinks as its AI tool has it, and there's nothing to choose.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Result, bail};
use yapp_bot::types::{AgentEffortDto, AgentModelDto, wrong_with_models};

use super::{line, no_ai, there_are};
use crate::config::Config;
use crate::job::shown::{plainly, quoted};
use crate::own::Own;
use crate::setup::{self, Talk};

const WHAT_IT_COSTS: &str = "You choose one of them in YAPP with an order, never more. Thinking harder \
    takes longer, and uses up more of your plan or costs more. Orders aren't signed yet, so whoever runs \
    your YAPP server or has your session can choose among these too.";

/// What's typed.
pub struct Said<'a> {
    pub agent: &'a str,
    pub model: &'a str,
    /// The id of the most there may be. None: say which there are.
    pub most: Option<&'a str>,
    /// The id of the usual one, if that isn't the most.
    pub usual: Option<&'a str>,
    pub none: bool,
}

/// The ids of those of `models` of which nobody knows yet how hard they can think.
pub fn unknown(own: &Own, models: &[AgentModelDto]) -> Vec<String> {
    let there = there_are(own);
    let knows = |id: &str| {
        let its = there.iter().find(|one| one.id == id);
        its.is_some_and(|one| one.efforts.is_some())
    };
    let ids = models.iter().map(|one| one.id.clone());
    ids.filter(|id| !knows(id)).collect()
}

pub fn effort(
    agents: &Path,
    said: &Said<'_>,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let own = Own::find(agents, said.agent)?;
    let asks = said.most.is_none() && !said.none;
    let _held = (!asks).then(|| own.hold()).transpose()?;
    let mut config = Config::read(&own)?;
    let ai = config.ai.as_mut().ok_or_else(no_ai)?;
    let Some(model) = ai.models.iter_mut().find(|one| one.id == said.model) else {
        bail!(
            "You didn't allow the model {}. First type yapp-agent models, the agent's name and the \
             models.",
            quoted(said.model)
        );
    };
    if said.none {
        model.efforts.clear();
        model.usual_effort = None;
        config.keep(&own)?;
        return talk.say(
            "There's nothing to choose any more: it thinks as hard as your AI tool has it, once it \
             runs again.",
        );
    }
    let there = there_are(&own).into_iter().find(|one| one.id == model.id);
    let Some(there) = there.and_then(|one| one.efforts) else {
        bail!(
            "Nobody knows yet how hard {} can think. Start the agent with yapp-agent run, give it an \
             order, end it, and try this again.",
            plainly(&model.name)
        );
    };
    if there.is_empty() {
        bail!("{} has no levels to choose from.", plainly(&model.name));
    }
    let Some(most) = said.most else {
        return talk.say(&listed(&there, model));
    };
    let at = |id: &str, of: &[AgentEffortDto]| of.iter().position(|one| one.id == id);
    let Some(last) = at(most, &there) else {
        bail!(
            "There's no level {}.\n{}",
            quoted(most),
            listed(&there, model)
        );
    };
    let allowed = there[..=last].to_vec();
    let usual = said.usual.unwrap_or(most);
    if at(usual, &allowed).is_none() {
        bail!("The usual one is one of those up to {}.", quoted(most));
    }
    model.efforts = allowed;
    model.usual_effort = Some(usual.to_owned());
    if let Some(why) = wrong_with_models(std::slice::from_ref(model), Some(&model.id)) {
        bail!("{why}");
    }
    talk.say(WHAT_IT_COSTS)?;
    talk.say(&all(&model.efforts, Some(usual)))?;
    setup::forget_what_was_typed();
    if talk.ask("Allow these? Type yes:")?.trim().to_lowercase() != "yes" {
        bail!("Nothing was changed.");
    }
    config.keep(&own)?;
    talk.say("You can choose among them in YAPP once it runs again.")
}

fn all(efforts: &[AgentEffortDto], usual: Option<&str>) -> String {
    let line = |one: &AgentEffortDto| {
        let is_usual = usual == Some(one.id.as_str());
        line(&one.id, &one.name) + if is_usual { "  (the usual one)" } else { "" }
    };
    efforts.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn listed(there: &[AgentEffortDto], model: &AgentModelDto) -> String {
    let now = match &model.efforts[..] {
        [] => "None is allowed by now, so it thinks as hard as your AI tool has it.".to_owned(),
        allowed => format!(
            "You allowed these:\n{}",
            all(allowed, model.usual_effort.as_deref())
        ),
    };
    format!(
        "{} can think so hard, the weakest first:\n{}\n{now}",
        plainly(&model.name),
        all(there, None)
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{agent, ai, model, says};
    use super::super::{Learned, keeps};
    use super::*;

    #[test]
    fn it_may_think_as_hard_as_its_owner_says_and_no_harder() {
        let (dir, own) = agent();
        let type_in = |said: &Said<'_>, typed: &str| says(typed, |t| effort(dir.path(), said, t));
        let said = |most, usual| Said {
            agent: "atlas-bot",
            model: "opus",
            most,
            usual,
            none: false,
        };
        // A model that isn't allowed, and one of which nothing is known.
        assert!(!type_in(&said(Some("low"), None), "yes\n").0);
        let mut config = Config::read(&own).unwrap();
        config.ai.as_mut().unwrap().models = vec![model("opus", "Opus")];
        config.keep(&own).unwrap();
        keeps(&own, &[model("opus", "Opus")], &[]).unwrap();
        let models = ai(&own).models;
        assert_eq!(unknown(&own, &models), ["opus"]);
        let (_, why) = type_in(&said(Some("low"), None), "yes\n");
        assert!(why.contains("Nobody knows yet"), "{why}");

        let level = |id: &str| AgentEffortDto {
            id: id.to_owned(),
            name: id.to_uppercase(),
        };
        let learned = |ids: &[&str]| -> Learned {
            ("opus".to_owned(), ids.iter().map(|id| level(id)).collect())
        };
        let four = learned(&["low", "medium", "high", "max", "a\nb"]);
        keeps(&own, &[model("opus", "Opus")], &[four]).unwrap();
        // Seen again without them, they stay known.
        keeps(&own, &[model("opus", "Opus 2")], &[]).unwrap();
        assert!(unknown(&own, &models).is_empty());
        let (_, list) = type_in(&said(None, None), "");
        assert!(
            list.contains("max  MAX") && !list.contains("A\nB"),
            "{list}"
        );
        for (most, usual, typed) in [
            ("high", None, "y\n"),
            ("ultra", None, "yes\n"),
            ("high", Some("max"), "yes\n"),
        ] {
            assert!(!type_in(&said(Some(most), usual), typed).0, "{most}");
            assert!(ai(&own).models[0].efforts.is_empty());
        }
        let (well, why) = type_in(&said(Some("high"), Some("low")), "yes\n");
        assert!(well, "{why}");
        let its = ai(&own).models.remove(0);
        assert_eq!(its.efforts, [level("low"), level("medium"), level("high")]);
        assert_eq!(its.usual_effort.as_deref(), Some("low"));
        // And without a word, the usual one is the most.
        assert!(type_in(&said(Some("medium"), None), "yes\n").0);
        assert_eq!(ai(&own).models[0].usual_effort.as_deref(), Some("medium"));

        let none = Said {
            none: true,
            ..said(None, None)
        };
        assert!(type_in(&none, "").0);
        assert_eq!(ai(&own).models, [model("opus", "Opus")]);
    }
}
