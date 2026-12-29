//! The checkmark over a page people type in: when it was saved, by whom, and which version it is.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext};
use yapp_domain::{DocEdit, DocEditId};
use yapp_protocol::docs_live::{DocEdited, DocEditedDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::UserDto;

use super::super::Fx;
use super::{RULES, at_rules_live};
use crate::shell_fixture::person;

impl Fx<'_> {
    /// `person` writes an x at the top, as the `number`th edit.
    fn writes(&mut self, number: u64, person: &UserDto) {
        let doc_id = self.rules().id;
        self.said(ServerFrame::DocEdited(DocEdited {
            doc_id,
            number,
            edits: vec![DocEditedDto {
                number,
                id: DocEditId::new(),
                user_id: Some(person.id),
                edit: DocEdit::replacing(0, 0, "x"),
            }],
        }));
    }

    /// House rules is version `version` by now, as it was `minutes` ago.
    fn was_saved(&mut self, version: u32, minutes: i64) {
        let mut kept = self.kept.lock().unwrap();
        for at in 1..version {
            kept.save(0, "Mira", format!("House rules, {at}"), RULES.into());
        }
        let newest = &mut kept.docs[0].last_mut().unwrap().summary;
        newest.title = "House rules".into();
        newest.changed_at -= time::Duration::minutes(minutes);
    }

    fn points_at_saved(&mut self) {
        let at = self.o.cx.debug_bounds("doc-status").expect("a checkmark");
        let at = at.center();
        self.o.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.o.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_checkmark_says_when_it_was_saved_by_whom_and_which_version(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.was_saved(7, 2);
    f.opened(true, 1, RULES);
    for wide in [1600., 560.] {
        (f.o.cx).simulate_resize(gpui::size(gpui::px(wide), gpui::px(600.)));
        f.sees("Button", "Saved 2 minutes ago by Mira. Version 7.");
        let at = f.o.cx.debug_bounds("doc-status").unwrap();
        assert_eq!(at.size.width, at.size.height, "a sign, no words");
    }
    f.points_at_saved();
    assert!(f.o.cx.debug_bounds("tooltip").is_none());
    f.o.cx.executor().advance_clock(Duration::from_millis(800));
    f.o.cx.update(|window, _| window.refresh());
    f.o.cx.run_until_parked();
    let tip =
        f.o.cx
            .debug_bounds("tooltip: Saved 2 min ago by Mira. Version 7.");
    assert!(tip.is_some(), "the same in short, for who points at it");
}

#[gpui::test]
fn pressing_the_checkmark_opens_the_versions(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.was_saved(2, 0);
    f.click("doc-status");
    f.sees("ListItem", "Version 2, the newest. Mira, just now");
    f.sees("Heading", "History of House rules");
    f.keys("escape");
    assert_eq!(f.written().as_deref(), Some(RULES));
}

#[gpui::test]
fn what_was_written_since_is_said_with_who_wrote_it(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let tom = person("Tom");
    f.knows(&[&tom]);
    f.are_there(vec![super::is_there(&tom, true)]);
    f.writes(1, &tom);
    f.sees(
        "Button",
        "Saved just now by Tom. Version 1, with changes since.",
    );
    // The server made a version of it meanwhile, and says nothing: it's asked.
    f.was_saved(2, 0);
    f.points_at_saved();
    f.sees("Button", "Saved just now by Tom. Version 2.");
    f.writes(2, &tom);
    f.sees(
        "Button",
        "Saved just now by Tom. Version 2, with changes since.",
    );
}

#[gpui::test]
fn what_was_written_since_before_you_came_is_said_without_pointing(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.kept.lock().unwrap().typing = true;
    f.client().pretend_docs_disconnected();
    f.o.cx.run_until_parked();
    f.opened(true, 1, RULES);
    f.sees(
        "Button",
        "Saved just now by Ada. Version 1, with changes since.",
    );
}

#[gpui::test]
fn a_new_version_is_heard_of_without_pointing(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let tom = person("Tom");
    f.knows(&[&tom]);
    f.writes(1, &tom);
    f.sees(
        "Button",
        "Saved just now by Tom. Version 1, with changes since.",
    );
    f.was_saved(2, 0);
    let a_minute = |f: &mut Fx<'_>| {
        f.o.cx.executor().advance_clock(Duration::from_secs(61));
        f.o.cx.run_until_parked();
    };
    a_minute(&mut f);
    f.sees("Button", "Saved just now by Tom. Version 2.");
    // Nothing's left to hear of: nobody asks each minute.
    let asked = f.kept.lock().unwrap().versions_asked;
    a_minute(&mut f);
    a_minute(&mut f);
    f.sees("Button", "Saved just now by Tom. Version 2.");
    assert_eq!(f.kept.lock().unwrap().versions_asked, asked);
}

#[gpui::test]
fn you_are_you_among_those_who_wrote_it(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let (me, tom) = (f.client().user(), person("Tom"));
    f.kept.lock().unwrap().docs[0][0].summary.authors = vec![tom, me];
    f.opened(true, 1, RULES);
    f.sees("Button", "Saved just now by Tom, you. Version 1.");
}

#[gpui::test]
fn what_you_wrote_was_saved_by_you(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    let me = f.shell(|s, _, _| s.client.user());
    f.writes(1, &me);
    f.sees(
        "Button",
        "Saved just now by you. Version 1, with changes since.",
    );
}

#[gpui::test]
fn how_long_ago_goes_on_while_the_page_is_open(cx: &mut TestAppContext) {
    let mut f = at_rules_live(cx, true);
    f.was_saved(2, 0);
    f.opened(true, 1, RULES);
    let told = std::rc::Rc::new(std::cell::Cell::new(0));
    let page = f.shell(|s, _, _| s.docs_page().cloned().unwrap());
    let counts = told.clone();
    f.o.cx
        .update(|_, cx| cx.observe(&page, move |_, _| counts.set(counts.get() + 1)))
        .detach();
    f.o.cx.executor().advance_clock(Duration::from_secs(61));
    f.o.cx.run_until_parked();
    assert_eq!(told.get(), 1, "drawn anew each minute");
}

/// A sign alone could be missed, and nobody can hear it.
#[gpui::test]
fn whats_not_saved_yet_is_said_in_words_in_every_window(cx: &mut TestAppContext) {
    for is_offline in [false, true] {
        let mut f = at_rules_live(cx, true);
        f.types("x");
        if is_offline {
            f.client().pretend_docs_disconnected();
        }
        for wide in [1600., 560.] {
            (f.o.cx).simulate_resize(gpui::size(gpui::px(wide), gpui::px(600.)));
            f.o.cx.run_until_parked();
            let (role, says, shown) = match is_offline {
                true => (
                    "Status",
                    "Not connected. What you write is kept here.",
                    "doc-status: Not connected",
                ),
                false => ("Label", "Saving…", "doc-status: Saving…"),
            };
            assert!(f.has(role, says), "{:#?}", f.named());
            assert!(f.o.cx.debug_bounds(shown).is_some(), "{shown}, {wide} wide");
        }
    }
}
