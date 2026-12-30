//! What "Find a page" finds in the text of pages: under the names, asked for once nobody has typed
//! for a moment, and opened where the words are.

use std::time::Duration;

use gpui::{KeyUpEvent, Keystroke, TestAppContext};
use yapp_client_core::ConnectionState;

use crate::docs::tests::{Fx, with_raids};

const PAUSE: Duration = Duration::from_millis(260);

/// At the list, on a server that searches the text too.
fn at_docs(cx: &mut TestAppContext) -> Fx<'_> {
    let mut f = with_raids(cx, true);
    f.shell(|s, _, _| {
        s.client.pretend_online();
        s.client.pretend_doc_search();
    });
    f.at_docs();
    f.keys("cmd-f");
    f
}

impl Fx<'_> {
    fn pauses(&mut self) {
        self.o.cx.executor().advance_clock(PAUSE);
        self.o.cx.run_until_parked();
    }

    fn searched(&self) -> Vec<String> {
        self.kept.lock().unwrap().searched.clone()
    }

    /// The button or field that has the keys.
    fn focused(&mut self) -> Option<String> {
        let tree = crate::a11y_tree::tree(self.o.cx);
        let focus = tree.focus.clone()?;
        tree.nodes.into_iter().find(|n| n.key == focus)?.label
    }

    fn scrolled_down(&mut self) -> bool {
        self.shell(|s, _, cx| s.docs_page().unwrap().read(cx).scrolled(cx) > gpui::px(500.))
    }

    /// The connection is `state` now.
    fn is(&mut self, state: ConnectionState) {
        self.shell(|s, _, cx| {
            s.client.pretend_connection(state);
            s.docs_changed(cx);
        });
    }
}

const BITES: &str = "The first. Ada, just now, in Raids › Bosses, “It bites”";

#[gpui::test]
fn words_in_the_text_are_found_after_the_names(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    // "The first" by its name; Bosses has it in its text, which says "All of them".
    f.types("the");
    assert!(f.has("Status", "Looking in the pages…"), "{:#?}", f.named());
    assert_eq!(
        f.under("1 page"),
        ["The first. Ada, just now, in Raids › Bosses"]
    );
    f.pauses();
    f.sees("Group", "In the text");
    let bosses = "Bosses. Ada, just now, in Raids, “All of them”";
    f.sees("ListBoxOption", bosses);
    assert_eq!(f.under("In the text"), [bosses]);
    // By the keys from the one to the other.
    f.keys("down");
    let tree = crate::a11y_tree::tree(f.o.cx);
    let options = tree.with_role("ListBoxOption").into_iter();
    let chosen = options.filter(|n| n.selected == Some(true));
    let chosen: Vec<_> = chosen.filter_map(|n| n.label.as_deref()).collect();
    assert_eq!(chosen, [bosses]);
}

#[gpui::test]
fn the_server_is_asked_once_for_what_was_typed(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.types("b");
    f.pauses();
    assert!(
        f.searched().is_empty(),
        "one letter is no word to search for"
    );
    f.types("i");
    f.types("te");
    assert!(f.searched().is_empty(), "somebody is typing");
    f.pauses();
    f.sees("ListBoxOption", BITES);
    assert_eq!(f.searched(), ["bite"]);
    // The same words: nothing to ask.
    f.types(" ");
    f.pauses();
    assert_eq!(f.searched(), ["bite"]);
    assert!(f.has("ListBoxOption", BITES));
}

#[gpui::test]
fn a_late_answer_never_comes_in_place_of_a_newer_one(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.kept.lock().unwrap().slow_searches = Some(Default::default());
    f.types("bites");
    f.pauses();
    f.did(|kept| kept.searched == ["bites"]);
    // The answer to that comes from here on, and nobody waits for it any more.
    f.keys("secondary-a");
    f.types("kind");
    f.kept.lock().unwrap().slow_searches = None;
    crate::form::testing::run_jobs(&f.o.rt, f.o.cx);
    assert!(!f.has("ListBoxOption", BITES), "{:#?}", f.named());
    f.pauses();
    f.did(|kept| kept.searched == ["bites", "kind"]);
    let rules = "House rules. Ada, just now, “Be kind”";
    f.sees("ListBoxOption", rules);
    assert_eq!(f.under("In the text"), [rules]);
}

