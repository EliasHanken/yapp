//! Naming someone in a page you type in, through the whole app.

use gpui::{EntityInputHandler as _, TestAppContext};

use super::super::{Fx, RULES};
use super::comments::with_comments;
use crate::form::testing::run_jobs_until;
use crate::shell_fixture::person;

const TOM: (&str, &str) = ("ListBoxOption", "Tom, @tom");
const BLIND: &str = "Tom can’t see this page, so they aren’t told.";

/// In House rules, which you may write in, on a server that tells whom you name.
fn at_rules(cx: &mut TestAppContext) -> Fx<'_> {
    let f = with_comments(cx, true, Vec::new());
    f.kept.lock().unwrap().blind = vec![person("Tom")];
    f
}

fn starts_with(f: &mut Fx<'_>, start: &str) {
    assert_eq!(f.written(), Some(format!("{start}{RULES}")));
}

#[gpui::test]
fn a_name_is_picked_from_a_list_while_you_type_in_the_page(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("Ask @t");
    f.sees(TOM.0, TOM.1);
    // The arrows and Enter are the list's while it's open, and the page's after.
    f.keys("down enter");
    starts_with(&mut f, "Ask @tom ");
    assert!(!f.has(TOM.0, TOM.1));
    f.keys("enter");
    starts_with(&mut f, "Ask @tom \n");
    f.types("@to");
    f.sees(TOM.0, TOM.1);
    f.keys("tab");
    starts_with(&mut f, "Ask @tom \n@tom ");
    f.types("and @");
    f.click("doc-names-0");
    starts_with(&mut f, "Ask @tom \n@tom and @tom ");
}

#[gpui::test]
fn the_list_goes_with_escape_and_when_you_go_elsewhere(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("@t");
    f.sees(TOM.0, TOM.1);
    f.keys("escape");
    assert!(!f.has(TOM.0, TOM.1));
    f.types("o");
    assert!(!f.has(TOM.0, TOM.1), "not for this name again");
    f.types(" @t");
    f.sees(TOM.0, TOM.1);
    f.keys("left left left");
    assert!(!f.has(TOM.0, TOM.1));
    // And another name has it again.
    f.types(" @t");
    f.sees(TOM.0, TOM.1);
}

#[gpui::test]
fn in_a_block_of_code_nobody_is_named(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("@t");
    f.sees(TOM.0, TOM.1);
    f.keys("escape");
    f.types("\n```\n@t");
    assert!(!f.has(TOM.0, TOM.1), "{:#?}", f.named());
}

#[gpui::test]
fn you_hear_once_that_someone_you_named_cant_see_the_page(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("Ask @t");
    f.sees(TOM.0, TOM.1);
    f.keys("enter");
    f.sees("Status", BLIND);
    f.click("doc-not-told-hide");
    assert!(!f.has("Status", BLIND));
    f.types("and @tom again");
    f.o.cx.run_until_parked();
    assert!(!f.has("Status", BLIND), "that was said");
}

#[gpui::test]
fn a_name_typed_to_its_end_counts_too(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    // So fast that the people to offer aren't here yet.
    f.types("@Tom, bring jam. ");
    f.sees("Status", BLIND);
}

#[gpui::test]
fn the_full_stop_after_a_name_isnt_part_of_it(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("Ask @tom. ");
    f.sees("Status", BLIND);
}

#[gpui::test]
fn a_name_you_stop_after_is_seen_to_as_well(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("Ask @tom.");
    assert!(!f.has("Status", BLIND), "there may come more of it");
    f.o.cx
        .executor()
        .advance_clock(std::time::Duration::from_secs(3));
    f.sees("Status", BLIND);
}

#[gpui::test]
fn who_sees_the_page_is_named_without_a_word(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.kept.lock().unwrap().blind.clear();
    f.types("@t");
    f.sees(TOM.0, TOM.1);
    f.keys("enter");
    let kept = f.kept.clone();
    let looked = run_jobs_until(&f.o.rt, f.o.cx, |_| kept.lock().unwrap().looked == 1);
    assert!(looked, "it's asked");
    f.o.cx.run_until_parked();
    assert!(!f.has("Status", BLIND));
}

