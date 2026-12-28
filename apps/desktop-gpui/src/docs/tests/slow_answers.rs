//! What happens in Docs between asking the server and its answer.

use gpui::TestAppContext;

use super::{Fx, RULES, gamers};
use crate::form::testing::run_jobs_until;

impl Fx<'_> {
    /// From now on what's written, moved or deleted isn't answered, until [`Self::answers`].
    fn slow(&mut self) {
        self.kept.lock().unwrap().slow = Some(Default::default());
    }

    /// Wait until the server has done `what`, and hasn't said so.
    fn did(&mut self, what: impl Fn(&super::Kept) -> bool) {
        let kept = self.kept.clone();
        let did = run_jobs_until(&self.o.rt, self.o.cx, |_| what(&kept.lock().unwrap()));
        assert!(did, "it was never asked");
    }

    /// The server answers what it was asked, and all that comes.
    fn answers(&mut self) {
        self.kept.lock().unwrap().slow = None;
    }

    /// Whether the server has `text` as the newest of House rules.
    fn has_rules(&mut self, text: &str) {
        self.did(|kept| kept.texts()[0] == text);
    }

    /// The first version of House rules, open from its history.
    fn at_the_first(&mut self) {
        self.meanwhile("oops");
        self.click("open-docs");
        self.sees("TreeItem", "House rules. Tom, just now");
        self.click("doc-House rules");
        self.sees("Paragraph", "oops");
        self.click("docs-history");
        self.sees("ListItem", "Version 1. Ada, just now");
        self.click("doc-version-1");
        self.sees("Heading", "Be kind");
    }

    pub(super) fn is_told(&mut self, words: &str) {
        let told = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            let nodes = crate::a11y_tree::tree(cx).nodes;
            nodes
                .iter()
                .any(|n| n.label.as_deref().is_some_and(|l| l.contains(words)))
        });
        assert!(told, "nobody says {words:?}: {:#?}", self.named());
    }
}

#[gpui::test]
fn whats_typed_after_save_stays_and_is_saved_next(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-edit");
    f.types(" One.");
    f.slow();
    f.keys("cmd-s");
    f.types(" Two.");
    f.has_rules(&format!("{RULES} One."));
    f.answers();
    f.is_told("Saved, without what you wrote since.");
    assert!(f.has("Heading", "Edit House rules"), "{:#?}", f.named());
    f.types(" Three.");
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert_eq!(f.texts(), [format!("{RULES} One. Two. Three.")]);
    assert_eq!(
        f.kept.lock().unwrap().docs[0].len(),
        3,
        "nobody was in the way"
    );
}

#[gpui::test]
fn a_new_page_typed_on_while_its_saved_is_made_once(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.click("docs-new-1");
    f.types("Game night");
    f.slow();
    f.keys("cmd-s");
    f.types("s");
    f.did(|kept| kept.docs.len() == 2);
    f.answers();
    f.sees("Heading", "Edit Game night");
    // The keys are still in the title.
    f.types("!");
    // What's saved so far is what's left when the rest is discarded.
    f.keys("escape");
    assert!(f.o.says("Discard what you wrote?"));
    f.keys("escape");
    f.keys("cmd-s");
    f.sees("Button", "History");
    let kept = f.kept.lock().unwrap();
    assert_eq!(kept.docs.len(), 2);
    assert_eq!(kept.docs[1].last().unwrap().summary.title, "Game nights!");
}

#[gpui::test]
fn a_slow_restore_leaves_what_you_write_meanwhile(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_the_first();
    f.slow();
    f.click("docs-restore");
    f.has_rules(RULES);
    f.keys("escape escape escape");
    f.click("docs-new-1");
    f.types("Game night");
    f.answers();
    f.is_told("House rules is restored.");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.types("!");
    f.keys("cmd-s");
    f.sees("Button", "History");
    let kept = f.kept.lock().unwrap();
    assert_eq!(kept.docs[1][0].summary.title, "Game night!");
}

#[gpui::test]
fn a_slow_restore_doesnt_take_you_away_from_another_page(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let ws = f.ws;
    f.kept.lock().unwrap().add(ws, "Join", "`mc.example:25565`");
    f.at_the_first();
    f.slow();
    f.click("docs-restore");
    f.has_rules(RULES);
    f.keys("escape escape escape");
    f.click("doc-Join");
    f.sees("Paragraph", "mc.example:25565");
    f.answers();
    f.is_told("House rules is restored.");
    assert!(f.has("Paragraph", "mc.example:25565"), "{:#?}", f.named());
}

#[gpui::test]
fn a_page_you_went_back_to_shows_whats_restored(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_the_first();
    f.keys("escape escape");
    f.sees("Paragraph", "oops");
    f.click("docs-history");
    f.sees("ListItem", "Version 1. Ada, just now");
    f.click("doc-version-1");
    f.sees("Heading", "Be kind");
    f.slow();
    f.click("docs-restore");
    f.keys("escape escape");
    f.has_rules(RULES);
    f.answers();
    f.sees("Heading", "Be kind");
    assert!(f.has("Button", "Edit"), "{:#?}", f.named());
}

#[gpui::test]
fn a_restore_someone_was_before_opens_no_other_pages_history(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let ws = f.ws;
    f.kept.lock().unwrap().add(ws, "Join", "`mc.example:25565`");
    f.at_the_first();
    f.meanwhile("newer");
    f.slow();
    f.click("docs-restore");
    f.keys("escape escape escape");
    f.click("doc-Join");
    f.sees("Paragraph", "mc.example:25565");
    f.answers();
    f.is_told("House rules isn’t restored: someone saved it meanwhile.");
    assert!(f.has("Paragraph", "mc.example:25565"), "{:#?}", f.named());
    assert_eq!(f.texts()[0], "newer");
}
