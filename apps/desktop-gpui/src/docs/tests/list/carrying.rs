//! Dragging a page or a folder into another, and Undo after a move, however it was made.

use std::time::Duration;

use gpui::{
    Modifiers, MouseButton, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent,
    TestAppContext, point, px, size,
};
use yapp_domain::{DocId, DocKind};

use super::super::{Fx, with_raids};
use crate::a11y_tree;
use crate::form::testing::run_jobs_until;

const HERE: &str = "doc-landing: Move here";
const OPENS: Duration = Duration::from_millis(700);
/// Long enough at rest for what came under the pointer to have the frame.
const SEEN: Duration = Duration::from_millis(350);

impl Fx<'_> {
    fn middle(&mut self, of: &'static str) -> Point<Pixels> {
        self.o.cx.debug_bounds(of).expect(of).center()
    }

    /// The button goes down on `row`, beside a toast that lies over it, and the pointer moves on
    /// with it.
    fn picks(&mut self, row: &'static str) {
        let mut at = self.middle(row);
        let toast = self.o.cx.debug_bounds("toast");
        // As wide as its words and the shortcut in it, which aren't the same everywhere.
        if let Some(toast) = toast.filter(|toast| toast.contains(&at)) {
            at.x = toast.left() - px(40.0);
        }
        self.o.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.o
            .cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        for by in [4.0, 12.0] {
            self.moves_to(at + point(px(by), px(0.0)));
        }
    }

    fn moves_to(&mut self, at: Point<Pixels>) {
        self.o
            .cx
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// What's picked up is over `place`.
    fn carries_over(&mut self, place: &'static str) {
        let at = self.middle(place);
        self.moves_to(at);
    }

    fn lets_go(&mut self, over: &'static str) {
        let at = self.middle(over);
        self.moves_to(at);
        self.o
            .cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    fn drags(&mut self, row: &'static str, to: &'static str) {
        self.picks(row);
        self.lets_go(to);
    }

    fn holds_for(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
    }

    /// The strip that says there's no connection is over the list from here on, and moves nothing
    /// under a pointer at rest.
    fn has_its_strip(&mut self) {
        self.holds_for(Duration::from_secs(5));
    }

    /// The place says this with the pointer over it.
    fn notes(&mut self, words: &str) -> bool {
        let selector = format!("doc-landing: {words}").leak();
        self.o.cx.debug_bounds(selector).is_some()
    }

    fn id(&self, title: &str) -> DocId {
        let kept = self.kept.lock().unwrap();
        let mut docs = kept.docs.iter().map(|d| &d[0].summary);
        docs.find(|d| d.title == title).expect(title).id
    }

    /// What `title` stands in on the server.
    fn in_what(&self, title: &str) -> Option<String> {
        let kept = self.kept.lock().unwrap();
        let mut docs = kept.docs.iter().map(|d| &d[0].summary);
        let into = docs.find(|d| d.title == title).expect(title).parent?;
        let mut docs = kept.docs.iter().map(|d| &d[0].summary);
        docs.find(|d| d.id == into).map(|d| d.title.clone())
    }

    fn comes_to_be_in(&mut self, title: &str, what: Option<&str>) {
        let kept = self.kept.clone();
        let is = |kept: &super::super::Kept| {
            let all = || kept.docs.iter().map(|d| &d[0].summary);
            let into = all().find(|d| d.title == title).unwrap().parent;
            let into = into.and_then(|id| all().find(|d| d.id == id));
            into.map(|d| d.title.as_str()) == what
        };
        let came = run_jobs_until(&self.o.rt, self.o.cx, |_| is(&kept.lock().unwrap()));
        assert!(
            came,
            "{title} is in {:?}: {:#?}",
            self.in_what(title),
            self.named()
        );
    }

    /// Someone else does this with the first version of `title`.
    fn on_the_server(
        &mut self,
        title: &str,
        does: impl FnOnce(&mut yapp_protocol::docs::DocSummaryDto),
    ) {
        let mut kept = self.kept.lock().unwrap();
        let mut docs = kept.docs.iter_mut().map(|d| &mut d[0].summary);
        does(docs.find(|d| d.title == title).expect(title));
    }

    fn undoes(&mut self) {
        let at = self.middle("toast");
        assert!(self.has("Button", "Undo"), "{:#?}", self.named());
        let toast = self.o.cx.debug_bounds("toast").unwrap();
        // It's at the end of it, before its shortcut.
        let mut x = toast.right();
        while self.has("Button", "Undo") && x > toast.left() {
            x -= px(6.0);
            self.o.cx.simulate_click(point(x, at.y), Modifiers::none());
            self.o.cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn a_page_dragged_onto_a_folder_goes_into_it_and_undo_brings_it_back(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    assert!(f.o.cx.debug_bounds(HERE).is_some());
    assert_eq!(f.in_what("House rules"), None, "not before it's let go");
    f.lets_go("doc-Raids");
    f.is_told("Moved to Raids.");
    assert_eq!(f.in_what("House rules").as_deref(), Some("Raids"));
    // It's shown where it is now.
    f.sees("TreeItem", "Raids. Folder, 2 inside");
    f.sees("TreeItem", "House rules. Ada, just now");
    f.undoes();
    f.is_told("Moved back to the top of Gamers.");
    assert_eq!(f.in_what("House rules"), None);
}

#[gpui::test]
fn onto_the_name_of_its_workspace_it_goes_to_the_top(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down right");
    // A page takes one as well, with all that's in it.
    f.drags("doc-Bosses", "doc-House rules");
    f.comes_to_be_in("Bosses", Some("House rules"));
    f.is_told("Moved to House rules.");
    f.sees("TreeItem", "House rules. Ada, just now, 1 inside");
    f.drags("doc-Bosses", "docs-top-Gamers");
    f.comes_to_be_in("Bosses", None);
    f.is_told("Moved to the top of Gamers.");
    assert_eq!(f.in_what("The first").as_deref(), Some("Bosses"));
}

#[gpui::test]
fn what_cant_take_it_says_why_and_letting_go_there_does_nothing(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        let officers = kept.add_in(f.ws, None, DocKind::Folder, "Officers", "");
        for versions in &mut kept.docs {
            let doc = &mut versions[0].summary;
            doc.may_change = Some(doc.id != officers.summary.id);
        }
    }
    f.at_docs();
    f.keys("home down right right right");
    f.sees("TreeItem", "The first. Ada, just now");
    let before: Vec<_> = ["Raids", "Bosses", "House rules"]
        .map(|d| f.in_what(d))
        .into();
    for (row, to, why) in [
        ("doc-Raids", "doc-The first", "Not into itself"),
        ("doc-Bosses", "doc-Raids", "It’s here already"),
        ("doc-House rules", "docs-top-Gamers", "It’s here already"),
        ("doc-House rules", "doc-Officers", "You can only read here"),
    ] {
        f.picks(row);
        f.carries_over(to);
        assert!(f.notes(why), "{row} over {to}");
        assert!(!f.notes("Move here"));
        f.lets_go(to);
        assert!(!f.notes(why), "it's put down");
    }
    assert!(!f.o.says("Moved"), "{:#?}", f.named());
    let after: Vec<_> = ["Raids", "Bosses", "House rules"]
        .map(|d| f.in_what(d))
        .into();
    assert_eq!(before, after);
    // Over itself there's nothing to say.
    f.picks("doc-House rules");
    assert!(!f.notes("Not into itself") && !f.notes("Move here"));
}

#[gpui::test]
fn a_folder_with_no_room_for_all_of_it_says_so(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    {
        let mut kept = f.kept.lock().unwrap();
        let mut over = None;
        for title in ["One", "Two", "Three", "Four", "Five"] {
            let made = kept.add_in(f.ws, over, DocKind::Folder, title, "");
            over = Some(made.summary.id);
        }
    }
    (f.o.cx).simulate_resize(size(px(1200.0), px(900.0)));
    f.at_docs();
    f.keys("end right right right right right right right right");
    // Raids is three levels high: under Three there's room for it.
    f.picks("doc-Raids");
    f.carries_over("doc-Four");
    assert!(f.notes("Only 6 levels fit"));
    f.carries_over("doc-Three");
    assert!(f.notes("Move here"));
    f.keys("escape");
}

#[gpui::test]
fn held_over_a_closed_folder_it_opens_and_closes_again_after(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.has_its_strip();
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    assert!(!f.o.says("Bosses. Ada"), "not at once");
    f.holds_for(OPENS);
    f.sees("TreeItem", "Bosses. Ada, just now, 1 inside");
    f.carries_over("doc-Bosses");
    f.holds_for(OPENS);
    f.sees("TreeItem", "The first. Ada, just now");
    // It was only on the way.
    f.keys("escape");
    assert!(!f.has("TreeItem", "Bosses. Ada, just now, 1 inside"));
    // Let go in there it stays open, down to where it went.
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    f.holds_for(OPENS);
    f.lets_go("doc-Bosses");
    f.comes_to_be_in("House rules", Some("Bosses"));
    f.sees("TreeItem", "House rules. Ada, just now");
}

#[gpui::test]
fn escape_or_letting_go_elsewhere_leaves_it_where_it_was(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    f.keys("escape");
    assert!(!f.notes("Move here"));
    assert!(f.has("Heading", "Docs"), "it only let go");
    // The button comes up after that.
    f.lets_go("doc-Raids");
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    f.lets_go("docs-latest");
    f.holds_for(OPENS);
    assert!(!f.notes("Move here"));
    assert_eq!(f.in_what("House rules"), None);
    assert!(!f.o.says("Moved"), "{:#?}", f.named());
    // Under the last row is no place either.
    let list = f.o.cx.debug_bounds("docs-list").unwrap();
    f.picks("doc-House rules");
    f.moves_to(point(list.center().x, list.bottom() - px(50.0)));
    assert!(!f.notes("Move here"));
    f.keys("escape");
}

#[gpui::test]
fn a_press_that_slips_a_little_still_opens_the_page(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    let at = f.middle("doc-House rules");
    f.o.cx
        .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    let slipped = at + point(px(5.0), px(1.0));
    f.moves_to(slipped);
    f.o.cx
        .simulate_mouse_up(slipped, MouseButton::Left, Modifiers::none());
    f.sees("Heading", "Be kind");
}

#[gpui::test]
fn held_at_the_bottom_of_a_long_list_that_scrolls(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    for n in 0..60 {
        let title = format!("Page {n}");
        (f.kept.lock().unwrap()).add_in(f.ws, None, DocKind::Page, &title, "");
    }
    f.at_docs();
    f.picks("doc-House rules");
    let list = f.o.cx.debug_bounds("docs-list").unwrap();
    f.moves_to(point(list.center().x, list.bottom() - px(20.0)));
    assert!(f.o.cx.debug_bounds("doc-Page 59").is_none());
    for _ in 0..400 {
        f.holds_for(Duration::from_millis(16));
    }
    // With the pointer at rest it's over what came under it, also as the list got shorter: there's
    // a strip under it by now that says there's no connection.
    assert!(f.notes("Move here"));
    f.lets_go("doc-Page 59");
    f.comes_to_be_in("House rules", Some("Page 59"));
}

#[gpui::test]
fn in_latest_and_while_finding_nothing_is_dragged(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.click("docs-latest");
    f.picks("doc-House rules");
    f.carries_over("doc-Bosses");
    assert!(!f.notes("Move here"));
    f.lets_go("doc-Bosses");
    f.click("docs-folders");
    f.click("docs-find");
    f.types("s");
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    assert!(!f.notes("Move here"));
    f.lets_go("doc-Raids");
    assert_eq!(f.in_what("House rules"), None);
}

#[gpui::test]
fn who_may_not_move_a_page_doesnt_pick_it_up(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, false);
    f.at_docs();
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    assert!(!f.notes("You can only read here") && !f.notes("Move here"));
    f.lets_go("doc-Raids");
    assert_eq!(f.in_what("House rules"), None);
}

#[gpui::test]
fn where_others_see_it_its_asked_in_the_words_of_move(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.on_the_server("Raids", |doc| doc.closed = true);
    f.at_docs();
    f.keys("down right");
    f.drags("doc-Bosses", "docs-top-Gamers");
    assert!(
        f.o.says("Move Bosses to the top of Gamers?"),
        "{:#?}",
        f.named()
    );
    assert!(f.warns(
        "What’s inside goes along. Everyone in Gamers sees it there and can change it, unless its \
         own access says otherwise."
    ));
    f.keys("escape");
    assert_eq!(f.in_what("Bosses").as_deref(), Some("Raids"));
    f.drags("doc-Bosses", "docs-top-Gamers");
    f.keys("enter");
    f.comes_to_be_in("Bosses", None);
    // And into what's closed.
    f.sees("TreeItem", "Raids. Folder, Empty, only some see it");
    f.drags("doc-House rules", "doc-Raids");
    assert!(f.warns("Whoever sees the new place sees it there"));
    assert_eq!(f.in_what("House rules"), None, "nobody said yes yet");
}

/// Who doesn't manage the workspace opens nothing up, also not what they closed off.
#[gpui::test]
fn what_a_member_cant_take_back_has_no_undo(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.kept.lock().unwrap().only_writes = true;
    f.on_the_server("Raids", |doc| doc.closed = true);
    f.on_the_server("House rules", |doc| doc.may_delete = Some(true));
    f.at_docs();
    f.keys("down right");
    f.picks("doc-Bosses");
    f.carries_over("docs-top-Gamers");
    assert!(f.notes("You can’t change who sees it"));
    f.keys("escape");
    f.drags("doc-House rules", "doc-Raids");
    f.keys("enter");
    f.is_told("Moved to Raids.");
    assert!(!f.has("Button", "Undo"), "{:#?}", f.named());
}

#[gpui::test]
fn undo_is_there_after_move_from_the_menu(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("shift-f10");
    f.click("menu: Move…");
    f.types("raids bos");
    f.keys("enter");
    f.is_told("Moved to Bosses.");
    f.undoes();
    f.is_told("Moved back to the top of Gamers.");
    assert_eq!(f.in_what("House rules"), None);
}

/// Bosses was moved from Raids to the top, and Undo is still there.
fn moved_to_the_top(cx: &mut TestAppContext) -> Fx<'_> {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down right");
    f.drags("doc-Bosses", "docs-top-Gamers");
    f.is_told("Moved to the top of Gamers.");
    f
}

#[gpui::test]
fn an_undo_thats_refused_once_youre_elsewhere_says_so(cx: &mut TestAppContext) {
    let mut f = moved_to_the_top(cx);
    f.goes_to(0);
    f.click("open-docs");
    f.sees("Group", "Work");
    f.kept.lock().unwrap().lost = true;
    f.undoes();
    f.is_told("Bosses isn’t moved back. ");
}

#[gpui::test]
fn an_undo_in_a_community_you_lost_says_so(cx: &mut TestAppContext) {
    let mut f = moved_to_the_top(cx);
    f.loses_gamers();
    f.undoes();
    f.is_told("Bosses isn’t moved back: you’re not in its community any more.");
}

/// Bosses was moved from Raids to the top; then `meanwhile` happens, and Undo is pressed.
fn undone_too_late(cx: &mut TestAppContext, meanwhile: impl FnOnce(&mut Fx), says: &str) {
    let mut f = moved_to_the_top(cx);
    meanwhile(&mut f);
    f.undoes();
    f.is_told(&format!("Bosses isn’t moved back: {says}."));
}

#[gpui::test]
fn undo_says_so_when_the_page_is_deleted(cx: &mut TestAppContext) {
    let deletes = |f: &mut Fx| {
        (f.kept.lock().unwrap().docs).retain(|d| d[0].summary.title != "Bosses");
    };
    undone_too_late(cx, deletes, "it’s deleted, or you can’t see it any more");
}

#[gpui::test]
fn undo_says_so_when_it_was_moved_again(cx: &mut TestAppContext) {
    let moves = |f: &mut Fx| {
        let rules = f.id("House rules");
        f.on_the_server("Bosses", |doc| doc.parent = Some(rules));
    };
    undone_too_late(cx, moves, "it was moved again");
}

#[gpui::test]
fn undo_says_so_when_where_it_was_is_gone(cx: &mut TestAppContext) {
    let deletes = |f: &mut Fx| {
        (f.kept.lock().unwrap().docs).retain(|d| d[0].summary.title != "Raids");
    };
    undone_too_late(
        cx,
        deletes,
        "where it was is deleted, or you can’t see that any more",
    );
}

#[gpui::test]
fn undo_says_so_when_you_may_not_any_more(cx: &mut TestAppContext) {
    let forbids = |f: &mut Fx| f.on_the_server("Raids", |doc| doc.may_change = Some(false));
    undone_too_late(cx, forbids, "you can’t put it there any more");
}

#[gpui::test]
fn undo_says_so_when_you_may_not_take_it_out_any_more(cx: &mut TestAppContext) {
    let forbids = |f: &mut Fx| f.on_the_server("Bosses", |doc| doc.may_change = Some(false));
    undone_too_late(cx, forbids, "you can’t move it any more");
}

#[gpui::test]
fn a_page_that_went_away_while_its_carried_goes_nowhere(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.picks("doc-House rules");
    f.carries_over("doc-Raids");
    f.kept.lock().unwrap().docs.remove(0);
    f.hears_of_it();
    f.gone("TreeItem", "House rules. Ada, just now");
    f.lets_go("doc-Raids");
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.with_role("AlertDialog").is_empty());
    assert!(!f.o.says("Moved"), "{:#?}", f.named());
}