#[gpui::test]
fn nothing_found_is_said_once_both_were_looked_at(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.types("dragon");
    let nothing = "No page has “dragon” in its name or its text.";
    assert!(!f.has("Status", nothing));
    f.pauses();
    f.sees("Status", nothing);
    assert!(!f.has("Group", "In the text"));
}

#[gpui::test]
fn without_a_connection_it_says_so_and_asks_when_its_back(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.is(ConnectionState::Offline { retry_in_ms: 0 });
    f.types("bites");
    f.pauses();
    let said = "Not connected. Only names are found until you are.";
    assert!(f.has("Status", said), "{:#?}", f.named());
    assert!(f.searched().is_empty());
    f.is(ConnectionState::Online);
    f.shell(|s, _, cx| s.docs_connected(cx));
    f.did(|kept| kept.lists_asked > 1);
    f.gone("Status", said);
    f.pauses();
    f.sees("ListBoxOption", BITES);
}

#[gpui::test]
fn a_search_that_failed_is_tried_again_by_the_keyboard(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.kept.lock().unwrap().searches_broken = true;
    f.types("bites");
    f.pauses();
    f.sees("Button", "Try again");
    f.kept.lock().unwrap().searches_broken = false;
    let mut went = Vec::new();
    while f.focused().as_deref() != Some("Try again") {
        went.push(f.focused());
        assert!(went.len() < 20, "no way to it: {went:?}");
        f.keys("tab");
    }
    f.keys("enter");
    // A button acts as the key comes up, which `keys` leaves out.
    let keystroke = Keystroke::parse("enter").unwrap();
    f.o.cx.simulate_event(KeyUpEvent { keystroke });
    assert_eq!(f.focused().as_deref(), Some("Find a page"));
    f.pauses();
    f.sees("ListBoxOption", BITES);
}

#[gpui::test]
fn an_older_server_isnt_asked(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.shell(|s, _, _| s.client.pretend_online());
    f.at_docs();
    f.keys("cmd-f");
    f.types("bites");
    f.pauses();
    assert!(f.has("Status", "No page is called “bites”."));
    assert!(f.searched().is_empty());
}

#[gpui::test]
fn a_page_that_leaves_the_list_leaves_what_was_found(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.types("bites");
    f.pauses();
    f.sees("ListBoxOption", BITES);
    let title = |d: &Vec<yapp_protocol::docs::DocDto>| d[0].summary.title != "The first";
    f.kept.lock().unwrap().docs.retain(title);
    f.hears_of_it();
    f.gone("ListBoxOption", BITES);
}

/// House rules in the middle of a long text.
fn long() -> String {
    let fill = "Nothing to see here.\n\n".repeat(150);
    format!("{fill}## Raids\n\nBring **food** for all.\n\n{fill}")
}

fn opens_at_food(f: &mut Fx, may_change: bool) {
    let mut kept = f.kept.lock().unwrap();
    kept.docs[0].last_mut().unwrap().text = long();
    drop(kept);
    f.types("food");
    f.pauses();
    f.sees(
        "ListBoxOption",
        "House rules. Ada, just now, “Bring food for all.”",
    );
    f.keys("enter");
    f.opened(may_change, 0, &long());
    for _ in 0..4 {
        f.o.cx.update(|window, _| window.refresh());
        f.o.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_page_opens_where_the_words_are_and_you_type_there(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.pretend_live();
    opens_at_food(&mut f, true);
    assert!(f.scrolled_down(), "it's in view");
    f.types("good ");
    let now = long().replace("**food", "**good food");
    assert_eq!(f.page(), now, "before them, and none of them replaced");
}

#[gpui::test]
fn someone_who_only_reads_has_them_in_view_and_selected(cx: &mut TestAppContext) {
    let mut f = at_docs(cx);
    f.pretend_live();
    opens_at_food(&mut f, false);
    assert!(f.scrolled_down(), "it's in view");
    f.keys("cmd-c");
    assert_eq!(f.copied().as_deref(), Some("food"));
}
