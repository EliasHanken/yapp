//! Each community has its own docs: what's shown and made is of the one whose channels are in the
//! sidebar.

use gpui::{Focusable as _, TestAppContext};
use yapp_domain::{DocKind, WorkspaceId};

use super::{Fx, RULES, gamers};
use crate::a11y_tree;
use crate::composer::ComposeTarget;

/// In Gamers and Work, and each has a page. You stand in Gamers; Work is first in the rail.
fn in_both(cx: &mut TestAppContext) -> (Fx<'_>, WorkspaceId) {
    let mut f = gamers(cx, true);
    let work = f.shell(|s, _, _| s.workspaces[0].id);
    f.kept.lock().unwrap().add(work, "Handbook", "How we work");
    (f, work)
}

impl Fx<'_> {
    /// Choose the community at that place in the rail.
    pub(super) fn goes_to(&mut self, index: usize) {
        self.shell(|s, _, cx| s.switch_workspace(index, cx));
    }

    /// Leave the editor without what's written in it.
    fn discards(&mut self) {
        self.keys("escape");
        assert!(self.o.says("Discard what you wrote?"));
        self.keys("tab enter");
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        (self.o.cx).simulate_event(gpui::KeyUpEvent { keystroke });
        self.o.cx.run_until_parked();
    }

    /// You're not in Gamers any more.
    pub(super) fn loses_gamers(&mut self) {
        self.shell(|s, _, cx| {
            s.workspaces.truncate(1);
            s.ws_ix = 0;
            s.docs_changed(cx);
        });
    }

    /// Whether others see you in a page of `workspace`.
    fn is_seen_in(&mut self, workspace: WorkspaceId) -> bool {
        self.shell(|s, _, cx| {
            let pages = &s.docs.as_ref().unwrap().pages;
            let page = pages.get(&Some(workspace)).unwrap().0.read(cx);
            page.is_seen_for_tests()
        })
    }

    fn stands_in(&mut self) -> Option<WorkspaceId> {
        self.shell(|s, _, _| s.shown_workspace())
    }

    /// The workspace of the newest page there is.
    fn made_in(&self) -> WorkspaceId {
        let kept = self.kept.lock().unwrap();
        kept.docs.last().unwrap()[0].summary.workspace_id
    }
}

#[gpui::test]
fn a_new_page_goes_to_the_community_you_are_in(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    // Nothing in it yet for the keys to be on.
    f.kept.lock().unwrap().docs.remove(0);
    f.click("open-docs");
    f.sees("Button", "New in Gamers");
    f.makes("Page");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.types("Raid night");
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert_eq!(f.made_in(), f.ws);
}

#[gpui::test]
fn a_new_page_goes_to_the_top_until_you_go_to_a_row(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    {
        // The first in the list, so the keys are on it from the start.
        let mut kept = f.kept.lock().unwrap();
        let folder = kept.add_in(f.ws, None, DocKind::Folder, "Attic", "");
        kept.add_in(f.ws, Some(folder.summary.id), DocKind::Page, "Old", "");
        kept.docs.reverse();
    }
    f.at_docs();
    assert!(f.has("Button", "New in Gamers"), "{:#?}", f.named());
    f.keys("cmd-n");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.keys("escape");
    // What's looked for and given up is nowhere you went.
    f.keys("cmd-f");
    f.types("old");
    f.keys("escape");
    assert!(f.has("Button", "New in Gamers"), "{:#?}", f.named());
    f.keys("home");
    assert!(f.has("Button", "New in Attic"), "{:#?}", f.named());
}

#[gpui::test]
fn the_pages_of_another_community_are_in_no_list(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    let handbook = |f: &mut Fx| f.named().iter().any(|n| n.contains("Handbook"));
    f.at_docs();
    assert!(!handbook(&mut f) && !f.has("Group", "Work"));
    f.click("docs-latest");
    assert!(f.has("ListItem", "House rules. Ada, just now"));
    assert!(!handbook(&mut f), "{:#?}", f.named());
    f.keys("cmd-f");
    f.types("hand");
    f.sees("Status", "No page is called “hand”.");
    assert!(!handbook(&mut f), "{:#?}", f.named());
}