impl Fx<'_> {
    /// Besides what's there, the folder Officers and the page Goer.
    fn has_officers_and_goer(&mut self) {
        let mut kept = self.kept.lock().unwrap();
        kept.add_in(self.ws, None, DocKind::Folder, "Officers", "");
        kept.add_in(self.ws, None, DocKind::Page, "Goer", "");
    }

    /// The button comes up where it is.
    fn lets_go_there(&mut self, at: Point<Pixels>) {
        (self.o.cx).simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// The row that says "Move here".
    fn framed(&mut self, rows: &[&'static str]) -> Option<&'static str> {
        let note = self.o.cx.debug_bounds(HERE)?.center();
        let mut rows = rows.iter().copied();
        rows.find(|row| {
            let at = self.o.cx.debug_bounds(row);
            at.is_some_and(|at| at.contains(&note))
        })
    }

    /// The button goes down in the middle of `what`, slips a little and comes up.
    fn slips_on(&mut self, what: &'static str) {
        let at = self.middle(what);
        (self.o.cx).simulate_mouse_move(at, None, Modifiers::none());
        (self.o.cx).simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        let slipped = at + point(px(4.0), px(0.0));
        self.moves_to(slipped);
        self.lets_go_there(slipped);
    }
}

/// What was said of the last move lies over the end of what's seen of the list for a while: in a
/// window as low as this over its top.
#[gpui::test]
fn it_can_be_let_go_through_a_toast(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down right");
    f.drags("doc-Bosses", "doc-House rules");
    f.is_told("Moved to House rules.");
    f.sees("TreeItem", "House rules. Ada, just now, 1 inside");
    f.picks("doc-Bosses");
    let top = f.o.cx.debug_bounds("docs-top-Gamers").unwrap();
    (f.o.cx).simulate_resize(size(px(1200.0), top.bottom() + px(16.0)));
    f.o.cx.run_until_parked();
    let toast = f.o.cx.debug_bounds("toast").unwrap();
    let top = f.o.cx.debug_bounds("docs-top-Gamers").unwrap();
    let under = top.intersect(&toast).center();
    assert!(top.contains(&under) && toast.contains(&under));
    f.moves_to(under);
    assert!(f.notes("Move here"));
    f.lets_go_there(under);
    f.comes_to_be_in("Bosses", None);
}

/// Goer is held over Raids, with the pointer at rest, and then the strip comes that says there's
/// no connection: Raids is further down, and something else is there.
fn held_as_the_strip_comes(cx: &mut TestAppContext) -> (Fx<'_>, Point<Pixels>) {
    let mut f = with_raids(cx, true);
    f.has_officers_and_goer();
    f.at_docs();
    f.shell(|s, _, cx| {
        let offline = yapp_client_core::ConnectionState::Offline { retry_in_ms: 800 };
        s.connection_is(offline, cx);
    });
    f.picks("doc-Goer");
    let raids = f.o.cx.debug_bounds("doc-Raids").unwrap();
    let at = raids.center();
    f.moves_to(at);
    assert_eq!(f.framed(&["doc-Raids"]), Some("doc-Raids"));
    let is_over = |f: &mut Fx| {
        let raids = f.o.cx.debug_bounds("doc-Raids").unwrap();
        raids.contains(&at)
    };
    let mut waited = Duration::ZERO;
    while is_over(&mut f) {
        f.holds_for(Duration::from_millis(16));
        waited += Duration::from_millis(16);
        assert!(waited < Duration::from_secs(5), "the strip never came");
    }
    (f, at)
}

#[gpui::test]
fn let_go_just_as_the_rows_moved_it_goes_nowhere(cx: &mut TestAppContext) {
    let (mut f, at) = held_as_the_strip_comes(cx);
    // It's drawn again by then, and a hand is never quite still.
    f.holds_for(Duration::from_millis(48));
    f.moves_to(at + point(px(1.0), px(0.0)));
    assert!(!f.notes("Move here"));
    f.lets_go_there(at + point(px(1.0), px(0.0)));
    // Nothing was on its way to the server: the next is moved, and only that.
    f.drags("doc-Officers", "doc-Raids");
    f.comes_to_be_in("Officers", Some("Raids"));
    assert_eq!(f.in_what("Goer"), None);
}

#[gpui::test]
fn after_the_rows_moved_it_goes_where_the_frame_is(cx: &mut TestAppContext) {
    let (mut f, at) = held_as_the_strip_comes(cx);
    f.holds_for(SEEN);
    let rows = ["doc-Raids", "doc-House rules"];
    assert_eq!(f.framed(&rows), Some("doc-House rules"));
    f.lets_go_there(at);
    f.comes_to_be_in("Goer", Some("House rules"));
}

#[gpui::test]
fn as_rows_go_the_frame_is_on_what_came_under_the_pointer_and_there_it_goes(
    cx: &mut TestAppContext,
) {
    let mut f = with_raids(cx, true);
    f.has_officers_and_goer();
    f.at_docs();
    f.has_its_strip();
    // Someone deletes the row over Raids. The app hears of it, and asks for the list in a moment.
    let ws = f.ws;
    f.shell(|s, _, cx| s.doc_list_changed(ws, cx));
    f.holds_for(Duration::from_millis(900));
    f.kept.lock().unwrap().docs.remove(0);
    f.picks("doc-Goer");
    let at = f.middle("doc-Raids");
    f.moves_to(at);
    let rows = ["doc-Raids", "doc-Officers"];
    assert_eq!(f.framed(&rows), Some("doc-Raids"));
    f.holds_for(Duration::from_millis(100));
    f.gone("TreeItem", "House rules. Ada, just now");
    f.holds_for(SEEN);
    assert_eq!(f.framed(&rows), Some("doc-Officers"));
    f.lets_go_there(at);
    f.comes_to_be_in("Goer", Some("Officers"));
}

#[gpui::test]
fn it_goes_nowhere_if_the_list_moved_since_it_was_drawn(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.has_officers_and_goer();
    for n in 0..60 {
        let title = format!("Page {n}");
        (f.kept.lock().unwrap()).add_in(f.ws, None, DocKind::Page, &title, "");
    }
    f.at_docs();
    f.has_its_strip();
    f.picks("doc-Goer");
    let at = f.middle("doc-Raids");
    f.moves_to(at);
    // One row further, and the button comes up before that's on the screen.
    f.o.cx.update(|window, cx| {
        let wheel = ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-32.0))),
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::Scroll(wheel), cx);
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count: 1,
        };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    f.o.cx.run_until_parked();
    // Nothing was on its way to the server: the next is moved, and only that.
    f.drags("doc-Page 5", "doc-Raids");
    f.comes_to_be_in("Page 5", Some("Raids"));
    assert_eq!(f.in_what("Goer"), None);
}

