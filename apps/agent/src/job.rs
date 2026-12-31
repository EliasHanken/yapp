//! One job, as people see it: what the agent promised, how far it is, and what came of it. It's kept
//! as data, so that a card or a page can show the same later. **All words for people are in
//! [`shown`].**
//!
//! What the AI wrote is [`Theirs`] from the moment it comes in: cleaned, short, and never like a line
//! of the program's own, or like what somebody else said.

pub mod shown;
mod theirs;

use std::cmp::Ordering;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use yapp_domain::MessageId;

use crate::own::{Kind, Own};
pub use theirs::Theirs;

const TITLE_CHARS: usize = 60;
const SENTENCE_CHARS: usize = 200;
const STEP_CHARS: usize = 80;
const RESULT_CHARS: usize = 2000;
const LINE_CHARS: usize = 200;
/// What nobody checked.
const OPEN_CHARS: usize = 400;
const STEPS: usize = 30;
const DECIDED: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// The order it's from.
    pub order: MessageId,
    #[serde(with = "time::serde::rfc3339")]
    pub began: OffsetDateTime,
    /// The message that shows it and changes, once it's there.
    pub message: Option<MessageId>,
    /// What it's called, in a few words.
    pub title: Option<Theirs>,
    /// When the agent thinks it's done, in its words.
    pub until: Option<Theirs>,
    pub promise: Option<Promise>,
    pub steps: Vec<Step>,
    /// Something can be looked at already.
    pub ready: Option<Theirs>,
    pub result: Option<Outcome>,
    /// What was really checked. **Never from the AI's own word.** Nothing here checks yet.
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Promise {
    pub will: Theirs,
    pub you_get: Theirs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub title: Theirs,
    pub how: How,
}

/// Where the agent is with a step, by what it says. It's no check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    Past,
    Now,
    Open,
}

/// How it came out, in the agent's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub what: Theirs,
    /// There was more of it, or of what nobody checked, than a message takes. The page has all.
    #[serde(default)]
    pub is_cut: bool,
    pub place: Option<Theirs>,
    pub decided_for_you: Vec<Theirs>,
    /// Nothing, if it said that it left nothing open.
    pub not_checked: Option<Theirs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub what: String,
    pub by: By,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum By {
    Program,
    Agent(String),
    Person(String),
}

/// What the AI has to say to be understood, if it said something else.
type No = String;

impl Job {
    pub fn new(order: MessageId, began: OffsetDateTime) -> Job {
        Job {
            order,
            began,
            message: None,
            title: None,
            until: None,
            promise: None,
            steps: Vec::new(),
            ready: None,
            result: None,
            checks: Vec::new(),
        }
    }

    /// The AI promises something. Whether it promised something else before.
    pub fn begins(&mut self, with: &Value, secrets: &[String]) -> Result<bool, No> {
        let promise = Promise {
            will: promised(with, "will", secrets)?,
            you_get: promised(with, "you_get", secrets)?,
        };
        self.plans(list(with, "steps").map(|title| (title, How::Open)), secrets);
        self.title = line(with, "title", TITLE_CHARS, secrets);
        self.until = line(with, "until", TITLE_CHARS, secrets);
        let changed = self.promise.as_ref().is_some_and(|was| *was != promise);
        self.promise = Some(promise);
        Ok(changed)
    }

    /// The plan as it is now. An empty one takes none away.
    pub fn plans<'a>(&mut self, steps: impl Iterator<Item = (&'a str, How)>, secrets: &[String]) {
        let step = |(title, how)| {
            let title = Theirs::plain_line(title, STEP_CHARS, secrets)?;
            Some(Step { title, how })
        };
        let steps: Vec<_> = steps.filter_map(step).take(STEPS).collect();
        if !steps.is_empty() {
            self.steps = steps;
        }
    }

    /// The AI is at `step` of its plan, counted from one, and past those before.
    pub fn is_at(&mut self, with: &Value) -> Result<(), No> {
        let at = with["step"]
            .as_u64()
            .and_then(|at| usize::try_from(at).ok());
        let at = at.filter(|at| (1..=self.steps.len()).contains(at));
        let at = at.ok_or_else(|| {
            let last = self.steps.len();
            format!("`step` is a number from 1 to {last}, by the steps you gave with begin.")
        })?;
        for (n, step) in self.steps.iter_mut().enumerate() {
            step.how = match (n + 1).cmp(&at) {
                Ordering::Less => How::Past,
                Ordering::Equal => How::Now,
                Ordering::Greater => How::Open,
            };
        }
        Ok(())
    }

    pub fn is_ready(&mut self, with: &Value, secrets: &[String]) -> Result<(), No> {
        self.ready = Some(need(with, "what", LINE_CHARS, secrets)?);
        Ok(())
    }

    pub fn finishes(&mut self, with: &Value, secrets: &[String]) -> Result<(), No> {
        let what = with["result"].as_str().unwrap_or_default();
        let whole = Theirs::text(what, usize::MAX, secrets);
        let what = Theirs::text(what, RESULT_CHARS, secrets).ok_or("`result` is missing.")?;
        let mut is_cut = whole.as_ref() != Some(&what);
        let open = with["not_checked"].as_str().unwrap_or_default().trim();
        let open = match open.trim_end_matches('.').to_lowercase().as_str() {
            "" => {
                return Err(
                    "`not_checked` is missing. Say what nobody tried, or “nothing I know \
                            of”."
                        .to_owned(),
                );
            }
            "nothing" | "nothing i know of" | "none" => None,
            _ => {
                let line = Theirs::line(open, OPEN_CHARS, secrets);
                is_cut |= line != Theirs::line(open, usize::MAX, secrets);
                line
            }
        };
        let decided = list(with, "decided_for_you");
        let decided = decided.filter_map(|one| Theirs::line(one, LINE_CHARS, secrets));
        self.result = Some(Outcome {
            what,
            is_cut,
            place: with["where"]
                .as_str()
                .and_then(|place| Theirs::place(place, LINE_CHARS, secrets)),
            decided_for_you: decided.take(DECIDED).collect(),
            not_checked: open,
        });
        Ok(())
    }

    /// The one that was going on when the program ended, if it did.
    pub fn left(own: &Own) -> Option<Job> {
        let left = std::fs::read_to_string(file(own)).ok()?;
        serde_json::from_str(&left).ok()
    }

    pub fn keep(&self, own: &Own) -> anyhow::Result<()> {
        own.put(&file(own), &serde_json::to_string(self)?, Kind::Kept)
    }

    /// It's over, so there's nothing to come back to.
    pub fn forget(own: &Own) {
        let _ = std::fs::remove_file(file(own));
    }
}

fn file(own: &Own) -> PathBuf {
    own.path().join("job.json")
}

/// Which file it's about belongs to a promise, as to the result.
fn promised(with: &Value, name: &str, secrets: &[String]) -> Result<Theirs, No> {
    let text = with[name].as_str().unwrap_or_default();
    Theirs::line(text, SENTENCE_CHARS, secrets).ok_or_else(|| format!("`{name}` is missing."))
}

fn need(with: &Value, name: &str, most: usize, secrets: &[String]) -> Result<Theirs, No> {
    line(with, name, most, secrets).ok_or_else(|| format!("`{name}` is missing."))
}

fn line(with: &Value, name: &str, most: usize, secrets: &[String]) -> Option<Theirs> {
    Theirs::plain_line(with[name].as_str()?, most, secrets)
}

fn list<'a>(with: &'a Value, name: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    let all = with[name].as_array().map_or(&[][..], Vec::as_slice);
    all.iter().filter_map(Value::as_str)
}
