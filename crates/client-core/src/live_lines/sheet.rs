//! What an app has of a live sheet: its lines, who watches, and whether it has to ask again.
//! Answers and frames come over two connections, in any order; the numbers tell what's new and
//! what's missing (docs/plans/2026-12-25-lines-and-charts.md, section 3). No clock and no network
//! here: `super` asks, and says what it heard.

use std::collections::VecDeque;
use std::sync::Arc;

use yapp_domain::UserId;
use yapp_protocol::lines::Line;
use yapp_protocol::live_lines::{LinesAnswer, LinesPart};

use super::{FollowState, LinesNow, LiveRow};

/// The most rows an app keeps of a sheet, and what they may weigh: the oldest go first.
pub(super) const ROWS: usize = 2_000;
pub(super) const BYTES: usize = 2 * 1024 * 1024;
/// What a line and a run weigh beside their words.
const LINE_WEIGHS: usize = 64;
const RUN_WEIGHS: usize = 32;
/// Frames kept for after an answer. If one goes, it's a gap and asked for.
const EARLY: usize = 32;
/// Answers that didn't bring what's missing, before it counts as gone.
const IN_VAIN: u8 = 3;

/// Whether what was heard needs a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    No,
    /// Something is missing that may be on its way: ask if it doesn't come in a moment.
    Soon,
    Now,
}

pub(super) struct Sheet {
    me: UserId,
    state: FollowState,
    /// The last question got no answer.
    trouble: bool,
    /// None until the first answer.
    run: Option<u64>,
    /// The number the next line has.
    next: u64,
    rows: VecDeque<LiveRow>,
    weight: usize,
    /// How many rows went from the front, in all.
    gone: u64,
    watching: Vec<UserId>,
    /// The number of that list, and the highest one that was named.
    list: u64,
    list_named: u64,
    /// Frames of lines that came before those they follow.
    early: VecDeque<(u64, LinesPart)>,
    in_vain: u8,
    /// Lines came since the last question was asked: an answer of an earlier run is old.
    heard_lines: bool,
    changes: u64,
}

