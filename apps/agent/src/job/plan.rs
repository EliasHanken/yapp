//! The steps of a [`Job`], and where the AI is with them, by what it says.
//!
//! **A step ends only by a word about whoever does it.** With helpers several are under way at once, and
//! one that a helper begins says nothing of the others.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use yapp_bot::types::MOST_HELPERS;

use super::{Job, No};
use crate::job::Theirs;

const STEP_CHARS: usize = 80;
const STEPS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub title: Theirs,
    pub how: How,
    /// Something that it needed wasn't allowed. So it isn't past it by going on.
    #[serde(default)]
    pub refused: bool,
    /// The number of the helper that does it. Nothing if the AI does it itself.
    #[serde(default)]
    pub by: Option<u32>,
}

/// Where the agent is with a step, by what it says. It's no check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    Past,
    Now,
    Open,
}

impl Step {
    fn new(title: Theirs, how: How) -> Step {
        Step {
            title,
            how,
            refused: false,
            by: None,
        }
    }

    /// Whoever did it goes on to another.
    fn is_left(&mut self) {
        self.how = match self.refused {
            true => How::Open,
            false => How::Past,
        };
    }
}

impl Job {
    /// The plan as it is now. An empty one takes none away.
    pub fn plans<'a>(&mut self, steps: impl Iterator<Item = (&'a str, How)>, secrets: &[String]) {
        let step = |(title, how)| {
            let title = Theirs::plain_line(title, STEP_CHARS, secrets)?;
            let was = |step: &&Step| step.title == title;
            let refused = self.steps.iter().filter(was).any(|step| step.refused);
            let by = self.steps.iter().find(was).and_then(|step| step.by);
            Some(Step {
                how: match how {
                    How::Past if refused => How::Open,
                    how => how,
                },
                refused,
                by: by.filter(|_| how != How::Open),
                ..Step::new(title, how)
            })
        };
        let steps: Vec<_> = steps.filter_map(step).take(STEPS).collect();
        if !steps.is_empty() {
            self.steps = steps;
        }
    }

    /// The AI is at `step` of its plan, counted from one, or its `helper` is. `helped` is whether a helper
    /// works, by what the AI tool itself says.
    pub fn is_at(&mut self, with: &Value, helped: bool) -> Result<(), No> {
        let at = with["step"].as_u64();
        let at = at.and_then(|at| usize::try_from(at).ok()?.checked_sub(1));
        let at = at.filter(|at| *at < self.steps.len());
        let at = at.ok_or_else(|| {
            let last = self.steps.len();
            format!("`step` is a number from 1 to {last}, by the steps you gave with begin.")
        })?;
        let by = match &with["helper"] {
            Value::Null => None,
            by => {
                let by = by.as_u64().and_then(|by| u32::try_from(by).ok());
                let by = by.filter(|by| (1..=MOST_HELPERS).contains(by));
                Some(by.ok_or_else(|| {
                    format!(
                        "`helper` is a number from 1 to {MOST_HELPERS}. Leave it out for a step that \
                         you do yourself."
                    )
                })?)
            }
        };
        self.comes_to(at, by, helped);
        Ok(())
    }

    fn comes_to(&mut self, at: usize, by: Option<u32>, helped: bool) {
        for (n, step) in self.steps.iter_mut().enumerate() {
            if n == at {
                // It's tried again, if it was refused.
                *step = Step {
                    by,
                    ..Step::new(step.title.clone(), How::Now)
                };
                continue;
            }
            match (by, step.by) {
                // The AI itself goes one after the other.
                (None, None) if n < at => step.is_left(),
                (None, None) => step.how = How::Open,
                // It goes on past a helper's only once none works any more.
                (None, Some(_)) if n < at && !helped && step.how == How::Now => step.is_left(),
                (Some(by), Some(its)) if by == its && step.how == How::Now => step.is_left(),
                _ => {}
            }
        }
    }

    /// Something that the step it's at needs wasn't allowed. If several are under way it isn't known whose
    /// that was, so none of them counts as done by going on.
    pub fn is_refused(&mut self) {
        let at = self.steps.iter_mut().filter(|step| step.how == How::Now);
        at.for_each(|step| step.refused = true);
    }
}

#[cfg(test)]
mod tests;
