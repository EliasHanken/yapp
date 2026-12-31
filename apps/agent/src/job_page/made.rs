//! Which pages the jobs made, and which of them others could see. What the AI writes by itself stays
//! out of those too, and out of what's in them, whoever sees them later ([`crate::pages`]). It's kept
//! on the computer, so the next `yapp-agent` knows them as well.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use yapp_bot::types::{DocEditId, DocId};

use crate::own::{Kind, Own};

/// So many are known, the newest and those that are shut. Another one still goes by the rule of the
/// place it stands in.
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
pub struct Made {
    pages: Vec<Page>,
    #[serde(skip)]
    before: Before,
}

/// Whether what was kept of the jobs before is all here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Before {
    #[default]
    Known,
    /// Some may be missing: a list that couldn't be read was set aside.
    SetAside,
    /// The same, and it's still where the list goes.
    InTheWay,
}

impl Made {
    pub fn adds(&mut self, id: DocId, job: DocEditId) {
        // One that was left in the middle belongs to another job then.
        if let Some(known) = self.pages.iter_mut().find(|page| page.id == id) {
            known.job = job;
            return;
        }
        self.pages.push(Page {
            id,
            job,
            is_shut: false,
        });
        if let Some(last) = self
            .pages
            .len()
            .checked_sub(1)
            .filter(|last| *last >= KNOWN)
        {
            let oldest = self.pages[..last].iter().position(|page| !page.is_shut);
            self.pages.remove(oldest.unwrap_or_default());
        }
    }

    /// Nothing more may go into those of this `job`.
    pub fn shuts(&mut self, job: DocEditId) {
        let its = self.pages.iter_mut().filter(|page| page.job == job);
        its.for_each(|page| page.is_shut = true);
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// Whether one of `pages` was made for a job.
    pub fn has_one_of(&self, pages: &[DocId]) -> bool {
        self.pages.iter().any(|page| pages.contains(&page.id))
    }

    /// Whether nothing more may go into one of `pages`.
    pub fn has_shut_one_of(&self, pages: &[DocId]) -> bool {
        let mut shut = self.pages.iter().filter(|page| page.is_shut);
        shut.any(|page| pages.contains(&page.id))
    }

    /// Whether any page may be a job's, as nobody knows all of them.
    pub fn is_lost(&self) -> bool {
        self.before != Before::Known
    }

    /// Those that the programs before this one kept. What can't be read is set aside, and as long as
    /// it lies there some are missing.
    pub fn before(own: &Own) -> Made {
        let kept = match fs::read_to_string(own.made()) {
            Ok(kept) => serde_json::from_str(&kept).ok(),
            Err(why) if why.kind() == ErrorKind::NotFound => Some(Made::default()),
            Err(_) => None,
        };
        let is_in_the_way = kept.is_none() && !sets_aside(own);
        let before = match own.made_unread().iter().any(|list| list.is_file()) {
            _ if is_in_the_way => Before::InTheWay,
            true => Before::SetAside,
            false => Before::Known,
        };
        let pages = kept.unwrap_or_default().pages;
        Made { pages, before }
    }

    pub fn keep(&self, own: &Own) {
        // Never over what couldn't be read.
        if self.before == Before::InTheWay {
            return;
        }
        // If that fails, the next one goes by where they stand alone.
        let kept = serde_json::to_string(self).unwrap_or_default();
        let _ = own.put(&own.made(), &kept, Kind::Kept);
    }

    /// For whoever starts the agent, if some are missing.
    pub fn word_at_the_start(own: &Own) -> Option<String> {
        let list = own.made().display().to_string();
        let (lists, put_back) = match Made::before(own).before {
            Before::Known => return None,
            Before::SetAside => {
                let lists = own.made_unread().into_iter().filter(|list| list.is_file());
                let lists: Vec<_> = lists.map(|list| list.display().to_string()).collect();
                let put_back = format!(
                    " If it can be read again, and there's no newer {list}, end this one and give it \
                     that name back."
                );
                (lists.join(", "), put_back)
            }
            Before::InTheWay => (list, String::new()),
        };
        Some(format!(
            "The list of pages that jobs made can't be read, so any page may be one of them. The \
             AI writes only in the page you chose for jobs and inside it, if you chose one. The \
             list is here: {lists}.{put_back} Or, once no page of an earlier job stands elsewhere, \
             delete it. Then start again."
        ))
    }
}

/// Take the list out of the way, over none that was set aside before. Whether that went well.
fn sets_aside(own: &Own) -> bool {
    let is_free = |list: &PathBuf| fs::symlink_metadata(list).is_err();
    let free = own.made_unread().into_iter().find(is_free);
    free.is_some_and(|free| fs::rename(own.made(), free).is_ok())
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
        let data = tempfile::tempdir().unwrap();
        let own = Own::at(data.path().to_owned());
        assert_eq!(Made::before(&own), Made::default());
        made.keep(&own);
        let mut kept = Made::before(&own);
        assert_eq!(kept, made);
        assert_eq!(Made::word_at_the_start(&own), None);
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
        assert_eq!(made.pages.len(), KNOWN);
        assert!(!made.has_one_of(&pages[..1]) && made.has_one_of(&pages[1..2]));
        // One that's shut stays before those that aren't.
        made.shuts(made.pages[0].job);
        let another = DocId::new();
        made.adds(another, DocEditId::new());
        assert_eq!(made.pages.len(), KNOWN);
        assert!(made.has_shut_one_of(&pages[1..2]) && !made.has_one_of(&pages[2..3]));
        assert!(made.has_one_of(&[another]));
        // The newest is known all the same.
        made.pages.iter_mut().for_each(|page| page.is_shut = true);
        let newest = DocId::new();
        made.adds(newest, DocEditId::new());
        assert_eq!(made.pages.len(), KNOWN);
        assert!(made.has_one_of(&[newest]) && !made.has_one_of(&pages[1..2]));
    }