#[gpui::test]
fn who_may_not_write_here_isnt_led_to_where_they_may(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.kept.lock().unwrap().only_read = Some(f.ws);
    f.at_docs();
    assert!(!f.named().iter().any(|n| n.starts_with("Button New in")));
    f.keys("cmd-n");
    f.is_told("You can’t make pages in Gamers.");
}

#[gpui::test]
fn who_only_reads_is_told_that_there_are_no_pages(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    let mut kept = f.kept.lock().unwrap();
    kept.only_read = Some(f.ws);
    kept.docs.clear();
    drop(kept);
    f.click("open-docs");
    f.sees("Status", "No docs yet");
    let tree = a11y_tree::tree(f.o.cx);
    assert_eq!(tree.times_said("When someone writes one"), 1);
}

#[gpui::test]
fn each_community_keeps_its_list_as_you_left_it(cx: &mut TestAppContext) {
    let (mut f, work) = in_both(cx);
    {
        let mut kept = f.kept.lock().unwrap();
        let raids = kept.add_in(f.ws, None, DocKind::Folder, "Raids", "");
        kept.add_in(f.ws, Some(raids.summary.id), DocKind::Page, "Bosses", "");
    }
    f.at_docs();
    f.keys("down right");
    assert!(f.has("TreeItem", "Bosses. Ada, just now"));

    f.goes_to(0);
    assert!(f.shell(|s, _, _| !s.docs_open()), "a channel is shown");
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
    assert!(f.has("Group", "Work") && !f.has("Group", "Gamers"));
    f.click("docs-latest");
    assert!(f.has("ListItem", "Handbook. Ada, just now"));

    f.goes_to(1);
    f.click("open-docs");
    f.sees("TreeItem", "Bosses. Ada, just now");
    f.keys("f2");
    assert!(f.has("Dialog", "Rename the folder"), "{:#?}", f.named());
    f.keys("escape");

    f.goes_to(0);
    f.click("open-docs");
    f.sees("ListItem", "Handbook. Ada, just now");
    assert_eq!(f.stands_in(), Some(work));
}

#[gpui::test]
fn what_you_write_stays_in_its_community_while_you_look_at_another(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.at_docs();
    f.makes("Page");
    f.types("Raid night");
    f.goes_to(0);
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
    f.is_told("What you’re writing in Gamers isn’t saved. It’s in Docs there.");
    assert!(
        f.shell(|s, _, cx| s.has_unsaved_doc(cx)),
        "asked on quitting"
    );
    // Something can be written here meanwhile.
    f.makes("Page");
    assert!(f.has("Heading", "New page in Work"), "{:#?}", f.named());
    f.keys("escape");

    f.goes_to(1);
    f.click("open-docs");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert!(f.has("Heading", "Raid night"), "{:#?}", f.named());
    assert_eq!(f.made_in(), f.ws);
}

#[gpui::test]
fn a_page_opened_from_a_mention_brings_you_to_its_community(cx: &mut TestAppContext) {
    let (mut f, work) = in_both(cx);
    let handbook = f.kept.lock().unwrap().docs[1][0].summary.id;
    f.mentioned_in((work, handbook), None);
    f.keys("enter");
    f.sees("Paragraph", "How we work");
    assert_eq!(f.stands_in(), Some(work));
    assert!(f.has("ListItem", "Channel general"), "{:#?}", f.named());
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
    assert!(!f.has("Group", "Gamers"));
}

#[gpui::test]
fn a_mention_elsewhere_opens_from_a_page_too(cx: &mut TestAppContext) {
    let (mut f, work) = in_both(cx);
    let handbook = f.kept.lock().unwrap().docs[1][0].summary.id;
    f.at_rules();
    f.shell(|s, window, cx| s.open_doc_at(work, handbook, None, window, cx));
    f.sees("Paragraph", "How we work");
    assert_eq!(f.stands_in(), Some(work));
    assert!(!f.has("Heading", "Be kind"));
}

