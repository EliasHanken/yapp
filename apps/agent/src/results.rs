//! What came of a job in Docs so far, for its tab (`agents.tab.v2`, ADR-0022, 14). **This program keeps
//! it, never the AI:** only a page that was made in this job, or got a picture in it, can be named there.
//! The AI gives the captions, and in the end it may choose which, and in what order.
//!
//! Whether a page shows a picture by now isn't known here. The [`tab`](crate::tab) looks at the page.

use serde_json::Value;
use yapp_bot::types::{DocId, DocPictureId};

use crate::job::Theirs;

/// The most that a tab names, and the longest word on one. They're the server's.
pub const MOST: usize = 4;
pub const SAYS_CHARS: usize = 80;

/// What the AI is told if it chose something that can't be named, or too much.
const NOT_ALL: &str = "Not all of `made` is shown: it takes pages that you made or gave a picture in this \
    job, and those pictures, 4 at most.";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Results {
    /// From the oldest on.
    pages: Vec<Page>,
    /// By the AI, once it did.
    chosen: Vec<Chosen>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Page {
    doc: DocId,
    /// Else it only got a picture.
    was_made: bool,
    /// It's the page of the job itself.
    its_own: bool,
    /// The newest last, each with what it shows.
    pictures: Vec<(DocPictureId, Option<Theirs>)>,
    /// How often something went in since.
    written: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    doc: DocId,
    picture: Option<DocPictureId>,
    says: Option<Theirs>,
}

/// A page that the tab may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Came {
    pub doc: DocId,
    /// Each with its caption. The first one that the page shows is named.
    pub pictures: Vec<(DocPictureId, Option<Theirs>)>,
    /// If it shows none of them: its caption, or nothing if it isn't named then.
    pub alone: Option<Option<Theirs>>,
    /// Another number once something went into the page.
    pub written: u32,
}

impl Results {
    /// This page was made in the job.
    pub fn is_made(&mut self, doc: DocId) {
        self.page(doc).was_made = true;
    }

    /// The job has a page of its own.
    pub fn has_its_own(&mut self, doc: DocId) {
        let page = self.page(doc);
        (page.was_made, page.its_own) = (true, true);
    }

    /// Whether there's something to look at: another page than the job's own, which has the steps from the
    /// start, or a picture.
    pub fn has_any(&self) -> bool {
        let mut pages = self.pages.iter();
        pages.any(|page| !page.its_own || !page.pictures.is_empty())
    }

    /// A picture for this page is on the server. The page needn't show it yet.
    pub fn has_picture(
        &mut self,
        doc: DocId,
        picture: DocPictureId,
        shows: &str,
        secrets: &[String],
    ) {
        let shows = Theirs::plain_line(shows, SAYS_CHARS, secrets);
        self.page(doc).pictures.push((picture, shows));
    }

    /// Something went into this page. One that nothing came of in this job isn't taken up by that.
    pub fn is_written(&mut self, doc: DocId) {
        if let Some(page) = self.pages.iter_mut().find(|page| page.doc == doc) {
            page.written += 1;
        }
    }

    fn page(&mut self, doc: DocId) -> &mut Page {
        let at = self.pages.iter().position(|page| page.doc == doc);
        let at = at.unwrap_or_else(|| {
            self.pages.push(Page {
                doc,
                was_made: false,
                its_own: false,
                pictures: Vec::new(),
                written: 0,
            });
            self.pages.len() - 1
        });
        &mut self.pages[at]
    }

