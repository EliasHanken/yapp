//! What happens in Docs between asking the server and its answer.

use gpui::TestAppContext;

use super::{Fx, RULES, gamers};
use crate::form::testing::run_jobs_until;

impl Fx<'_> {
    /// From now on what's written, moved or deleted isn't answered, until [`Self::answers`].
    pub(super) fn slow(&mut self) {
        self.kept.lock().unwrap().slow = Some(Default::default());
    }

    /// Wait until the server has done `what`, and hasn't said so.
    pub(super) fn did(&mut self, what: impl Fn(&super::Kept) -> bool) {
        let kept = self.kept.clone();
        let did = run_jobs_until(&self.o.rt, self.o.cx, |_| what(&kept.lock().unwrap()));
        assert!(did, "it was never asked");
    }

    /// The server answers what it was asked, and all that comes.
    pub(super) fn answers(&mut self) {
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
        self.sees_version(1, "Ada, ");
        self.click("doc-version-1");
        self.sees("Heading", "Be kind");
    }

    fn says_only_some(&mut self) -> bool {
        self.shell(|s, _, cx| s.docs_page().unwrap().read(cx).says_only_some())
    }

    fn comes_to_say_only_some(&mut self) {
        let page = self.shell(|s, _, _| s.docs_page().cloned().unwrap());
        let says = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            page.read_with(cx, |page, _| page.says_only_some())
        });
        assert!(says, "the page is as it was");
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
    f.makes("Page");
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
    f.keys("escape escape");
    f.makes("Page");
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
    f.keys("escape escape");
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
    f.keys("escape");
    f.sees("Paragraph", "oops");
    f.click("docs-history");
    f.sees_version(1, "Ada, ");
    f.click("doc-version-1");
    f.sees("Heading", "Be kind");
    f.slow();
    f.click("docs-restore");
    f.keys("escape");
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
    f.keys("escape escape");
    f.click("doc-Join");
    f.sees("Paragraph", "mc.example:25565");
    f.answers();
    f.is_told("House rules isn’t restored: someone saved it meanwhile.");
    assert!(f.has("Paragraph", "mc.example:25565"), "{:#?}", f.named());
    assert_eq!(f.texts()[0], "newer");
}

#[gpui::test]
fn a_restore_someone_was_before_is_said_where_you_went(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_the_first();
    f.meanwhile("newer");
    f.slow();
    f.click("docs-restore");
    f.goes_to(0);
    f.answers();
    f.is_told("House rules isn’t restored: someone saved it meanwhile.");
}

/// House rules, open, with who sees it over it: closed to all but Raiders, and not saved.
fn closing_rules(cx: &mut TestAppContext) -> Fx<'_> {
    let mut f = gamers(cx, true);
    f.shell(|s, _, _| {
        let ws = s.workspaces[1].id;
        let me = yapp_domain::Standing::built_in(yapp_domain::Role::Owner);
        s.client.pretend_all_to_run(ws, me)
    });
    f.at_rules();
    f.click("docs-access");
    f.sees("RadioButton", "Everyone in the workspace");
    f.click("doc-access-see-some");
    f.click("doc-access-see-Raiders");
    f
}

#[gpui::test]
fn once_the_most_roles_see_a_doc_the_others_cant_be_chosen(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.shell(|s, _, _| {
        let ws = s.workspaces[1].id;
        let me = yapp_domain::Standing::built_in(yapp_domain::Role::Owner);
        s.client.pretend_all_to_run(ws, me)
    });
    {
        let mut kept = f.kept.lock().unwrap();
        kept.more_roles = (0..yapp_domain::MAX_ROLES_PER_USE)
            .map(|n| super::a_role(&format!("Team {n}"), &[]))
            .collect();
        kept.access = Some(super::SetDocAccessRequest {
            from: 0,
            everyone: false,
            roles: kept.more_roles.iter().map(|role| role.id).collect(),
            people: Vec::new(),
            changers: Default::default(),
            change_roles: Vec::new(),
            change_people: Vec::new(),
        });
    }
    f.at_rules();
    f.click("docs-access");
    f.sees("CheckBox", "Raiders");
    let tree = super::a11y_tree::tree(f.o.cx);
    assert!(tree.labelled("Raiders").disabled);
    let chosen = tree.labelled("Team 0");
    assert!(!chosen.disabled, "a chosen one can be taken off");
}

