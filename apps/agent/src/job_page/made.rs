//! Which pages the jobs made, and which of them others could see. What the AI writes by itself stays
//! out of those too, and out of what's in them, whoever sees them later ([`crate::pages`]). It's kept
//! on the computer, so the next `yapp-agent` knows them as well.

use serde::{Deserialize, Serialize};
use yapp_bot::types::{DocEditId, DocId};

/// So many are known, the newest. An older one still goes by the rule of the place it stands in.
const KNOWN: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Page {
    id: DocId,
    job: DocEditId,
    is_shut: bool,
}

/// The pages of the jobs, from the oldest on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Made(Vec<Page>);

impl Made {
    pub fn adds(&mut self, id: DocId, job: DocEditId) {
        // One that was left in the middle belongs to another job then.
        if let Some(known) = self.0.iter_mut().find(|page| page.id == id) {
            known.job = job;
            return;
        }
        self.0.push(Page {
            id,
            job,
            is_shut: false,
        });
        let too_many = self.0.len().saturating_sub(KNOWN);
        self.0.drain(..too_many);
    }

    /// Nothing more may go into those of this `job`.
    pub fn shuts(&mut self, job: DocEditId) {
        let its = self.0.iter_mut().filter(|page| page.job == job);
        its.for_each(|page| page.is_shut = true);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether one of `pages` was made for a job.
    pub fn has_one_of(&self, pages: &[DocId]) -> bool {
        self.0.iter().any(|page| pages.contains(&page.id))
    }

    /// Whether nothing more may go into one of `pages`.
    pub fn has_shut_one_of(&self, pages: &[DocId]) -> bool {
        let mut shut = self.0.iter().filter(|page| page.is_shut);
        shut.any(|page| pages.contains(&page.id))
    }

    /// What [`Made::kept`] made.
    pub fn read(kept: &str) -> Made {
        serde_json::from_str(kept).unwrap_or_default()
    }

    pub fn kept(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pages_of_that_job_are_shut() {
        let (mine, inside, other) = (DocId::new(), DocId::new(), DocId::new());
        let (job, another) = (DocEditId::new(), DocEditId::new());
        let mut made = Made::default();
        made.adds(mine, job);
        made.adds(other, another);
        made.adds(inside, job);
        assert!(!made.has_shut_one_of(&[mine, other, inside]));
        made.shuts(job);
        assert!(made.has_shut_one_of(&[mine]) && made.has_shut_one_of(&[inside]));
        assert!(!made.has_shut_one_of(&[other, DocId::new()]));
        assert!(made.has_one_of(&[other]) && !made.has_one_of(&[DocId::new()]));
        // The next program knows it too, and ends one that was left.
        let mut kept = Made::read(&made.kept());
        assert_eq!(kept, made);
        kept.adds(mine, DocEditId::new());
        assert!(kept.has_shut_one_of(&[mine]));
    }

    #[test]
    fn the_newest_are_known() {
        let mut made = Made::default();
        let pages: Vec<_> = (0..=KNOWN).map(|_| DocId::new()).collect();
        pages
            .iter()
            .for_each(|page| made.adds(*page, DocEditId::new()));
        assert_eq!(made.0.len(), KNOWN);
        assert!(!made.has_one_of(&pages[..1]) && made.has_one_of(&pages[1..2]));
    }
}