    /// The AI chose with `made` what's shown. `its_own` is the page of the job. What it has to know, if
    /// not all of that can be. Nothing that it says here keeps its job from being done.
    pub fn chooses(
        &mut self,
        made: &Value,
        its_own: Option<DocId>,
        secrets: &[String],
    ) -> Option<&'static str> {
        let made = made.as_array().map_or(&[][..], Vec::as_slice);
        let chosen = made.iter().filter_map(|one| {
            let text = |name: &str| one[name].as_str().map(str::trim).unwrap_or_default();
            let doc = match text("page") {
                "" => its_own,
                page => page.parse().ok(),
            };
            let page = self.pages.iter().find(|page| Some(page.doc) == doc)?;
            let picture = match text("picture") {
                "" => None,
                picture => {
                    // As it was told, it stands behind this.
                    let id = picture.strip_prefix("yapp:").unwrap_or(picture);
                    let id = id.parse::<DocPictureId>().ok()?;
                    Some(page.pictures.iter().find(|(one, _)| *one == id)?.0)
                }
            };
            Some(Chosen {
                doc: page.doc,
                picture,
                says: Theirs::plain_line(text("says"), SAYS_CHARS, secrets),
            })
        });
        let mut chosen: Vec<_> = chosen.collect();
        chosen.truncate(MOST);
        let is_all = chosen.len() == made.len();
        self.chosen = chosen;
        (!is_all).then_some(NOT_ALL)
    }

    /// What may be named, the most important first. Without the AI's choice that's the newest.
    pub fn came(&self) -> Vec<Came> {
        if self.chosen.is_empty() {
            let pages = self.pages.iter().rev().map(|page| Came {
                doc: page.doc,
                pictures: page.pictures.iter().rev().cloned().collect(),
                alone: page.was_made.then_some(None),
                written: page.written,
            });
            return pages.collect();
        }
        let came = self.chosen.iter().filter_map(|one| {
            let page = self.pages.iter().find(|page| page.doc == one.doc)?;
            let is_meant = |id: DocPictureId| one.picture.is_none_or(|picture| picture == id);
            let pictures = page.pictures.iter().rev().filter(|(id, _)| is_meant(*id));
            let with_its_word =
                |(id, shows): &(_, Option<Theirs>)| (*id, one.says.clone().or(shows.clone()));
            // What it says of a picture isn't said of the page alone.
            let says = one.says.clone().filter(|_| one.picture.is_none());
            Some(Came {
                doc: page.doc,
                pictures: pictures.map(with_its_word).collect(),
                alone: page.was_made.then_some(says),
                written: page.written,
            })
        });
        came.collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn docs(results: &Results) -> Vec<DocId> {
        results.came().iter().map(|came| came.doc).collect()
    }

    #[test]
    fn only_what_came_of_this_job_is_there() {
        let (made, read, pictured) = (DocId::new(), DocId::new(), DocId::new());
        let mut results = Results::default();
        results.is_made(made);
        // Also one that it changed.
        results.is_written(read);
        results.has_picture(pictured, DocPictureId::new(), "The shelf", &[]);
        assert_eq!(docs(&results), [pictured, made]);
        let came = results.came();
        // Without its picture nothing of that page is from this job.
        assert_eq!((&came[0].alone, &came[1].alone), (&None, &Some(None)));

        let chosen =
            json!([{ "page": read.to_string(), "says": "Mine" }, { "page": made.to_string() }]);
        assert_eq!(results.chooses(&chosen, None, &[]), Some(NOT_ALL));
        assert_eq!(docs(&results), [made]);
        // With nothing left it's as if it hadn't chosen.
        results.chooses(&json!([{ "page": read.to_string() }]), None, &[]);
        assert_eq!(docs(&results), [pictured, made]);
    }

    #[test]
    fn a_job_with_its_own_page_alone_has_nothing_to_look_at() {
        let (its, other) = (DocId::new(), DocId::new());
        let mut results = Results::default();
        assert!(!results.has_any());
        results.has_its_own(its);
        assert_eq!((results.has_any(), docs(&results)), (false, vec![its]));
        let mut made = results.clone();
        made.is_made(other);
        assert!(made.has_any());
        results.has_picture(its, DocPictureId::new(), "The shelf", &[]);
        assert!(results.has_any());
    }

    #[test]
    fn it_chooses_which_and_in_what_order_and_says_what_they_are() {
        let pages: Vec<_> = (0..6).map(|_| DocId::new()).collect();
        let (first, second) = (DocPictureId::new(), DocPictureId::new());
        let mut results = Results::default();
        pages.iter().for_each(|page| results.is_made(*page));
        results.has_picture(pages[0], first, "The first", &[]);
        results.has_picture(pages[0], second, "The second", &[]);
        let secrets = ["hunter2hunter2".to_owned()];
        let chosen = json!([
            { "says": "It's hunter2hunter2" },
            { "page": pages[0].to_string(), "picture": format!("yapp:{first}"), "says": "✓ Done: **all**" },
            { "page": pages[0].to_string() },
        ]);
        assert_eq!(results.chooses(&chosen, Some(pages[3]), &secrets), None);
        let came = results.came();
        let docs: Vec<_> = came.iter().map(|came| came.doc).collect();
        assert_eq!(docs, [pages[3], pages[0], pages[0]]);
        let word = |says: &Option<Theirs>| says.as_ref().unwrap().as_str().to_owned();
        let alone = word(came[0].alone.as_ref().unwrap());
        assert!(!alone.contains("hunter2"), "{alone}");
        let [(picture, says)] = &came[1].pictures[..] else {
            panic!("{came:?}");
        };
        assert_eq!((*picture, &*word(says)), (first, "Done – all"));
        // That word is about the picture.
        assert_eq!(came[1].alone, Some(None));
        let newest = &came[2].pictures[0];
        assert_eq!((newest.0, &*word(&newest.1)), (second, "The second"));

        let all: Vec<_> = pages
            .iter()
            .map(|page| json!({ "page": page.to_string() }))
            .collect();
        assert_eq!(results.chooses(&json!(all), None, &[]), Some(NOT_ALL));
        assert_eq!(results.came().len(), MOST);
        // A picture that it didn't add here.
        let other = json!([{ "page": pages[1].to_string(), "picture": first.to_string() }]);
        assert_eq!(results.chooses(&other, None, &[]), Some(NOT_ALL));
    }
}
