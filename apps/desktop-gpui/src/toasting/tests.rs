//! Where a toast is: in the corner, and off what you write in, read and press there.

use std::rc::Rc;

use gpui::{Bounds, Pixels, SharedString, TestAppContext, px, size};
use yapp_domain::Role;

use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::ui::sheet::AROUND;
use crate::ui::shortcut::testing::with_both_names;

/// More than a row in any window here, and its rows reach far to the right.
const LONG: &str = "The build was slow because every helper asked for the same cache at once, \
    then two of them waited for each other, and the third one gave up and started over from the \
    beginning, which made the other two wait again for a good while longer than before.";
const WORDY: &str = "Couldn't save that, as the server didn't answer in time: it tries again by \
    itself in a minute, and what you wrote is still here";

/// General with what Mira `said` in a window this big, and a toast that `says` something, with
/// Undo.
fn general<'a>(
    cx: &'a mut TestAppContext,
    said: &[&str],
    (width, height): (f32, f32),
    says: impl Into<SharedString>,
) -> Opened<'a> {
    let home = workspace("Home", Role::Member, &["general"]);
    let general = home.channels[0].id;
    let mira = person("Mira");
    let said = (1..).zip(said);
    let said = said.map(|(n, body)| message(general, n, &mira, body));
    let mut o = open(cx, vec![home], said.collect());
    o.cx.simulate_resize(size(px(width), px(height)));
    o.shell(|s, _, cx| {
        s.left_at.details_open = false;
        s.show_toast(says, Some(Rc::new(|_, _, _| {})), cx);
    });
    o.cx.run_until_parked();
    o
}

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what).expect(what)
}

#[gpui::test]
fn a_toast_stands_in_the_corner_above_the_composer(cx: &mut TestAppContext) {
    let mut o = general(cx, &["hello", "good morning"], (1200.0, 800.0), "Sent");
    let (toast, composer) = (at(&mut o, "toast"), at(&mut o, "composer-box"));
    assert_eq!(toast.right(), px(1200.0 - AROUND - 16.0));
    let gap = composer.top() - toast.bottom();
    assert!(gap >= px(8.0) && gap < px(16.0), "{toast:?} {composer:?}");
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        cx.notify();
    });
    let (toast, details) = (at(&mut o, "toast"), at(&mut o, "section-Side"));
    assert!(toast.right() <= details.left(), "{toast:?} {details:?}");
}

/// Its last row has its end free, and the one before hasn't.
#[gpui::test]
fn a_toast_keeps_clear_of_the_newest_message(cx: &mut TestAppContext) {
    for width in [1200.0, 900.0, 700.0] {
        let mut o = general(cx, &["hello", LONG], (width, 800.0), "Message deleted");
        let (toast, words) = (at(&mut o, "toast"), at(&mut o, "text-1"));
        assert!(words.size.height > px(40.0), "more than a row");
        assert!(!toast.intersects(&words), "{width}: {toast:?} {words:?}");
        assert!(toast.bottom() < at(&mut o, "composer-box").top());
        assert!(toast.top() > px(400.0), "and still near the corner");
    }
}

#[gpui::test]
fn a_message_too_long_to_stand_above_leaves_it_at_the_composer(cx: &mut TestAppContext) {
    let long = [LONG; 12].join(" ");
    let mut o = general(cx, &[&long], (900.0, 600.0), "Copied");
    let (toast, composer) = (at(&mut o, "toast"), at(&mut o, "composer-box"));
    let gap = composer.top() - toast.bottom();
    assert!(gap >= px(8.0) && gap < px(16.0), "{toast:?} {composer:?}");
}

/// With "Ctrl+Z" too, which takes more room than "⌘Z".
#[gpui::test]
fn in_a_narrow_window_its_words_wrap_and_undo_stays(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = general(cx, &["hello"], (560.0, 400.0), WORDY);
        for over in [false, true] {
            if over {
                o.lay_sidebar_over();
            }
            let (toast, composer) = (at(&mut o, "toast"), at(&mut o, "composer-box"));
            let left = match over {
                true => at(&mut o, "section-Sidebar").right(),
                false => at(&mut o, "section-Rail").right(),
            };
            assert!(toast.left() >= left + px(16.0), "{toast:?}");
            assert_eq!(toast.right(), px(560.0 - AROUND - 16.0));
            assert!(toast.size.height > px(40.0), "more than a row: {toast:?}");
            assert!(toast.top() > px(0.0) && toast.bottom() < composer.top());
            let undo = at(&mut o, "toast-undo");
            assert!(toast.intersect(&undo) == undo, "{toast:?} {undo:?}");
        }
    });
}

