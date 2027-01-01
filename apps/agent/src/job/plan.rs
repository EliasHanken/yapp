//! The steps of a [`Job`], and where the AI is with them, by what it says.
//!
//! **A step ends only by a word about whoever does it.** With helpers several are under way at once, and
//! one that a helper begins says nothing of the others.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use yapp_bot::types::MOST_HELPERS;

use super::{Job, No, says_nothing};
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
    /// It's past, and didn't work.
    #[serde(default)]
    pub failed: bool,
    /// The number of the later step that's done in its place, if it failed. The first step is 1.
    #[serde(default)]
    pub instead: Option<usize>,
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
            failed: false,
            instead: None,
        }
    }

    /// Whether it's behind the AI and worked.
    pub fn is_done(&self) -> bool {
        self.how == How::Past && !self.failed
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
            let failed = self.steps.iter().filter(was).any(|step| step.failed);
            let by = self.steps.iter().find(was).and_then(|step| step.by);
            Some(Step {
                how: match how {
                    How::Past if refused => How::Open,
                    // The AI said so itself. It's another try only if it's at it now.
                    How::Open if failed => How::Past,
                    how => how,
                },
                refused,
                by: by.filter(|_| how != How::Open || failed),
                failed: failed && how != How::Now,
                ..Step::new(title, how)
            })
        };
        let steps: Vec<_> = steps.filter_map(step).take(STEPS).collect();
        if !steps.is_empty() {
            let before = std::mem::replace(&mut self.steps, steps);
            self.keeps_ways_round(&before);
        }
    }

    /// The AI's own list doesn't have the steps that we put in for those that failed `before`.
    fn keeps_ways_round(&mut self, before: &[Step]) {
        for was in before {
            let way = was.instead.and_then(|number| before.get(number - 1));
            let same = |step: &Step| step.failed && step.title == was.title;
            let (Some(way), Some(at)) = (way, self.steps.iter().position(same)) else {
                continue;
            };
            let later = self.steps.iter().skip(at + 1);
            let there = later.clone().position(|step| step.title == way.title);
            if let Some(there) = there {
                self.steps[at].instead = Some(at + 1 + there + 1);
            } else if self.steps.len() < STEPS {
                let mut way = Step {
                    instead: None,
                    ..way.clone()
                };
                if way.how == How::Now && self.steps.iter().any(|step| step.how == How::Now) {
                    way.is_left();
                }
                self.puts_after(at, way);
            }
        }
    }

    /// `way` is done in place of the step at `at`, right after it. The numbers of those behind it change.
    fn puts_after(&mut self, at: usize, way: Step) {
        let number = at + 2;
        for step in &mut self.steps {
            step.instead = step
                .instead
                .map(|other| other + usize::from(other >= number));
        }
        self.steps.insert(at + 1, way);
        if self.steps[at].failed {
            self.steps[at].instead = Some(number);
        }
    }

    /// The AI is at `step` of its plan, counted from one, or its `helper` is. Or that step didn't work, and
    /// `instead` says what's done in its place: then the AI has to hear the numbers as they are now.
    /// `helped` is whether a helper works, by what the AI tool itself says.
    pub fn is_at(
        &mut self,
        with: &Value,
        helped: bool,
        secrets: &[String],
    ) -> Result<Option<String>, No> {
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
        let instead = with["instead"].as_str().map(str::trim);
        match instead.filter(|instead| !instead.is_empty()) {
            Some(instead) => self.didnt_work(at, by, instead, helped, secrets).map(Some),
            None => {
                self.comes_to(at, by, helped);
                Ok(None)
            }
        }
    }

    fn comes_to(&mut self, at: usize, by: Option<u32>, helped: bool) {
        for (n, step) in self.steps.iter_mut().enumerate() {
            if n == at {
                // It's tried again, if it was refused or didn't work.
                *step = Step {
                    by,
                    ..Step::new(step.title.clone(), How::Now)
                };
                continue;
            }
            match (by, step.by) {
                _ if step.failed => {}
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

    /// The step at `at` didn't work, and `instead` is done in its place. What the AI is told.
    fn didnt_work(
        &mut self,
        at: usize,
        by: Option<u32>,
        instead: &str,
        helped: bool,
        secrets: &[String],
    ) -> Result<String, No> {
        let number = at + 1;
        if let Some(there) = self.steps[at].instead {
            return Err(format!(
                "You said already that step {number} didn't work, and step {there} is done in its place. \
                 If that one didn't work either, call this with its number."
            ));
        }
        let way = match says_nothing(instead) {
            true => None,
            false => Some(Theirs::plain_line(instead, STEP_CHARS, secrets).ok_or(
                "`instead` has no words that can be shown. Say in a few plain words what you do in \
                 place of that step.",
            )?),
        };
        let step = &mut self.steps[at];
        let stands = match step.refused {
            true => {
                step.how = How::Open;
                format!("Step {number} stays open, as it needed something that wasn't allowed.")
            }
            false => {
                (step.how, step.failed) = (How::Past, true);
                format!("Step {number} is shown as one that didn't work.")
            }
        };
        let Some(way) = way else {
            return Ok(format!("{stands} Call now with the step you come to next."));
        };
        if self.steps.len() >= STEPS {
            return Ok(format!(
                "{stands} A plan has {STEPS} steps at most, so what you do in its place isn't one. Call \
                 now with the step you come to next."
            ));
        }
        self.puts_after(at, Step::new(way, How::Open));
        self.comes_to(at + 1, by, helped);
        let mut told = format!("{stands} What you do in its place is step {} now.", at + 2);
        let moved = self.steps.iter().enumerate().skip(at + 2);
        let moved = moved.map(|(n, step)| format!("{}. {}", n + 1, step.title.as_str()));
        let moved = moved.collect::<Vec<_>>().join("; ");
        if !moved.is_empty() {
            told += &format!(" The numbers after it changed: {moved}");
        }
        Ok(told)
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