#[gpui::test]
fn a_press_that_slips_on_the_arrow_or_the_button_is_theirs(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.keys("down right");
    f.slips_on("doc-arrow-Bosses");
    f.sees("TreeItem", "The first. Ada, just now");
    f.slips_on("doc-more-Bosses");
    assert!(f.has("Menu", "Bosses"), "{:#?}", f.named());
    f.keys("escape");
    // And the keys are in the list after it.
    f.slips_on("doc-arrow-Bosses");
    f.keys("home");
    assert_eq!(f.at().as_deref(), Some("House rules. Ada, just now"));
}

#[gpui::test]
fn another_button_calls_the_drag_off_and_opens_no_menu(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    f.at_docs();
    f.picks("doc-House rules");
    let at = f.middle("doc-Raids");
    f.moves_to(at);
    (f.o.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    (f.o.cx).simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    f.o.cx.run_until_parked();
    assert!(!f.notes("Move here"));
    f.lets_go_there(at);
    f.holds_for(OPENS);
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.with_role("Menu").is_empty(), "{:#?}", f.named());
    assert_eq!(f.in_what("House rules"), None);
    assert!(!f.o.says("Moved"), "{:#?}", f.named());
}

/// Raids and Officers are closed, and Raids is open in the list.
fn with_two_closed(cx: &mut TestAppContext) -> Fx<'_> {
    let mut f = with_raids(cx, true);
    f.has_officers_and_goer();
    f.on_the_server("Raids", |doc| doc.closed = true);
    f.on_the_server("Officers", |doc| doc.closed = true);
    f.at_docs();
    f.keys("down right");
    f
}