#[gpui::test]
fn the_line_over_an_open_page_says_who_sees_it_now(cx: &mut TestAppContext) {
    let mut f = closing_rules(cx);
    assert!(!f.says_only_some());
    f.click("doc-access-save");
    f.is_told("Saved. It counts from now on.");
    f.comes_to_say_only_some();
}

#[gpui::test]
fn who_sees_a_doc_is_saved_though_its_dialog_was_closed(cx: &mut TestAppContext) {
    let mut f = closing_rules(cx);
    f.slow();
    f.click("doc-access-save");
    f.keys("escape");
    assert!(!f.has("Dialog", "Who can see and change House rules"));
    f.did(|kept| kept.access.is_some());
    // Opened again before the answer: it's as you set it, and nobody else did.
    f.click("docs-access");
    f.sees("CheckBox", "Raiders");
    f.is_told("Saved. It counts from now on.");
    assert!(!f.o.says("Someone else changed this"), "{:#?}", f.named());
    f.keys("escape");
    f.answers();
    f.comes_to_say_only_some();
}

#[gpui::test]
fn a_refusal_is_told_though_the_dialog_was_closed(cx: &mut TestAppContext) {
    let mut f = closing_rules(cx);
    f.kept.lock().unwrap().broken = true;
    f.click("doc-access-save");
    f.keys("escape");
    f.is_told("Who can see and change House rules isn’t saved.");
    f.kept.lock().unwrap().broken = false;
    f.click("docs-access");
    f.sees("CheckBox", "Raiders");
    // What was chosen is still there to save.
    f.click("doc-access-save");
    f.is_told("Saved. It counts from now on.");
    assert!(f.kept.lock().unwrap().access.is_some());
}

#[gpui::test]
fn a_folder_named_in_a_dialog_that_was_closed_is_in_the_list(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.makes("Folder");
    f.types("Raids");
    f.slow();
    f.keys("enter");
    f.keys("escape");
    assert!(!f.has("Dialog", "New folder in Gamers"));
    f.did(|kept| kept.docs.len() == 2);
    f.answers();
    f.sees("TreeItem", "Raids. Folder, Empty");
}

#[gpui::test]
fn why_a_long_page_isnt_saved_is_in_view(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.meanwhile(&"And so on.\n\n".repeat(200));
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Button", "Edit");
    f.click("docs-edit");
    // At its end, where the caret is.
    f.types("The end.");
    f.kept.lock().unwrap().broken = true;
    f.keys("cmd-s");
    let said = run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        !crate::a11y_tree::tree(cx).with_role("Alert").is_empty()
    });
    assert!(said, "{:#?}", f.named());
    let in_view = |f: &mut Fx<'_>| {
        let at = f.o.cx.debug_bounds("doc-editor-says").expect("drawn");
        let text = f.o.cx.debug_bounds("doc-text").expect("drawn");
        let high = f.o.cx.update(|window, _| window.viewport_size().height);
        assert!(text.top() < gpui::px(0.0), "it's scrolled: {text:?}");
        assert!(at.top() > gpui::px(0.0) && at.bottom() < high, "{at:?}");
    };
    in_view(&mut f);
    f.kept.lock().unwrap().broken = false;
    f.meanwhile("# Theirs");
    f.keys("cmd-s");
    f.sees("Button", "Show theirs");
    in_view(&mut f);
}

#[gpui::test]
fn a_delete_confirmed_while_a_move_is_on_its_way_says_it_wasnt_done(cx: &mut TestAppContext) {
    let mut f = super::with_raids(cx, true);
    f.at_docs();
    f.slow();
    f.keys("shift-f10");
    f.click("menu: Move…");
    assert!(f.has("Dialog", "Move House rules to"), "{:#?}", f.named());
    f.types("raids bos");
    f.keys("down enter");
    f.keys("down shift-f10 up enter");
    assert!(f.o.says("Delete Raids?"), "{:#?}", f.named());
    f.keys("enter");
    f.is_told("Raids isn’t deleted: the last change isn’t done yet.");
    assert_eq!(f.texts().len(), 4);
    f.answers();
    f.sees("TreeItem", "The first. Ada, just now, 1 inside");
}

