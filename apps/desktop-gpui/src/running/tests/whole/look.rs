//! The Look page in the window around it: what isn't saved outlives each way out, and what's
//! being changed is seen beside how it will look.

use gpui::{Bounds, Modifiers, Pixels, ScrollHandle, point};
use yapp_domain::ProfileColour;
use yapp_protocol::look::{IconDto, LookDto};

use super::*;
use crate::form::testing::run_jobs_until;
use crate::reach_tests::press;
use crate::running::look::is_saving;
use crate::ui::in_view::place_of_focused;

const CLOSE: &str = "Close (Esc)";

/// Two workspaces of yours, with the first's Look page open.
fn two(cx: &mut TestAppContext) -> Opened<'_> {
    let ours = ["Gamers", "Readers"].map(|name| workspace(name, Role::Owner, &["general"]));
    let mut o = open(cx, ours.to_vec(), Vec::new());
    o.shell(|s, _, cx| {
        for w in &s.workspaces {
            s.client.pretend_all_to_run(w.id, w.standing);
        }
        s.select_channel(s.workspaces[0].channels[0].id, cx);
    });
    open_look(&mut o, 0, LookDto::default());
    o
}

/// Open workspace `ws`'s Look page; the server says it looks like `look`.
fn open_look(o: &mut Opened<'_>, ws: usize, look: LookDto) {
    let run = o.shell(|s, window, cx| s.open_run(ws, RunPage::Look, window, cx));
    let page = run
        .expect("open")
        .read_with(o.cx, |p, _| p.setup.look.clone());
    page.expect("yours")
        .update(o.cx, |page, cx| page.pretend_looks(look, cx));
    o.cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, what: &'static str) {
    let at = cx.debug_bounds(what).expect("drawn").center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// Tab to what's called `name` and press it: a click would miss what isn't scrolled to.
fn choose(cx: &mut VisualTestContext, name: &str) {
    let reached = (0..80).any(|_| {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        let tree = a11y_tree::tree(cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.is_some_and(|n| n.label.as_deref() == Some(name))
    });
    assert!(reached, "Tab gets to {name}");
    press(cx, "enter");
    cx.run_until_parked();
}

/// What the save bar says, if it's there.
fn bar(cx: &mut VisualTestContext) -> Option<String> {
    cx.run_until_parked();
    let tree = a11y_tree::tree(cx);
    let bars = tree.with_role("Status").into_iter();
    let mut said = bars.filter_map(|n| n.label.clone());
    said.find(|says| says.starts_with("You changed") || says == "Saving…")
}

const COLOUR_CHANGED: Option<&str> = Some("You changed the colour.");

/// Change the colour and go away in `way`: it's there when you come back.
fn outlives(cx: &mut TestAppContext, way: impl FnOnce(&mut Opened<'_>)) {
    let mut o = two(cx);
    assert_eq!(bar(o.cx), None);
    choose(o.cx, "Rose");
    assert_eq!(bar(o.cx).as_deref(), COLOUR_CHANGED);
    way(&mut o);
    assert!(!o.shell(|s, _, _| s.run_panel().is_some()), "it closed");
    open_look(&mut o, 0, LookDto::default());
    assert_eq!(bar(o.cx).as_deref(), COLOUR_CHANGED);
}

#[gpui::test]
fn an_unsaved_look_outlives_the_close_button(cx: &mut TestAppContext) {
    outlives(cx, |o| {
        o.tab_to(CLOSE);
        o.press("enter");
    });
}

#[gpui::test]
fn an_unsaved_look_outlives_escape(cx: &mut TestAppContext) {
    outlives(cx, |o| o.cx.simulate_keystrokes("escape"));
}

#[gpui::test]
fn an_unsaved_look_outlives_a_click_outside(cx: &mut TestAppContext) {
    outlives(cx, |o| {
        o.cx.simulate_click(point(px(4.0), px(4.0)), Modifiers::none());
        o.cx.run_until_parked();
    });
}

#[gpui::test]
fn an_unsaved_look_outlives_the_switcher(cx: &mut TestAppContext) {
    outlives(cx, |o| {
        o.cx.simulate_keystrokes("cmd-k");
        o.cx.run_until_parked();
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
    });
}

#[gpui::test]
fn an_unsaved_look_is_its_own_workspaces(cx: &mut TestAppContext) {
    outlives(cx, |o| {
        // Straight over the open one, as a notice may lead there.
        open_look(o, 1, LookDto::default());
        assert_eq!(bar(o.cx), None, "nothing changed in that one");
        o.shell(|s, window, cx| s.close_modal(window, cx));
    });
}

#[gpui::test]
fn an_unsaved_look_is_there_when_its_page_opens_over_itself(cx: &mut TestAppContext) {
    let mut o = two(cx);
    choose(o.cx, "Rose");
    open_look(&mut o, 0, LookDto::default());
    assert_eq!(bar(o.cx).as_deref(), COLOUR_CHANGED);
}

#[gpui::test]
fn an_unsaved_look_and_name_wait_behind_another_page(cx: &mut TestAppContext) {
    let mut o = two(cx);
    choose(o.cx, "Rose");
    o.tab_to("Name");
    o.cx.simulate_input(" Club");
    let both = Some("You changed the colour and the name.".to_owned());
    assert_eq!(bar(o.cx), both);
    o.tab_to("People");
    o.press("enter");
    assert_eq!(bar(o.cx), None);
    o.tab_to("Look");
    o.press("enter");
    assert_eq!(bar(o.cx), both);

    o.cx.simulate_keystrokes("escape");
    open_look(&mut o, 0, LookDto::default());
    assert_eq!(bar(o.cx), both);
    click(o.cx, "look-undo");
    assert_eq!(bar(o.cx), None);
    o.cx.simulate_keystrokes("escape");
    open_look(&mut o, 0, LookDto::default());
    assert_eq!(bar(o.cx), None, "undone for good");
}

/// Someone else gave it an emoji meanwhile: that comes along, and your colour stays yours.
#[gpui::test]
fn an_unsaved_look_goes_on_from_what_others_changed_meanwhile(cx: &mut TestAppContext) {
    let mut o = two(cx);
    choose(o.cx, "Rose");
    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    let theirs = LookDto {
        colour: Some(ProfileColour::Teal),
        icon: IconDto::Emoji {
            emoji: "🦉".into()
        },
        ..LookDto::default()
    };
    open_look(&mut o, 0, theirs);
    assert_eq!(
        bar(o.cx).as_deref(),
        Some("You changed the colour. Mira changed the colour too. Saving uses yours.")
    );
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Image", "How Gamers will look: the emoji owl on rose"));
}

/// Saved and closed at once: what the save didn't get done is still unsaved.
#[gpui::test]
fn a_save_that_fails_after_closing_loses_nothing(cx: &mut TestAppContext) {
    let mut o = two(cx);
    choose(o.cx, "Rose");
    o.cx.simulate_keystrokes("cmd-s escape");
    o.cx.run_until_parked();
    let saving = |cx: &mut VisualTestContext| cx.update(|_, cx| is_saving(cx));
    assert!(saving(o.cx), "it's on its way");
    assert!(run_jobs_until(&o.rt, o.cx, |cx| !saving(cx)), "it ends");
    open_look(&mut o, 0, LookDto::default());
    assert_eq!(bar(o.cx).as_deref(), COLOUR_CHANGED);
}

/// Opened again before that save is done: this page hears how it went.
#[gpui::test]
fn a_page_opened_during_a_save_waits_for_it(cx: &mut TestAppContext) {
    let mut o = two(cx);
    choose(o.cx, "Rose");
    o.cx.simulate_keystrokes("cmd-s escape");
    o.cx.run_until_parked();
    open_look(&mut o, 0, LookDto::default());
    assert_eq!(bar(o.cx).as_deref(), Some("Saving…"));
    let failed = |cx: &mut VisualTestContext| bar(cx).as_deref() == COLOUR_CHANGED;
    assert!(run_jobs_until(&o.rt, o.cx, failed), "no server");
}

/// What you'd undo with Save is still said when you come back.
#[gpui::test]
fn what_others_changed_too_is_said_again(cx: &mut TestAppContext) {
    let mut o = two(cx);
    choose(o.cx, "Rose");
    let teal = LookDto {
        colour: Some(ProfileColour::Teal),
        ..LookDto::default()
    };
    let said =
        Some("You changed the colour. Mira changed the colour too. Saving uses yours.".to_owned());
    o.cx.simulate_keystrokes("escape");
    // Changed while it was closed, and then opened twice.
    for _ in 0..2 {
        open_look(&mut o, 0, teal.clone());
        assert_eq!(bar(o.cx), said);
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_new_connection_asks_again_how_it_looks(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Look);
    p.pretend_look();
    let look = p.view.read_with(p.cx, |p, _| p.setup.look.clone());
    let look = look.expect("the owner's");
    p.view.update(p.cx, |p, cx| p.connected(cx));
    assert_eq!(look.read_with(p.cx, |page, _| page.times_asked()), 1);
}

/// Without an answer it isn't left at why: whatever is heard of the workspace next asks
/// again, and so does a button.
#[gpui::test]
fn a_page_that_couldnt_be_told_asks_again(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Look);
    p.pretend_look();
    let look = p.view.read_with(p.cx, |p, _| p.setup.look.clone());
    let look = look.expect("the owner's");
    look.update(p.cx, |page, cx| page.pretend_unanswered(cx));
    let asked = |cx: &mut VisualTestContext| look.read_with(cx, |page, _| page.times_asked());
    choose(p.cx, "Try again");
    assert_eq!(asked(p.cx), 1);
    look.update(p.cx, |page, cx| {
        page.follow("Gamers", Standing::built_in(Role::Owner), cx)
    });
    assert_eq!(asked(p.cx), 2);
}

// ---- in sight ------------------------------------------------------------------------------

/// What's seen of the page under what's pinned on top of it.
fn seen(scroll: &ScrollHandle, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    let mut area = scroll.bounds();
    if let Some(pinned) = cx.debug_bounds("pinned") {
        area.size.height -= pinned.bottom() - area.top();
        area.origin.y = pinned.bottom();
    }
    area
}

fn the_look_page(cx: &mut TestAppContext, height: f32) -> (Page<'_>, ScrollHandle) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Look);
    p.pretend_look();
    p.cx.simulate_resize(size(px(1200.0), px(height)));
    p.cx.run_until_parked();
    let scroll = p.view.read_with(p.cx, |p, _| p.frame.scroll.clone());
    (p, scroll)
}

#[gpui::test]
fn how_it_will_look_stays_in_sight_as_you_scroll(cx: &mut TestAppContext) {
    for height in [832.0, 400.0] {
        let (p, scroll) = the_look_page(cx, height);
        assert!(
            p.cx.debug_bounds("pinned").is_none(),
            "the drawing is there"
        );
        for (to, pinned) in [(-400.0, true), (0.0, false)] {
            scroll.set_offset(point(px(0.0), px(to)));
            p.cx.update(|window, _| window.refresh());
            p.cx.run_until_parked();
            let drawn = p.cx.debug_bounds("pinned");
            assert_eq!(drawn.is_some(), pinned, "{height} at {to}");
            if let Some(drawn) = drawn {
                assert_eq!(drawn.top(), scroll.bounds().top());
            }
        }
    }
}

/// With the save bar there, each stop of Tab is seen whole, between that and the preview, also
/// when the keys come back to it.
#[gpui::test]
fn what_the_keys_come_to_is_in_sight(cx: &mut TestAppContext) {
    for height in [832.0, 400.0] {
        let (p, scroll) = the_look_page(cx, 832.0);
        choose(p.cx, "Rose");
        assert!(bar(p.cx).is_some());
        p.cx.simulate_resize(size(px(1200.0), px(height)));
        p.cx.run_until_parked();
        let (mut seen_whole, mut elsewhere) = (Vec::new(), Vec::new());
        for _ in 0..120 {
            p.cx.simulate_keystrokes("tab");
            p.cx.run_until_parked();
            let tree = a11y_tree::tree(p.cx);
            let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
            let name = on.and_then(|n| n.label.clone()).unwrap_or_default();
            let area = seen(&scroll, p.cx);
            let at = p.cx.update(|window, cx| place_of_focused(window, cx));
            let Some(at) = at.filter(|at| at.left() >= area.left()) else {
                elsewhere.push(name);
                continue;
            };
            assert!(
                at.top() >= area.top() && at.bottom() <= area.bottom(),
                "{name} at {height}: {at:?} in {area:?}"
            );
            seen_whole.push(name);
        }
        for name in ["Letters", "Shuffle", "Rose", "Name", "Use the made-up one"] {
            let times = seen_whole.iter().filter(|n| *n == name).count();
            assert!(times >= 2, "{name}: {seen_whole:?}");
            assert!(!elsewhere.iter().any(|n| n == name), "{name}");
        }
    }
}

/// From "Add a picture": Picture is chosen and its button has the keys, though the icon is an
/// emoji, and nothing counts as changed.
#[gpui::test]
fn a_page_opened_to_add_a_picture_is_ready_for_it(cx: &mut TestAppContext) {
    let owl = LookDto {
        icon: IconDto::Emoji {
            emoji: "🦉".into()
        },
        ..LookDto::default()
    };
    let mut o = two(cx);
    let adds = |o: &mut Opened<'_>, look: LookDto| {
        o.shell(|s, window, cx| {
            let run = s.open_run(0, RunPage::Look, window, cx).expect("open");
            run.update(cx, |run, cx| run.add_icon_picture(window, cx));
        });
        let run = o.shell(|s, _, _| s.run_panel()).expect("open");
        let page = run.read_with(o.cx, |p, _| p.setup.look.clone());
        (page.expect("yours")).update(o.cx, |page, cx| page.pretend_looks(look, cx));
        o.cx.run_until_parked();
    };
    let has_keys = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    };
    adds(&mut o, owl.clone());
    assert_eq!(has_keys(&mut o).as_deref(), Some("Choose a picture…"));
    assert_eq!(bar(o.cx), None, "nothing is changed");
    let tree = a11y_tree::tree(o.cx);
    let drawn = tree.with_role("Image").into_iter();
    let drawn: Vec<String> = drawn.filter_map(|n| n.label.clone()).collect();
    assert!(
        drawn.iter().any(|l| l.contains("the emoji owl")),
        "it still has its own: {drawn:?}"
    );

    // What wasn't saved the last time is what's shown first.
    choose(o.cx, "Rose");
    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    adds(&mut o, owl);
    assert_eq!(bar(o.cx).as_deref(), COLOUR_CHANGED);
    assert_ne!(has_keys(&mut o).as_deref(), Some("Choose a picture…"));
}