impl Fx<'_> {
    /// Whose card is open.
    fn card(&mut self) -> Option<String> {
        self.shell(|s, _, _| {
            let whose = s.profile_card.whose()?;
            Some(s.client.known_user(whose)?.username)
        })
    }

    /// Press right at the start of what's drawn as `what`.
    fn press_start_of(&mut self, what: &'static str) {
        let at = self.o.cx.debug_bounds(what).expect(what);
        let at = gpui::point(at.left() + gpui::px(8.), at.center().y);
        self.o.cx.simulate_click(at, gpui::Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// Until the people of the workspace are known.
    pub(super) fn knows_tom(&mut self) {
        let came = run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            cx.update(|_, cx| crate::docs::nameable::knows("tom", cx))
        });
        assert!(came);
        self.o.cx.run_until_parked();
        // What a press on a name hears of is there a frame after the name.
        self.o.cx.update(|window, _| window.refresh());
        self.o.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_name_pressed_where_its_read_shows_who_that_is(cx: &mut TestAppContext) {
    let mut f = super::at_rules_live(cx, false);
    f.elsewhere(
        1,
        yapp_domain::DocEdit::replacing(0, 0, "@tom\n\n@nobody\n\n"),
    );
    f.knows_tom();
    f.press_start_of("doc-block: @nobody");
    assert_eq!(f.card(), None);
    f.press_start_of("doc-block: @tom");
    assert_eq!(f.card().as_deref(), Some("tom"));
}

/// The keys are in the page's text.
fn writes(f: &mut Fx<'_>, word: &str) {
    f.types(word);
    assert!(f.written().unwrap().contains(word), "{word} is in the page");
}

#[gpui::test]
fn a_name_in_the_text_you_write_in_shows_who_that_is(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("@tom ");
    f.knows_tom();
    let name = "page-name: @tom";
    f.click(name);
    assert_eq!(f.card().as_deref(), Some("tom"));
    // The keys stay with the text: what's typed goes there, and the card with it.
    writes(&mut f, "q");
    assert_eq!(f.card(), None);
    f.keys("backspace");
    f.click(name);
    assert_eq!(f.card().as_deref(), Some("tom"));
    f.keys("left");
    assert_eq!(f.card(), None);
    // Escape closes the card, and not the page.
    f.click(name);
    assert_eq!(f.card().as_deref(), Some("tom"));
    f.keys("escape");
    assert_eq!(f.card(), None);
    writes(&mut f, "zz");
}

#[gpui::test]
fn a_click_elsewhere_or_on_the_name_again_closes_the_card(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("@tom and more ");
    f.knows_tom();
    let name = "page-name: @tom";
    f.click(name);
    assert_eq!(f.card().as_deref(), Some("tom"));
    f.click(name);
    assert_eq!(f.card(), None, "the same again");
    f.click(name);
    assert_eq!(f.card().as_deref(), Some("tom"));
    let at = f.o.cx.debug_bounds(name).unwrap();
    let beside = gpui::point(at.right() + gpui::px(40.), at.center().y);
    f.o.cx.simulate_click(beside, gpui::Modifiers::none());
    f.o.cx.run_until_parked();
    assert_eq!(f.card(), None);
    writes(&mut f, "qq");
}

#[gpui::test]
fn what_comes_into_the_text_without_a_key_closes_the_card_too(cx: &mut TestAppContext) {
    let mut f = at_rules(cx);
    f.types("@tom ");
    f.knows_tom();
    f.click("page-name: @tom");
    assert_eq!(f.card().as_deref(), Some("tom"));
    // What another writes leaves it there.
    f.elsewhere(1, yapp_domain::DocEdit::replacing(0, 0, "Hi "));
    assert_eq!(f.card().as_deref(), Some("tom"));
    // Dictated, or composed by an input method.
    let page = f.shell(|s, _, _| s.docs_page().cloned().unwrap());
    let editor = page.read_with(f.o.cx, |p, cx| p.editor_for_tests(cx).unwrap());
    editor.update_in(f.o.cx, |e, window, cx| {
        e.replace_text_in_range(None, "か", window, cx)
    });
    f.o.cx.run_until_parked();
    assert_eq!(f.card(), None);
}

#[gpui::test]
fn a_name_in_a_comment_shows_who_that_is(cx: &mut TestAppContext) {
    let thread = super::comments::about_kind(&person("Ada"), "@tom look");
    let mut f = with_comments(cx, true, vec![thread]);
    f.knows_tom();
    f.click("docs-comments");
    f.press_start_of("doc-comment-text");
    assert_eq!(f.card().as_deref(), Some("tom"));
}
