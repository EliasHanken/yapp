//! What an agent's job page says ([`Work`]), read from the blocks that the server writes it in. How
//! the page is drawn is in `work/drawing.rs`.
//!
//! **Only what the page says:** a step is one of its plan's, a number one of its own.

mod drawing;
#[cfg(test)]
mod tests;

use yapp_client_core::panels::PanelPage;
use yapp_protocol::agent_tabs::StepStands;
use yapp_protocol::panels::{PanelRow, RowTone};
use yapp_protocol::widgets::WidgetNode;

pub(super) use drawing::Kept;

/// How a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stands {
    Working,
    /// It needs a yes.
    Waits,
    Done,
    Stopped,
    /// Over, and not as it should be.
    Trouble,
}

/// What the server calls a job that waits. One that isn't finished has the same tone.
const WAITS: &str = "Waits for its owner";

/// What the agent's program begins its last word with, of a job that isn't finished
/// (`apps/agent/src/job/shown.rs`).
const NOT_ALL: [&str; 2] = ["Needs you:", "Not all of it is done."];

/// Why a job was cut off, in the server's own words.
const PROGRAM_ENDED: &str = "Its program ended in the middle";

impl Stands {
    pub(super) fn is_over(self) -> bool {
        !matches!(self, Stands::Working | Stands::Waits)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepIs {
    Past,
    Now,
    /// The job is over, and it was at this one.
    Unfinished,
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Step {
    /// Its place in the plan, from 1.
    pub n: usize,
    pub title: String,
    pub is: StepIs,
    /// The number of the helper that does it, if the server said.
    pub by: Option<u32>,
    /// It didn't work, as the agent says. Then it's `Past`.
    pub failed: bool,
    /// The place of the later step that was done for it.
    pub instead: Option<usize>,
    /// How far it is, and of how many.
    pub count: Option<(u32, u32)>,
    /// Known by its words, and not its place: one put in before it makes it no other step.
    pub key: String,
}

/// What a job's page says.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Work {
    pub stands: Stands,
    /// The same in the server's words.
    pub word: String,
    /// "Kim asked for it".
    pub asked: String,
    /// What else there's to say of how it stands: "It took 12 minutes".
    pub more: Option<String>,
    /// How many steps are done, and how many there are.
    pub count: Option<(u32, u32)>,
    pub steps: Vec<Step>,
    /// What comes of it, in the agent's words.
    pub sentence: Option<String>,
    /// What nobody checked, in the agent's words.
    pub not_checked: Option<String>,
    pub files: Vec<PanelRow>,
    /// What there's to say of files that aren't named.
    pub of_files: Vec<String>,
    /// What this app doesn't know as part of a job. It's drawn as on any panel.
    pub rest: Vec<WidgetNode>,
}

impl Work {
    /// What the page with this `content` says of a job that's `over`; nothing if the server didn't
    /// write it as one.
    pub(super) fn read(content: &[WidgetNode], over: bool) -> Option<Work> {
        let (first, content) = content.split_first()?;
        let WidgetNode::Rows { rows } = first else {
            return None;
        };
        let [top] = rows.as_slice() else { return None };
        if top.id != "job" {
            return None;
        }
        let waits = top.value.as_deref() == Some(WAITS);
        let stands = match (top.tone?, over) {
            // Read before the job was over: how it ended isn't on it.
            (RowTone::Warning, true) if waits => Stands::Waits,
            (RowTone::Busy, _) => Stands::Working,
            (RowTone::Warning, false) => Stands::Waits,
            (RowTone::Good, _) => Stands::Done,
            (RowTone::Off, _) => Stands::Stopped,
            (RowTone::Warning, true) | (RowTone::Bad, _) => Stands::Trouble,
            (RowTone::Unsure | RowTone::Unknown, _) => return None,
        };
        let (asked, more) = asked(top.note.as_deref().unwrap_or_default());
        let mut work = Work {
            stands,
            word: top.value.clone().unwrap_or_default(),
            asked,
            more,
            count: top.value_note.as_deref().and_then(count),
            steps: Vec::new(),
            sentence: None,
            not_checked: None,
            files: Vec::new(),
            of_files: Vec::new(),
            rest: Vec::new(),
        };
        work.take(content);
        // Where the agent had no last word, the page keeps what was to come of it. Nothing did.
        let has_last_word = |words: &String| match top.tone {
            Some(RowTone::Off | RowTone::Bad) => false,
            Some(RowTone::Warning) if over => NOT_ALL.iter().any(|known| words.starts_with(known)),
            _ => true,
        };
        work.sentence = work.sentence.filter(has_last_word);
        Some(work)
    }

    /// Why it was cut off. Only the words that are known: anything else may be somebody's.
    pub(super) fn why_cut_off(&self) -> Option<&str> {
        let why = self.more.as_deref().filter(|why| *why == PROGRAM_ENDED);
        why.filter(|_| self.stands == Stands::Trouble)
    }

    /// What a job's `page` says. The steps are those the server names beside it, if it does: it
    /// keeps them once all are done, and says who does them.
    pub(super) fn of(page: &PanelPage, over: bool) -> Option<Work> {
        let mut work = Work::read(&page.content, over)?;
        let named = page.job.as_ref().map(|job| job.steps.as_slice());
        if let Some(named) = named.filter(|steps| !steps.is_empty()) {
            work.steps.clear();
            for step in named {
                let is = match step.how {
                    StepStands::Past => StepIs::Past,
                    StepStands::Now => StepIs::Now,
                    StepStands::Unfinished => StepIs::Unfinished,
                    StepStands::Open | StepStands::Unknown => StepIs::Open,
                };
                work.steps.push(Step {
                    failed: step.failed,
                    instead: step.instead.map(|n| n as usize),
                    count: step.count.map(|count| (count.done, count.of)),
                    ..work.step(step.title.clone(), is, step.by)
                });
            }
        }
        Some(work)
    }

    fn take(&mut self, content: &[WidgetNode]) {
        // A heading goes with what's under it, which says what it is by itself.
        let mut heading = None;
        for node in content {
            let known = match node {
                WidgetNode::Heading { .. } => {
                    self.rest.extend(heading.replace(node.clone()));
                    continue;
                }
                WidgetNode::Rows { rows } => self.take_rows(rows),
                WidgetNode::Text { text, small, .. } => match (small, &self.sentence) {
                    (true, _) => {
                        self.of_files.push(text.clone());
                        true
                    }
                    (false, None) => {
                        self.sentence = Some(text.clone());
                        true
                    }
                    (false, Some(_)) => false,
                },
                _ => false,
            };
            let heading = heading.take().filter(|_| !known);
            self.rest.extend(heading);
            if !known {
                self.rest.push(node.clone());
            }
        }
        self.rest.extend(heading);
    }

    /// Whether these are a job's.
    fn take_rows(&mut self, rows: &[PanelRow]) -> bool {
        let all = |begins: &str| rows.iter().all(|row| row.id.starts_with(begins));
        if all("step-") {
            for row in rows {
                let is = match row.tone {
                    Some(RowTone::Good) => StepIs::Past,
                    Some(RowTone::Busy) => StepIs::Now,
                    Some(RowTone::Off) => StepIs::Unfinished,
                    _ => StepIs::Open,
                };
                let step = self.step(row.title.clone().unwrap_or_default(), is, None);
                self.steps.push(step);
            }
        } else if all("file-") {
            self.files.extend(rows.iter().cloned());
        } else if let [row] = rows
            && row.id == "not-checked"
            && row.note.is_some()
        {
            self.not_checked = row.note.clone();
        } else {
            return false;
        }
        true
    }

    /// The next step of the plan.
    fn step(&self, title: String, is: StepIs, by: Option<u32>) -> Step {
        let same = self.steps.iter().filter(|step| step.title == title);
        Step {
            n: self.steps.len() + 1,
            key: format!("step-{}-{title}", same.count()),
            title,
            is,
            by,
            failed: false,
            instead: None,
            count: None,
        }
    }

    /// How many files changed, in words.
    pub(super) fn files_said(&self) -> Option<String> {
        let more = match self.of_files.is_empty() {
            true => "",
            false => " and more",
        };
        Some(match self.files.len() {
            0 => return None,
            1 => format!("1 file{more} changed"),
            many => format!("{many} files{more} changed"),
        })
    }

    /// The lists and other blocks that the page's keys go to, as they're drawn: what's left over
    /// first, then the files, if they're `open`.
    pub(super) fn blocks(&self, open: bool) -> Vec<WidgetNode> {
        let files = (open && !self.files.is_empty()).then(|| WidgetNode::Rows {
            rows: self.files.clone(),
        });
        self.rest.iter().cloned().chain(files).collect()
    }

    /// The place of the files among the lists of [`blocks`](Self::blocks).
    pub(super) fn files_list(&self) -> usize {
        let is_list = |node: &&WidgetNode| matches!(node, WidgetNode::Rows { .. });
        self.rest.iter().filter(is_list).count()
    }
}

/// "Kim asked for it. It took 12 minutes" in its two parts.
fn asked(note: &str) -> (String, Option<String>) {
    const ASKED: &str = "asked for it";
    let Some((who, more)) = note.split_once(ASKED) else {
        return (note.to_owned(), None);
    };
    let more = more.trim_start_matches(['.', ' ']);
    let more = (!more.is_empty()).then(|| more.to_owned());
    (format!("{who}{ASKED}"), more)
}

/// "3 of 7 done".
fn count(words: &str) -> Option<(u32, u32)> {
    let (done, all) = words.strip_suffix(" done")?.split_once(" of ")?;
    Some((done.parse().ok()?, all.parse().ok()?))
}