impl Sheet {
    pub(super) fn new(me: UserId) -> Sheet {
        Sheet {
            me,
            state: FollowState::Asking,
            trouble: false,
            run: None,
            next: 1,
            rows: VecDeque::new(),
            weight: 0,
            gone: 0,
            watching: Vec::new(),
            list: 0,
            list_named: 0,
            early: VecDeque::new(),
            in_vain: 0,
            heard_lines: false,
            changes: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn me(&self) -> UserId {
        self.me
    }

    pub(super) fn state(&self) -> FollowState {
        self.state
    }

    pub(super) fn changes(&self) -> u64 {
        self.changes
    }

    pub(super) fn now(&self) -> LinesNow {
        LinesNow {
            changes: self.changes,
            state: self.state,
            trouble: self.trouble,
            run: self.run.unwrap_or_default(),
            gone: self.gone,
            rows: self.rows.iter().cloned().collect(),
            watching: self.watching.clone(),
        }
    }

    /// A question goes out: the run and the last line it says this app has.
    pub(super) fn asks(&mut self) -> Option<(u64, u64)> {
        self.heard_lines = false;
        self.run.map(|run| (run, self.next - 1))
    }

    /// The server's answer to it.
    pub(super) fn answered(&mut self, answer: LinesAnswer) -> Ask {
        self.changes += 1;
        self.trouble = false;
        let (run, parts, watching, rev) = match answer {
            LinesAnswer::Live {
                run,
                parts,
                watching,
                watching_rev,
            } => (run, parts, watching, watching_rev),
            LinesAnswer::NotForYou => return self.over(FollowState::NotForYou),
            LinesAnswer::Full => return self.over(FollowState::Full),
            LinesAnswer::Unknown => return self.over(FollowState::NeedsNewer),
        };
        if rev >= self.list {
            (self.watching, self.list) = (watching, rev);
        }
        self.list_named = self.list;
        if !self.watching.contains(&self.me) {
            // Let in and out again, before the answer came.
            self.over(FollowState::Asking);
            return Ask::Now;
        }
        self.state = FollowState::Live;
        let old = self.heard_lines && self.run.is_some_and(|here| run < here);
        if !old {
            if self.run != Some(run) {
                self.begin(run);
            }
            for part in parts {
                // Nothing was missed: what's before it wasn't for this person.
                self.next = self.next.max(part.first.saturating_sub(part.skipped));
                self.add(part);
            }
        }
        let missing = self.take_early();
        match old || missing {
            true => Ask::Now,
            false => Ask::No,
        }
    }

    /// No such sheet, or none this person sees.
    pub(super) fn not_there(&mut self) {
        self.changes += 1;
        self.trouble = false;
        self.over(FollowState::Gone);
    }

    /// No answer came. What's here stays.
    pub(super) fn unanswered(&mut self) {
        self.changes += u64::from(!self.trouble);
        self.trouble = true;
    }

    /// The connection is gone, or another one is there: what was told meanwhile is missed, and
    /// lists may be numbered anew.
    pub(super) fn cut_off(&mut self) {
        if self.state == FollowState::Live {
            self.state = FollowState::Asking;
            self.changes += 1;
        }
        self.early.clear();
        (self.list, self.list_named) = (0, 0);
    }

    /// `panel.lines` came.
    pub(super) fn lines(&mut self, run: u64, part: LinesPart, rev: u64) -> Ask {
        self.list_named = self.list_named.max(rev);
        match self.state {
            FollowState::Live => {}
            FollowState::Asking => {
                self.keep_early(run, part);
                return Ask::No;
            }
            _ => return Ask::No,
        }
        match self.take(run, part) {
            Ok(()) => self.list_missing(),
            Err(part) => {
                self.keep_early(run, part);
                Ask::Now
            }
        }
    }

    /// `panel.watching` came.
    pub(super) fn watching(&mut self, people: Vec<UserId>, rev: u64) -> Ask {
        if rev <= self.list {
            return Ask::No;
        }
        let out = !people.contains(&self.me);
        self.changes += 1;
        (self.watching, self.list) = (people, rev);
        if out {
            if matches!(self.state, FollowState::Live | FollowState::Asking) {
                self.over(FollowState::Asking);
            }
            // Why?
            return Ask::Now;
        }
        self.list_missing()
    }

    /// The list that came with the last lines is still not here.
    fn list_missing(&self) -> Ask {
        match self.state == FollowState::Live && self.list < self.list_named {
            true => Ask::Soon,
            false => Ask::No,
        }
    }

    /// Nothing of it stays: this person may have lost it.
    fn over(&mut self, state: FollowState) -> Ask {
        self.state = state;
        self.run = None;
        self.next = 1;
        self.rows.clear();
        (self.weight, self.gone) = (0, 0);
        self.watching.clear();
        self.early.clear();
        self.in_vain = 0;
        Ask::No
    }

    fn begin(&mut self, run: u64) {
        self.run = Some(run);
        self.next = 1;
        self.rows.clear();
        (self.weight, self.gone) = (0, 0);
    }

    fn keep_early(&mut self, run: u64, part: LinesPart) {
        if self.early.len() == EARLY {
            self.early.pop_front();
        }
        self.early.push_back((run, part));
    }

    /// What came early, now that an answer did. Whether something is still missing.
    fn take_early(&mut self) -> bool {
        for (run, part) in std::mem::take(&mut self.early) {
            if let Err(part) = self.take(run, part) {
                self.keep_early(run, part);
            }
        }
        if self.early.is_empty() {
            self.in_vain = 0;
            return false;
        }
        self.in_vain += 1;
        if self.in_vain < IN_VAIN {
            return true;
        }
        // The server doesn't have it either.
        self.in_vain = 0;
        for (run, mut part) in std::mem::take(&mut self.early) {
            if self.run.is_none_or(|here| here < run) {
                self.begin(run);
            }
            part.skipped = part.first - self.next.min(part.first);
            let _ = self.take(run, part);
        }
        false
    }

    /// `part` of `run`, if it follows what's here; what isn't newer than that is dropped.
    fn take(&mut self, run: u64, part: LinesPart) -> Result<(), LinesPart> {
        let from = part.first.saturating_sub(part.skipped);
        match self.run {
            Some(here) if run < here => return Ok(()),
            Some(here) if run == here => {
                if from > self.next {
                    return Err(part);
                }
            }
            _ => {
                if from > 1 {
                    return Err(part);
                }
                self.begin(run);
            }
        }
        self.heard_lines = true;
        self.changes += 1;
        self.add(part);
        Ok(())
    }

    /// The lines of `part` that aren't here yet, after those that are gone before it.
    fn add(&mut self, part: LinesPart) {
        let from = (part.first.saturating_sub(part.skipped)).max(self.next);
        self.skip(part.first.saturating_sub(from));
        let have = usize::try_from(self.next.saturating_sub(part.first)).unwrap_or(usize::MAX);
        self.next = self
            .next
            .max(part.first.saturating_add(part.lines.len() as u64));
        for line in part.lines.into_iter().skip(have) {
            self.weight += weight(&line);
            self.rows.push_back(LiveRow::Line(Arc::new(line)));
        }
        while self.rows.len() > ROWS || self.weight > BYTES || self.starts_with_a_gap() {
            if let Some(LiveRow::Line(line)) = self.rows.pop_front() {
                self.weight -= weight(&line);
            }
            self.gone += 1;
        }
    }

    /// `count` lines are gone here.
    fn skip(&mut self, count: u64) {
        match self.rows.back_mut() {
            _ if count == 0 => {}
            Some(LiveRow::Skipped(before)) => *before = before.saturating_add(count),
            Some(LiveRow::Line(_)) => self.rows.push_back(LiveRow::Skipped(count)),
            // Before the first line there's nothing to miss.
            None => {}
        }
    }

    fn starts_with_a_gap(&self) -> bool {
        matches!(self.rows.front(), Some(LiveRow::Skipped(_)))
    }
}

fn weight(line: &Line) -> usize {
    let runs = line.text.iter().map(|run| run.text.len() + RUN_WEIGHS);
    LINE_WEIGHS + runs.sum::<usize>()
}
