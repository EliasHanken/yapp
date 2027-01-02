//! What a button opened, the same button closes, and it stays closed: walked over the places
//! in the app that open a menu, a list or a card from a button, with a press as a hand does
//! it. One in a page of its own is checked there, with [`problem_with`].

use gpui::{Modifiers, MouseButton, Pixels, Point, VisualTestContext, point, px};

use crate::a11y_tree;

/// Press at `at` and let go, with the window drawn in between, as it always is.
fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// The menus, lists and cards on screen, by name.
fn open_now(cx: &mut VisualTestContext) -> Vec<String> {
    let tree = a11y_tree::tree(cx);
    let floats = |role: &str| matches!(role, "Menu" | "ListBox" | "Dialog" | "AlertDialog");
    let mut names: Vec<_> = (tree.nodes.iter())
        .filter(|n| floats(&n.role))
        .map(|n| format!("{} {:?}", n.role, n.label.as_deref().unwrap_or_default()))
        .collect();
    names.sort();
    names
}

/// What's wrong with the button at `at`, if anything: pressed it opens something, pressed
/// again it closes that for good, and so on. Leaves it closed.
pub(crate) fn problem_with(cx: &mut VisualTestContext, at: Point<Pixels>) -> Option<String> {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    let before = open_now(cx);
    for round in 1..=2 {
        click(cx, at);
        let opened = open_now(cx);
        if opened == before {
            return Some(format!("press {round} opens nothing"));
        }
        click(cx, at);
        let left = open_now(cx);
        if left != before {
            return Some(format!("press {round} on it again leaves {left:?}"));
        }
    }
    // Pressed, and let go somewhere else: it closes, and the next press opens it.
    click(cx, at);
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    let away = point(px(3.0), px(3.0));
    cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let left = open_now(cx);
    if left != before {
        return Some(format!("a press let go elsewhere leaves {left:?}"));
    }
    // A press is known by its place, so not to the very point.
    let near = at + point(px(1.0), px(0.0));
    click(cx, near);
    if open_now(cx) == before {
        return Some("after a press let go elsewhere it opens nothing".into());
    }
    click(cx, near);
    None
}

/// The middle of what's drawn as `selector`.
pub(crate) fn middle_of(cx: &mut VisualTestContext, selector: &str) -> Point<Pixels> {
    // The map of what's drawn takes a name for as long as the program runs.
    let selector: &'static str = selector.to_owned().leak();
    let drawn = cx.debug_bounds(selector);
    drawn
        .unwrap_or_else(|| panic!("{selector} isn't drawn"))
        .center()
}

/// [`problem_with`] what's drawn as `selector`: there is none.
pub(crate) fn toggles(cx: &mut VisualTestContext, selector: &str) {
    let at = middle_of(cx, selector);
    assert_eq!(problem_with(cx, at), None, "{selector}");
}

/// Whoever closes something on a press outside it, or draws a menu without a `ContextMenu`,
/// has to keep the press that did for the button's click (`popover.rs`).
#[test]
fn what_closes_on_a_press_outside_keeps_that_press() {
    fn look_in(folder: &std::path::Path, wrong: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                look_in(&path, wrong);
                continue;
            }
            // The menu itself tells its owner.
            let name = path.to_string_lossy().replace('\\', "/");
            // One press on More puts the call's sounds away and shows More's own menu: the
            // sounds are opened from that, not from the button.
            // The actions have no button: a key and menus open them.
            let skipped = [
                "src/ui/menu.rs",
                "_tests.rs",
                "src/soundboard.rs",
                "src/composer_palette.rs",
            ];
            if !name.ends_with(".rs") || skipped.iter().any(|s| name.ends_with(s)) {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("readable");
            let code = text.split("\nmod tests {").next().unwrap_or_default();
            let closes = code.contains(".on_mouse_down_out(") || code.contains("MenuState::new(");
            let keeps = [
                "pressed_outside(",
                ".closed(may_click(press)",
                "PopoverToggle",
            ];
            if closes && !keeps.iter().any(|k| code.contains(k)) {
                wrong.push(name);
            }
        }
    }
    let mut wrong = Vec::new();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    look_in(&src, &mut wrong);
    assert!(
        wrong.is_empty(),
        "these close it without keeping the press: use ContextMenu, PopoverToggle or \
         ClosingPress: {wrong:#?}"
    );
}

pub(crate) mod places;
