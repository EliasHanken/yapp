//! What an agent's owner chose with an order (ADR-0022, 18): whether it only answers, makes a plan or
//! builds, with which model, and how hard that one thinks.
//!
//! **A choice only ever narrows.** What the agent may do at all is its owner's word at this computer
//! ([`crate::level`]) and the walls that were tried here ([`May::today`]). An order gets the smaller of
//! the two, and a word that comes behind one never makes it wider.

use yapp_bot::types::AgentWay;

use crate::bridge::May;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    /// None is an order as it always was: what the agent may do.
    pub way: Option<AgentWay>,
    /// The id of a model. None is the usual one.
    pub model: Option<String>,
    /// The id of how hard it thinks. None is the model's usual one.
    pub effort: Option<String>,
}

impl Choice {
    /// Nothing may come of it but words. So it is for a way that this program doesn't know.
    pub fn only_looks(&self) -> bool {
        !matches!(self.way, None | Some(AgentWay::Build))
    }

    pub fn is_a_plan(&self) -> bool {
        self.way == Some(AgentWay::Plan)
    }

    /// Whether a word with this choice can go into a job that began with the choice `of`. Any other
    /// waits for a turn of its own, which then begins with walls of its own.
    pub fn goes_into(&self, of: &Choice) -> bool {
        let same_way = match self.way {
            None => true,
            Some(AgentWay::Build) => !of.only_looks(),
            way => way == of.way,
        };
        same_way
            && (self.model.is_none() || self.model == of.model)
            && (self.effort.is_none() || self.effort == of.effort)
    }

    /// Said behind an order with the choice `before`. What it leaves open is as it was there.
    pub fn behind(self, before: &Choice) -> Choice {
        // Another model has efforts of its own.
        let same_model = self.model.is_none() || self.model == before.model;
        let effort = before.effort.clone().filter(|_| same_model);
        Choice {
            way: self.way.or(before.way),
            effort: self.effort.or(effort),
            model: self.model.or_else(|| before.model.clone()),
        }
    }
}

impl May {
    /// The smaller of what it may do and what was chosen.
    pub fn narrowed(self, choice: &Choice) -> May {
        match choice.only_looks() {
            true => May::LookOnly,
            false => self,
        }
    }

    /// What's really done then.
    pub fn way(self, choice: &Choice) -> AgentWay {
        match (choice.is_a_plan(), self.narrowed(choice)) {
            (true, _) => AgentWay::Plan,
            (false, May::LookOnly) => AgentWay::Ask,
            (false, May::WorkInItsFolder | May::Build) => AgentWay::Build,
        }
    }

    /// What there is to choose from.
    pub fn ways(self) -> Vec<AgentWay> {
        let mut ways = vec![AgentWay::Ask, AgentWay::Plan];
        if self != May::LookOnly {
            ways.push(AgentWay::Build);
        }
        ways
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentWay::{Ask, Build, Plan, Unknown};

    fn way(way: Option<AgentWay>) -> Choice {
        Choice {
            way,
            ..Choice::default()
        }
    }

    #[test]
    fn a_choice_never_gives_more_than_there_is() {
        for may in [May::LookOnly, May::WorkInItsFolder, May::Build] {
            for narrow in [Ask, Plan, Unknown] {
                assert_eq!(may.narrowed(&way(Some(narrow))), May::LookOnly);
            }
            for as_it_is in [None, Some(Build)] {
                assert_eq!(may.narrowed(&way(as_it_is)), may);
            }
        }
        assert_eq!(May::LookOnly.way(&way(Some(Build))), Ask);
        assert_eq!(May::Build.way(&way(Some(Unknown))), Ask);
        assert_eq!(May::Build.way(&way(Some(Plan))), Plan);
        assert_eq!(May::WorkInItsFolder.way(&way(None)), Build);
        assert!(!May::LookOnly.ways().contains(&Build));
    }

    /// Into a job that began as `job`, or else behind it.
    #[test]
    fn a_word_behind_an_order_never_makes_it_wider() {
        for (word, job, goes_in, becomes) in [
            (None, Some(Ask), true, Some(Ask)),
            (None, Some(Plan), true, Some(Plan)),
            (None, None, true, None),
            (Some(Build), Some(Ask), false, Some(Build)),
            (Some(Build), Some(Unknown), false, Some(Build)),
            (Some(Build), None, true, Some(Build)),
            (Some(Ask), Some(Plan), false, Some(Ask)),
            (Some(Ask), None, false, Some(Ask)),
            (Some(Plan), Some(Plan), true, Some(Plan)),
        ] {
            let (word, job) = (way(word), way(job));
            assert_eq!(word.goes_into(&job), goes_in, "{word:?} {job:?}");
            assert_eq!(word.behind(&job).way, becomes);
        }
        let with = |model: &str| Choice {
            model: Some(model.to_owned()),
            ..Choice::default()
        };
        assert!(!with("opus").goes_into(&with("haiku")));
        assert_eq!(way(None).behind(&with("haiku")), with("haiku"));
        let thinks = |model: Option<&str>, effort: &str| Choice {
            way: None,
            model: model.map(str::to_owned),
            effort: Some(effort.to_owned()),
        };
        assert!(!thinks(None, "max").goes_into(&thinks(None, "low")));
        assert!(!thinks(None, "max").goes_into(&way(None)));
        assert!(way(None).goes_into(&thinks(None, "low")));
        let low = thinks(Some("haiku"), "low");
        assert_eq!(way(None).behind(&low), low);
        assert_eq!(with("haiku").behind(&low), low);
        assert_eq!(with("opus").behind(&low), with("opus"));
        let max = thinks(None, "max").behind(&low);
        assert_eq!(max, thinks(Some("haiku"), "max"));
    }
}
