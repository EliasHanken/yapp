//! What the AI is at, out of what its tool tells: a kind of work, and how many helpers. Nothing else of
//! a step is kept here, so nothing else can get out.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;
use yapp_bot::types::{AgentDoingKind, SayAgentDoingRequest, helpers_of};

use crate::acp::{How, Tells};

/// A thought comes in many parts. If none came for so long, it's over.
const THINKS_FOR: Duration = Duration::from_secs(5);
/// So many open steps are kept. A tool may forget to say that one ended.
const OPEN: usize = 64;

#[derive(Debug, Default)]
pub struct AtWork {
    /// The steps that are open, the newest last. None of a helper's: then the word is "helpers".
    open: VecDeque<(String, AgentDoingKind)>,
    /// The last part of a thought, if nothing came after it.
    thought: Option<Instant>,
}

impl AtWork {
    pub fn hears(&mut self, told: &Tells, now: Instant) {
        match told {
            Tells::Thinks => self.thought = Some(now),
            Tells::Said(_) => self.thought = None,
            Tells::Step(step) => {
                let at = self.open.iter().position(|(id, _)| *id == step.id);
                let is_over = matches!(step.how, Some(How::Done | How::Failed));
                match (at, step.does) {
                    (Some(at), _) if is_over => drop(self.open.remove(at)),
                    (Some(at), Some(does)) => self.open[at].1 = does,
                    (None, Some(does)) if step.begins && !is_over => self.begins(&step.id, does),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn begins(&mut self, id: &str, does: AgentDoingKind) {
        self.thought = None;
        // It does nothing beside compacting, so that's over, whether it was said or not.
        self.open
            .retain(|(_, kind)| *kind != AgentDoingKind::Compacting);
        if self.open.len() >= OPEN {
            self.open.pop_front();
        }
        self.open.push_back((id.to_owned(), does));
    }

    /// The one word for it, if the AI also `asks` its person something, or has so many `helpers`.
    pub fn word(&self, asks: bool, helpers: usize, now: Instant) -> SayAgentDoingRequest {
        let compacts = |(_, kind): &(String, AgentDoingKind)| *kind == AgentDoingKind::Compacting;
        let thinks = |at: Instant| now.duration_since(at) < THINKS_FOR;
        let kind = if asks {
            AgentDoingKind::WaitingForYes
        } else if self.open.iter().any(compacts) {
            AgentDoingKind::Compacting
        } else if helpers > 0 {
            AgentDoingKind::Helpers
        } else if let Some((_, kind)) = self.open.back() {
            *kind
        } else if self.thought.is_some_and(thinks) {
            AgentDoingKind::Thinking
        } else {
            AgentDoingKind::Working
        };
        let helpers = u32::try_from(helpers).unwrap_or(u32::MAX);
        SayAgentDoingRequest {
            kind,
            helpers: helpers_of(kind, Some(helpers)),
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_bot::types::MOST_HELPERS;

    use super::*;
    use crate::acp::Step;

    fn step(id: &str, does: Option<AgentDoingKind>, how: Option<How>) -> Tells {
        Tells::Step(Step {
            id: id.to_owned(),
            begins: does.is_some(),
            kind: None,
            does,
            file: Some("/shop/secret.txt".to_owned()),
            how,
            refused: false,
        })
    }

    fn begins(id: &str, does: AgentDoingKind) -> Tells {
        step(id, Some(does), Some(How::Open))
    }

    #[test]
    fn of_several_the_most_important_is_said() {
        let now = Instant::now();
        let mut at_work = AtWork::default();
        let is = |at_work: &AtWork, asks, helpers| at_work.word(asks, helpers, now).kind;
        assert_eq!(is(&at_work, false, 0), AgentDoingKind::Working);
        at_work.hears(&begins("1", AgentDoingKind::Reading), now);
        at_work.hears(&Tells::Thinks, now);
        assert_eq!(is(&at_work, false, 0), AgentDoingKind::Reading);
        at_work.hears(&begins("2", AgentDoingKind::Running), now);
        assert_eq!(is(&at_work, false, 0), AgentDoingKind::Running);
        assert_eq!(is(&at_work, false, 1), AgentDoingKind::Helpers);
        at_work.hears(&begins("3", AgentDoingKind::Compacting), now);
        assert_eq!(is(&at_work, false, 1), AgentDoingKind::Compacting);
        assert_eq!(is(&at_work, true, 1), AgentDoingKind::WaitingForYes);
        // And back again, as each of them ends.
        at_work.hears(&step("3", None, Some(How::Failed)), now);
        assert_eq!(is(&at_work, false, 1), AgentDoingKind::Helpers);
        at_work.hears(&step("2", None, Some(How::Done)), now);
        assert_eq!(is(&at_work, false, 0), AgentDoingKind::Reading);
        at_work.hears(&step("1", None, Some(How::Done)), now);
        assert_eq!(is(&at_work, false, 0), AgentDoingKind::Working);
    }

    #[test]
    fn a_thought_is_over_when_something_comes_after_it_or_nothing_for_a_while() {
        let now = Instant::now();
        let mut at_work = AtWork::default();
        let is = |at_work: &AtWork, now| at_work.word(false, 0, now).kind;
        at_work.hears(&Tells::Thinks, now);
        assert_eq!(is(&at_work, now), AgentDoingKind::Thinking);
        assert_eq!(is(&at_work, now + THINKS_FOR), AgentDoingKind::Working);
        at_work.hears(&Tells::Said("So".to_owned()), now);
        assert_eq!(is(&at_work, now), AgentDoingKind::Working);
        at_work.hears(&Tells::Thinks, now);
        at_work.hears(&begins("1", AgentDoingKind::Reading), now);
        at_work.hears(&step("1", None, Some(How::Done)), now);
        assert_eq!(is(&at_work, now), AgentDoingKind::Working);
    }

    /// A step that's over, or a helper's, isn't there again because something more is told of it.
    #[test]
    fn only_a_step_that_began_is_open() {
        let now = Instant::now();
        let mut at_work = AtWork::default();
        let more = |does| {
            Tells::Step(Step {
                id: "1".to_owned(),
                begins: false,
                kind: None,
                does,
                file: None,
                how: None,
                refused: false,
            })
        };
        at_work.hears(&more(Some(AgentDoingKind::Reading)), now);
        at_work.hears(&step("helpers", None, Some(How::Open)), now);
        assert!(at_work.open.is_empty());
        at_work.hears(&begins("1", AgentDoingKind::Working), now);
        at_work.hears(&more(Some(AgentDoingKind::Searching)), now);
        at_work.hears(&more(None), now);
        let word = at_work.word(false, 0, now);
        assert_eq!(word.kind, AgentDoingKind::Searching);
        for n in 0..2 * OPEN {
            at_work.hears(&begins(&format!("n{n}"), AgentDoingKind::Reading), now);
        }
        assert_eq!(at_work.open.len(), OPEN);
    }

    /// The tool may not say that it's done compacting.
    #[test]
    fn whoever_begins_a_step_no_longer_compacts() {
        let now = Instant::now();
        let mut at_work = AtWork::default();
        at_work.hears(&begins("1", AgentDoingKind::Compacting), now);
        at_work.hears(&begins("2", AgentDoingKind::Editing), now);
        assert_eq!(
            at_work.word(false, 0, now).kind,
            AgentDoingKind::Editing,
            "{at_work:?}"
        );
    }

    #[test]
    fn helpers_are_counted_and_only_they() {
        let now = Instant::now();
        let at_work = AtWork::default();
        assert_eq!(at_work.word(false, 3, now).helpers, Some(3));
        assert_eq!(at_work.word(false, 300, now).helpers, Some(MOST_HELPERS));
        assert_eq!(at_work.word(true, 3, now).helpers, None);
        assert_eq!(at_work.word(false, 0, now).helpers, None);
    }
}