#[gpui::test]
fn undo_asks_first_where_more_would_see_the_page_than_did(cx: &mut TestAppContext) {
    let mut f = with_two_closed(cx);
    f.drags("doc-Bosses", "doc-Officers");
    f.keys("enter");
    f.is_told("Moved to Officers.");
    f.on_the_server("Raids", |doc| doc.closed = false);
    f.undoes();
    f.sees("AlertDialog", "Move Bosses to Raids?");
    assert_eq!(f.in_what("Bosses").as_deref(), Some("Officers"));
    f.keys("enter");
    f.comes_to_be_in("Bosses", Some("Raids"));
}

#[gpui::test]
fn undo_asks_nothing_where_its_as_it_was(cx: &mut TestAppContext) {
    let mut f = with_two_closed(cx);
    f.drags("doc-Bosses", "doc-Officers");
    f.keys("enter");
    f.is_told("Moved to Officers.");
    f.undoes();
    f.is_told("Moved back to Raids.");
    assert_eq!(f.in_what("Bosses").as_deref(), Some("Raids"));
}

#[gpui::test]
fn a_question_thats_out_of_date_is_asked_anew(cx: &mut TestAppContext) {
    let mut f = with_two_closed(cx);
    f.drags("doc-Bosses", "doc-Officers");
    let loses = "Whoever doesn’t see the new place can’t see it any more.";
    assert!(f.warns(loses));
    // By the time it's answered everyone sees Officers.
    f.on_the_server("Officers", |doc| doc.closed = false);
    f.hears_of_it();
    f.sees("TreeItem", "Officers. Folder, Empty");
    f.keys("enter");
    f.holds_for(OPENS);
    assert_eq!(f.in_what("Bosses").as_deref(), Some("Raids"), "not yet");
    assert!(f.has("AlertDialog", "Move Bosses to Officers?"));
    assert!(!f.warns(loses));
    f.keys("enter");
    f.comes_to_be_in("Bosses", Some("Officers"));
}

#[gpui::test]
fn a_place_chosen_in_the_list_that_opened_up_meanwhile_is_asked_about(cx: &mut TestAppContext) {
    let mut f = with_two_closed(cx);
    f.keys("down shift-f10");
    f.click("menu: Move…");
    f.types("officers");
    let tree = a11y_tree::tree(f.o.cx);
    let says = tree.one("Dialog").description.clone().unwrap_or_default();
    assert!(says.ends_with("Whoever doesn’t see the new place can’t see it any more."));
    f.on_the_server("Officers", |doc| doc.closed = false);
    f.hears_of_it();
    f.keys("enter");
    f.sees("AlertDialog", "Move Bosses to Officers?");
    assert_eq!(f.in_what("Bosses").as_deref(), Some("Raids"));
}