    #[test]
    fn a_list_that_cant_be_read_is_set_aside() {
        let data = tempfile::tempdir().unwrap();
        let own = Own::at(data.path().to_owned());
        fs::write(own.made(), "[{\"id\":").unwrap();
        let mut made = Made::before(&own);
        assert!(made.is_lost());
        // A page of the next job doesn't go over it, and doesn't make the list whole.
        let page = DocId::new();
        made.adds(page, DocEditId::new());
        made.keep(&own);
        let [first, second, ..] = own.made_unread();
        assert_eq!(fs::read_to_string(&first).unwrap(), "[{\"id\":");
        let next = Made::before(&own);
        assert!(next.is_lost() && next.has_one_of(&[page]));
        let word = Made::word_at_the_start(&own).unwrap();
        assert!(word.contains("job-pages.unread.json"), "{word}");
        // Another one goes beside it, and both are named.
        fs::write(own.made(), "??").unwrap();
        assert!(Made::before(&own).is_lost());
        assert_eq!(fs::read_to_string(&first).unwrap(), "[{\"id\":");
        assert_eq!(fs::read_to_string(&second).unwrap(), "??");
        let word = Made::word_at_the_start(&own).unwrap();
        for part in ["job-pages.unread.json, ", "unread-2.json", "that name back"] {
            assert!(word.contains(part), "{part}: {word}");
        }
        // It was only for a moment: put back, all is known again.
        made.keep(&own);
        fs::rename(own.made(), &second).unwrap();
        fs::remove_file(&first).unwrap();
        fs::rename(&second, own.made()).unwrap();
        let back = Made::before(&own);
        assert!(!back.is_lost() && back.has_one_of(&[page]));

        // Its person looked after it while a program runs: that one goes on keeping the list.
        fs::write(own.made(), "?").unwrap();
        let mut made = Made::before(&own);
        fs::remove_file(&first).unwrap();
        let later = DocId::new();
        made.adds(later, DocEditId::new());
        made.keep(&own);
        let next = Made::before(&own);
        assert!(!next.is_lost() && next.has_one_of(&[later]));

        // It can't even be set aside: then it stays as it is.
        fs::write(own.made(), "?").unwrap();
        for taken in own.made_unread() {
            fs::create_dir(taken).unwrap();
        }
        let mut made = Made::before(&own);
        assert!(made.is_lost());
        made.adds(page, DocEditId::new());
        made.keep(&own);
        assert_eq!(fs::read_to_string(own.made()).unwrap(), "?");
        let word = Made::word_at_the_start(&own).unwrap();
        assert!(word.contains("job-pages.json"), "{word}");
    }
}