#[gpui::test]
fn docs_go_with_their_community_where_the_next_has_no_channel(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.at_docs();
    f.shell(|s, _, cx| {
        s.workspaces[0].channels.clear();
        s.switch_workspace(0, cx);
    });
    assert!(!f.has("TreeItem", "House rules. Ada, just now"));
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
}

#[gpui::test]
fn what_you_wrote_in_a_community_you_lost_is_there_until_you_let_it_go(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.at_docs();
    f.makes("Page");
    f.types("Raid night");
    f.loses_gamers();
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    // Also once something else was shown.
    f.shell(|s, _, cx| s.close_docs(cx));
    f.click("open-docs");
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());

    f.discards();
    assert!(!f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
}

#[gpui::test]
fn what_you_read_in_one_community_stays_read_when_you_read_in_another(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.at_docs();
    f.goes_to(0);
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
    f.kept
        .lock()
        .unwrap()
        .save(1, "Tom", "Handbook".into(), RULES.into());
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Tom, just now");
    f.click("doc-Handbook");
    f.sees("Heading", "Be kind");
    f.goes_to(1);
    f.click("open-docs");
    f.click("doc-House rules");
    f.sees("Heading", "Be kind");
    f.goes_to(0);
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Tom, just now");
    assert!(f.o.cx.debug_bounds("doc-new-Handbook").is_none());
}

#[gpui::test]
fn nothing_is_left_of_a_lost_community_once_you_emptied_what_you_wrote(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.at_docs();
    f.makes("Page");
    f.types("R");
    f.loses_gamers();
    assert!(f.has("Heading", "New page in Gamers"), "{:#?}", f.named());
    f.keys("backspace escape");
    assert!(!f.shell(|s, _, _| s.docs_open()), "{:#?}", f.named());
    let has_keys = f.shell(|s, window, cx| {
        let composer = s.composer(ComposeTarget::Channel).unwrap();
        composer.input.focus_handle(cx).is_focused(window)
    });
    assert!(has_keys, "you can write in the channel right away");
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
}

#[gpui::test]
fn a_page_saved_once_youre_elsewhere_has_nobody_in_it(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    let gamers = f.ws;
    f.pretend_live();
    f.at_docs();
    f.makes("Page");
    f.types("Raid night");
    f.slow();
    f.keys("cmd-s");
    f.did(|kept| kept.docs.len() == 3);
    f.goes_to(0);
    f.click("open-docs");
    f.sees("TreeItem", "Handbook. Ada, just now");
    let asked = f.kept.lock().unwrap().lists_asked;
    f.answers();
    // Once it's saved, its list is asked for again.
    f.did(|kept| kept.lists_asked > asked);
    assert!(!f.is_seen_in(gamers));

    f.goes_to(1);
    f.click("open-docs");
    assert!(f.has("Heading", "Raid night"), "{:#?}", f.named());
    assert!(f.is_seen_in(gamers));
}

#[gpui::test]
fn whats_saved_so_far_opens_once_youre_back_and_leave_the_rest(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    let gamers = f.ws;
    f.pretend_live();
    f.at_docs();
    f.makes("Page");
    f.types("Raid night");
    f.slow();
    f.keys("cmd-s");
    f.did(|kept| kept.docs.len() == 3);
    f.types("s");
    f.goes_to(0);
    f.answers();
    f.is_told("Saved, without what you wrote since.");
    assert!(!f.is_seen_in(gamers));

    f.goes_to(1);
    f.click("open-docs");
    f.sees("Heading", "Edit Raid night");
    f.discards();
    assert!(f.has("Heading", "Raid night"), "{:#?}", f.named());
    assert!(f.is_seen_in(gamers));
}

#[gpui::test]
fn whats_refused_once_youre_elsewhere_is_said_there(cx: &mut TestAppContext) {
    let (mut f, _) = in_both(cx);
    f.at_rules();
    f.click("docs-delete");
    f.slow();
    f.kept.lock().unwrap().lost = true;
    f.keys("enter");
    f.did(|kept| kept.docs.len() == 1);
    f.goes_to(0);
    f.answers();
    f.is_told("House rules isn’t deleted. ");
}