#[gpui::test]
fn a_list_that_was_there_stays_when_it_cant_be_loaded_again(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    f.kept.lock().unwrap().broken = true;
    f.click("open-docs");
    f.is_told("This list may be old.");
    assert!(f.has("TreeItem", "House rules. Ada, just now"));
    // The connection is back.
    f.kept.lock().unwrap().broken = false;
    f.meanwhile("new");
    f.shell(|s, _, cx| s.docs_changed(cx));
    f.sees("TreeItem", "House rules. Tom, just now");
    assert!(!f.o.says("This list may be old."), "{:#?}", f.named());
}

/// Right after a start without a connection there's no list to stay.
#[gpui::test]
fn without_any_list_the_pages_on_this_computer_are_listed(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    let ws = f.ws;
    f.kept.lock().unwrap().add(ws, "Never opened", "text");
    let (client, mut rules) = (f.client(), f.rules());
    (rules.may_change, rules.may_delete) = (Some(true), Some(true));
    let kept = client.pretend_doc_kept(rules, "Be kind.", 1);
    f.o.rt.block_on(kept);
    f.pretend_live();
    f.kept.lock().unwrap().broken = true;
    f.click("open-docs");
    f.is_told("These are only the pages kept on this computer.");
    assert!(
        f.has("TreeItem", "House rules. Ada, just now"),
        "{:#?}",
        f.named()
    );
    assert!(!f.o.says("Never opened"));
    assert!(!f.has("Button", "New"), "nothing can be made");
    assert!(!f.has("Button", "Menu for House rules"), "nor changed");
    f.click("doc-House rules");
    f.sees("Paragraph", "Be kind.");
    f.click("docs-back");

    f.kept.lock().unwrap().broken = false;
    f.shell(|s, _, cx| s.docs_changed(cx));
    f.sees("TreeItem", "Never opened. Ada, just now");
    assert!(
        !f.o.says("These are only the pages kept"),
        "{:#?}",
        f.named()
    );
}

/// What was asked before the connection came back may fail after it.
#[gpui::test]
fn a_list_that_fails_once_the_connection_is_back_is_asked_for_again(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_docs();
    let before = f.kept.lock().unwrap().lists_asked;
    {
        let mut kept = f.kept.lock().unwrap();
        (kept.broken, kept.slow_lists) = (true, Some(Default::default()));
    }
    f.click("open-docs");
    f.did(|kept| kept.lists_asked == before + 1);
    f.kept.lock().unwrap().broken = false;
    f.meanwhile("new");
    f.shell(|s, _, cx| s.docs_changed(cx));
    f.kept.lock().unwrap().slow_lists = None;
    f.sees("TreeItem", "House rules. Tom, just now");
    f.did(|kept| kept.lists_asked == before + 2);
    crate::form::testing::run_jobs(&f.o.rt, f.o.cx);
    assert!(!f.o.says("This list may be old."), "{:#?}", f.named());
    assert_eq!(f.kept.lock().unwrap().lists_asked, before + 2, "once more");
}

#[gpui::test]
fn whats_being_saved_cant_be_discarded(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-edit");
    f.types(" One.");
    f.slow();
    f.keys("cmd-s");
    f.keys("escape");
    assert!(!f.o.says("Discard what you wrote?"));
    f.is_told("It’s being saved.");
    f.answers();
    f.sees("Button", "History");
    assert_eq!(f.texts(), [format!("{RULES} One.")]);
}

#[gpui::test]
fn a_save_whose_answer_was_lost_isnt_someone_elses(cx: &mut TestAppContext) {
    let mut f = gamers(cx, true);
    f.at_rules();
    f.click("docs-edit");
    f.types(" One.");
    f.kept.lock().unwrap().lost = true;
    f.keys("cmd-s");
    f.has_rules(&format!("{RULES} One."));
    let said = run_jobs_until(&f.o.rt, f.o.cx, |cx| {
        !crate::a11y_tree::tree(cx).with_role("Alert").is_empty()
    });
    assert!(said, "{:#?}", f.named());
    f.kept.lock().unwrap().lost = false;
    f.keys("cmd-s");
    f.sees("Button", "History");
    assert_eq!(f.kept.lock().unwrap().docs[0].len(), 2, "saved once");
}