/// The newest message may be the one you edit: its box stands where its words did.
#[gpui::test]
fn a_toast_keeps_clear_of_the_box_you_edit_in(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        for width in [1200.0, 560.0] {
            let mut o = general(cx, &["hello", "good morning"], (width, 800.0), "Copied");
            o.shell(|s, window, cx| {
                let list = s.list.as_mut().expect("messages");
                let newest = list.row(list.len() - 1).expect("the newest");
                s.start_edit(ComposeTarget::Channel, &newest, window, cx);
            });
            o.cx.run_until_parked();
            let (toast, edit) = (at(&mut o, "toast"), at(&mut o, "edit-box"));
            assert!(!toast.intersects(&edit), "{width}: {toast:?} {edit:?}");
            assert!(toast.top() > px(400.0), "and still near the corner");
            // Without it, back to its place.
            o.shell(|s, window, cx| s.cancel_edit(window, cx));
            o.cx.run_until_parked();
            assert!(at(&mut o, "toast").top() > toast.top(), "{width}");
        }
    });
}

/// It has as many of its words as there's room for, and a screen reader has all of them.
#[gpui::test]
fn a_very_long_one_never_reaches_over_the_composer(cx: &mut TestAppContext) {
    let long = [WORDY; 3].join(", ");
    with_both_names(cx, |cx| {
        let mut o = general(cx, &["hello"], (560.0, 400.0), long.clone());
        o.lay_sidebar_over();
        let (toast, composer) = (at(&mut o, "toast"), at(&mut o, "composer-box"));
        assert!(toast.bottom() < composer.top(), "{toast:?} {composer:?}");
        assert!(toast.top() > px(0.0), "{toast:?}");
        assert!(toast.size.height > px(80.0), "as much as fits: {toast:?}");
        for what in ["toast-words", "toast-undo"] {
            let inside = at(&mut o, what);
            assert!(toast.intersect(&inside) == inside, "{what}: {inside:?}");
        }
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.said().contains(&("Polite", &*long)));
    });
}

/// No room for both: the thread is where the chat was, with a composer of its own.
#[gpui::test]
fn a_thread_in_the_chats_place_is_kept_clear_too(cx: &mut TestAppContext) {
    let mut o = general(cx, &["hello"], (560.0, 600.0), "Copied");
    o.shell(|s, window, cx| {
        let root = s.list.as_mut().and_then(|list| list.row(0)).expect("hello");
        s.open_thread(&root, window, cx);
        assert!(s.thread_covers_the_chat());
    });
    o.cx.run_until_parked();
    let (toast, composer) = (at(&mut o, "toast"), at(&mut o, "thread-composer-box"));
    assert!(toast.bottom() < composer.top(), "{toast:?} {composer:?}");
    assert!(toast.bottom() > px(400.0));
    // With a page over it there's nothing to keep clear of.
    o.shell(|s, window, cx| {
        s.friends_shown = true;
        s.open_friends(window, cx);
        assert!(s.page_open());
    });
    o.cx.run_until_parked();
    assert_eq!(at(&mut o, "toast").bottom(), px(600.0 - AROUND - 16.0));
}

/// Settings are in the middle, over the composer too.
#[gpui::test]
fn over_settings_it_is_in_the_windows_corner(cx: &mut TestAppContext) {
    let mut o = general(cx, &["hello"], (1200.0, 800.0), "Copied");
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    o.cx.run_until_parked();
    let corner = at(&mut o, "toast").bottom_right();
    assert_eq!(corner, gpui::point(px(1200.0 - 16.0), px(800.0 - 16.0)));
}

#[gpui::test]
fn a_toast_is_said_politely_and_so_is_the_same_one_again(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![home], vec![]);
    let mut nodes = Vec::new();
    for _ in 0..2 {
        o.shell(|s, _, cx| s.show_toast("Copied", None, cx));
        let tree = a11y_tree::tree(o.cx);
        let toast = tree.labelled("Copied");
        assert_eq!(toast.live.as_deref(), Some("Polite"));
        nodes.push(toast.id.clone());
    }
    // The system tells of what comes, not of what stays as it was.
    assert_ne!(nodes[0], nodes[1]);
}
