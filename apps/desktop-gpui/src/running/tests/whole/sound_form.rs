//! Making a sound in the window around it: Escape closes what's on top, and what has the keys
//! is in sight, also in the smallest window.

use gpui::{Bounds, Pixels, px};
use yapp_protocol::look::LookDto;

use super::*;
use crate::ui::in_view::place_of_focused;

const LARGE: (f32, f32) = (1_200.0, 832.0);
const SMALL: (f32, f32) = (crate::NARROWEST_WINDOW, 400.0);

/// The page that runs your workspace, on `page`, in a window of `size`.
fn on_page(
    cx: &mut TestAppContext,
    page: RunPage,
    (wide, high): (f32, f32),
) -> (Opened<'_>, Entity<RunPanel>) {
    let mut o = shell(cx, Role::Owner);
    o.cx.simulate_resize(size(px(wide), px(high)));
    let run = o.shell(|s, window, cx| s.open_run(0, page, window, cx));
    (o, run.expect("yours"))
}

fn on_sounds(
    o: &mut Opened<'_>,
    run: &Entity<RunPanel>,
    act: impl FnOnce(&mut sounds::SoundsPage, &mut Context<sounds::SoundsPage>),
) {
    let sounds = run.read_with(o.cx, |run, _| run.setup.sounds.clone().expect("theirs"));
    sounds.update(o.cx, act);
    o.cx.run_until_parked();
}

fn picker_is_open(o: &mut Opened<'_>) -> bool {
    a11y_tree::tree(o.cx).has("Dialog", "Emoji")
}

fn focused(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    on.and_then(|n| n.label.clone())
}

fn asks(o: &mut Opened<'_>) -> bool {
    !a11y_tree::tree(o.cx).with_role("AlertDialog").is_empty()
}

#[gpui::test]
fn escape_closes_the_emoji_picker_and_nothing_else(cx: &mut TestAppContext) {
    for (at, adding) in [(LARGE, true), (SMALL, true), (LARGE, false), (SMALL, false)] {
        let (mut o, run) = on_page(cx, RunPage::Sounds, at);
        on_sounds(&mut o, &run, |page, cx| {
            sounds::tests::fill_in(page, adding, cx);
            if !adding {
                sounds::tests::change_first(page, cx);
            }
        });
        // With the keys in its search, and in the emoji under it.
        for keys in ["escape", "down escape"] {
            o.tab_to("Pick an emoji");
            o.press("enter");
            o.cx.run_until_parked();
            assert!(picker_is_open(&mut o), "{at:?} {adding}");
            o.cx.simulate_keystrokes(keys);
            o.cx.run_until_parked();
            assert!(!picker_is_open(&mut o), "{at:?} {adding} {keys}");
            assert!(!asks(&mut o), "{at:?} {adding} {keys}");
            assert_eq!(focused(&mut o).as_deref(), Some("Pick an emoji"));
            assert!(run.read_with(o.cx, |run, cx| run.inner_page(cx).is_some()));
            assert!(o.shell(|s, _, _| s.run_panel().is_some()));
        }
        // Then it's the page's again.
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
        assert_eq!(asks(&mut o), adding, "{at:?}");
    }
}

/// What asks about the form isn't asked behind the picker.
#[gpui::test]
fn the_picker_goes_when_leaving_is_asked_about(cx: &mut TestAppContext) {
    let (mut o, run) = on_page(cx, RunPage::Sounds, SMALL);
    on_sounds(&mut o, &run, |page, cx| {
        sounds::tests::fill_in(page, true, cx)
    });
    o.tab_to("Pick an emoji");
    o.press("enter");
    o.cx.run_until_parked();
    o.cx.simulate_keystrokes("cmd-,");
    o.cx.run_until_parked();
    assert!(asks(&mut o) && !picker_is_open(&mut o));
    o.cx.simulate_keystrokes("enter");
    o.cx.run_until_parked();
    assert!(!asks(&mut o));
    assert_eq!(focused(&mut o).as_deref(), Some("Pick an emoji"));
}

#[gpui::test]
fn escape_closes_a_workspaces_emoji_picker_only(cx: &mut TestAppContext) {
    let (mut o, run) = on_page(cx, RunPage::Look, LARGE);
    let look = run.read_with(o.cx, |run, _| run.setup.look.clone().expect("theirs"));
    look.update(o.cx, |page, cx| page.pretend_looks(LookDto::default(), cx));
    o.cx.run_until_parked();
    o.tab_to("Emoji");
    o.press("enter");
    o.cx.run_until_parked();
    o.tab_to("Pick an emoji…");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(picker_is_open(&mut o));
    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    assert!(!picker_is_open(&mut o));
    assert!(o.shell(|s, _, _| s.run_panel().is_some()));
    assert_eq!(focused(&mut o).as_deref(), Some("Pick an emoji…"));
}

#[gpui::test]
fn what_has_the_keys_is_in_sight(cx: &mut TestAppContext) {
    for at in [LARGE, SMALL] {
        let (mut o, run) = on_page(cx, RunPage::Sounds, at);
        on_sounds(&mut o, &run, |page, cx| {
            sounds::tests::fill_in(page, false, cx);
            page.add(cx);
        });
        assert_eq!(focused(&mut o).as_deref(), Some("Choose a file…"));
        let area =
            |o: &mut Opened<'_>| run.read_with(o.cx, |run, _| run.frame.inner.scroll.bounds());
        let seen = |area: Bounds<Pixels>, it: Bounds<Pixels>| {
            it.top() >= area.top() && it.bottom() <= area.bottom()
        };
        on_sounds(&mut o, &run, |page, cx| {
            sounds::tests::file_comes(page, 9_000, cx)
        });
        assert_eq!(focused(&mut o).as_deref(), Some("Another file…"));
        let (page, button) = (area(&mut o), o.cx.debug_bounds("sound-choose"));
        assert!(seen(page, button.expect("drawn")), "{at:?}: after choosing");

        for back in [false, true] {
            let mut passed = Vec::new();
            for _ in 0..60 {
                o.cx.simulate_keystrokes(if back { "shift-tab" } else { "tab" });
                o.cx.run_until_parked();
                let on = focused(&mut o).unwrap_or_default();
                let place = o.cx.update(|window, cx| place_of_focused(window, cx));
                let page = area(&mut o);
                // The list beside it and the header say nothing of where they are.
                if let Some(place) = place.filter(|place| place.left() >= page.left()) {
                    assert!(seen(page, place), "{at:?} {on}: {place:?} in {page:?}");
                    passed.push(on);
                }
            }
            for stop in [
                "Starts at",
                "Length",
                "Hear it",
                "Another file…",
                "Name",
                "Pick an emoji",
                "I made this, or I'm allowed to share it here",
                "Cancel",
                "Add sound",
            ] {
                assert!(passed.iter().any(|on| on == stop), "{stop}: {passed:?}");
            }
        }
    }
}

/// The sounds that are there, too: thirty are more than any window shows.
#[gpui::test]
fn the_list_follows_the_keys(cx: &mut TestAppContext) {
    let (mut o, run) = on_page(cx, RunPage::Sounds, SMALL);
    on_sounds(&mut o, &run, |page, cx| {
        sounds::tests::fill_in(page, false, cx)
    });
    o.tab_to("Delete Gong");
    o.cx.run_until_parked();
    let place = o.cx.update(|window, cx| place_of_focused(window, cx));
    let page = run.read_with(o.cx, |run, _| run.frame.scroll.bounds());
    let place = place.expect("in a part of the page");
    assert!(place.top() >= page.top() && place.bottom() <= page.bottom());
}
