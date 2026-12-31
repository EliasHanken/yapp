//! What's new over the shell: where you are once it's closed.

use gpui::{EntityId, Modifiers, MouseButton, TestAppContext, point, px, size};
use yapp_domain::Role;

use crate::a11y_tree;
use crate::paged::Paged as _;
use crate::settings::SettingsTab;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, open, workspace};

fn home(cx: &mut TestAppContext) -> Opened<'_> {
    open(
        cx,
        vec![workspace("Home", Role::Member, &["general"])],
        vec![],
    )
}

/// Settings, opened on About.
fn on_about(o: &mut Opened<'_>) -> EntityId {
    o.shell(|s, window, cx| {
        s.toggle_settings(window, cx);
        let panel = s.settings_panel().expect("Settings");
        panel.update(cx, |p, cx| p.select_tab(SettingsTab::About, cx));
        panel.entity_id()
    })
}

/// The Settings that are open, and their page.
fn settings(o: &mut Opened<'_>) -> Option<(EntityId, SettingsTab)> {
    o.shell(|s, _, cx| {
        let panel = s.settings_panel()?;
        Some((panel.entity_id(), panel.read(cx).frame().tab))
    })
}

fn sheet_is_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.modal_is(ModalKind::WhatsNew))
}

/// The name of what has the keys.
fn keys_on(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let on = tree.focus?;
    tree.nodes.into_iter().find(|n| n.key == on)?.label
}

fn click_beside_it(o: &mut Opened<'_>) {
    let corner = point(px(4.0), px(4.0));
    o.cx.simulate_mouse_down(corner, MouseButton::Left, Modifiers::default());
    o.cx.simulate_mouse_up(corner, MouseButton::Left, Modifiers::default());
    o.cx.run_until_parked();
}

/// A way to close the sheet: its name, and how it's done.
type Way = (&'static str, fn(&mut Opened<'_>));

#[gpui::test]
fn however_its_closed_settings_are_back_where_you_left_them(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let before = on_about(&mut o);
    let ways: [Way; 3] = [
        ("Escape", |o| o.cx.simulate_keystrokes("escape")),
        ("Got it", |o| {
            o.tab_to("Got it");
            o.press("enter");
        }),
        ("a click beside it", click_beside_it),
    ];
    o.tab_to("What's new");
    for (way, close) in ways {
        o.press("enter");
        assert!(sheet_is_open(&mut o), "before {way}: from the button");
        close(&mut o);
        let same = Some((before, SettingsTab::About));
        assert_eq!(settings(&mut o), same, "{way}");
        assert_eq!(keys_on(&mut o).as_deref(), Some("What's new"), "{way}");
    }
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()), "Escape leaves Settings");
}

#[gpui::test]
fn opened_with_the_mouse_the_keys_are_on_its_button_after(cx: &mut TestAppContext) {
    let mut o = home(cx);
    on_about(&mut o);
    let button = o.cx.debug_bounds("whats-new").expect("shown").center();
    o.cx.simulate_click(button, Modifiers::default());
    assert!(sheet_is_open(&mut o));
    o.cx.simulate_keystrokes("escape");
    assert_eq!(keys_on(&mut o).as_deref(), Some("What's new"));
}

#[gpui::test]
fn opened_from_elsewhere_it_leaves_you_in_the_app(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, window, cx| s.open_whats_new(window, cx));
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()));

    // ⌘K over it takes its place, over Settings.
    on_about(&mut o);
    o.tab_to("What's new");
    o.press("enter");
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    o.shell(|s, window, cx| s.close_modal(window, cx));
    assert!(!o.shell(|s, _, _| s.has_dialog()));
    assert!(o.shell(|s, _, _| s.settings_popup().is_some()));
}

#[gpui::test]
fn in_a_low_window_the_notes_scroll_and_the_button_stays(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, window, cx| s.open_whats_new(window, cx));
    for (wide, high) in [
        (1200.0, 800.0),
        (760.0, 560.0),
        (crate::NARROWEST_WINDOW, 400.0),
    ] {
        o.cx.simulate_resize(size(px(wide), px(high)));
        o.cx.run_until_parked();
        let at = |o: &mut Opened<'_>, name| o.cx.debug_bounds(name).expect(name);
        let (button, notes) = (
            at(&mut o, "whats-new-got-it"),
            at(&mut o, "whats-new-notes"),
        );
        assert!(button.bottom() < px(high), "{wide}x{high}: {button:?}");
        assert!(notes.bottom() <= button.top(), "{wide}x{high}: {notes:?}");
        assert!(notes.size.height > px(80.0), "{wide}x{high}: {notes:?}");
    }
    let button = o.cx.debug_bounds("whats-new-got-it").unwrap().center();
    o.cx.simulate_click(button, Modifiers::default());
    assert!(!sheet_is_open(&mut o));
}
