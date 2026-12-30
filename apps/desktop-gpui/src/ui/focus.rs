//! Controls the keyboard can reach (#177).
//!
//! In GPUI `.tab_stop(true)` alone makes nothing a tab stop: only an element with a focus
//! handle (`.focusable()`, `track_focus` or a `tab_index`) is one. But a focusable element
//! also takes focus when it's clicked, which would pull focus out of the composer or a
//! dialog's field on every click of a button. [`reachable`] gives a control both halves:
//! Tab reaches it and Enter or Space presses it, while a click leaves focus where it was.

use gpui::{
    BoxShadow, Div, InteractiveElement as _, MouseButton, Stateful,
    StatefulInteractiveElement as _, accesskit, point, px,
};

use crate::theme::ThemeColors;

/// Make `control` a tab stop that Enter and Space press once it has focus, and that a
/// click presses without moving focus (unless nothing in the window had focus, when the
/// control takes it). Use it instead of `.tab_stop(true)` on anything a user can press.
pub fn reachable(control: Stateful<Div>) -> Stateful<Div> {
    keeps_focus(control.focusable().tab_stop(true))
}

/// A click on `el`, or on something in it that takes no focus itself, leaves focus where it
/// was (unless nothing in the window had it).
pub fn keeps_focus(el: Stateful<Div>) -> Stateful<Div> {
    el.on_mouse_down(MouseButton::Left, |_, window, cx| {
        // GPUI moves focus on mouse down unless the default is prevented. This runs
        // before that, for this element and every focusable one around it.
        if window.focused(cx).is_some() {
            window.prevent_default();
        }
    })
}

/// A screen reader says that `control` can't be used now. How it looks, and whether the keys
/// reach it, stay the caller's. It takes the place of the control's other
/// `a11y_synthetic_children`.
pub fn says_disabled(control: Stateful<Div>) -> Stateful<Div> {
    control.a11y_synthetic_children(|b| set_disabled(b.parent_node()))
}

/// Marks `node` as one that can't be used now: GPUI has no disabled state for an element, but
/// AccessKit has.
pub(crate) fn set_disabled(node: &mut accesskit::Node) {
    node.set_disabled();
    // For tests, as GPUI's dump of the tree leaves it out.
    #[cfg(any(test, feature = "drawing-bench"))]
    if node.is_disabled() {
        node.set_role_description(crate::a11y_tree::DISABLED);
    }
}

/// How far out [`ring_around`] goes.
pub(crate) const RING_AROUND: f32 = 4.0;

/// The keyboard's ring for a filled control, on whose edge it couldn't be seen: 2 px wide,
/// around it with a gap of 2 px. Shadows without blur, one over the other and under the
/// control itself, so nothing moves when it comes.
pub(crate) fn ring_around(c: &ThemeColors) -> Vec<BoxShadow> {
    let around = |color, spread| BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(spread),
        inset: false,
    };
    vec![around(c.focus_ring, RING_AROUND), around(c.panel, 2.0)]
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{
        AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
        IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ParentElement as _, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, VisualTestContext, Window,
        div, px,
    };

    use crate::form::trap_focus;
    use crate::icons::Icon;
    use crate::text_input::TextInput;
    use crate::theme::Theme;
    use crate::ui::{button, icon_button::icon_button, row::Row};

    /// A dialog with a field and one of each shared control, every one counting presses.
    struct Dialog {
        scope: FocusHandle,
        name: Entity<TextInput>,
        presses: Rc<Cell<usize>>,
    }

    impl Render for Dialog {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let count = |presses: &Rc<Cell<usize>>| {
                let presses = presses.clone();
                move |_: &gpui::ClickEvent, _: &mut Window, _: &mut gpui::App| {
                    presses.set(presses.get() + 1)
                }
            };
            let p = &self.presses;
            trap_focus(div().id("dialog"), &self.scope)
                .w(px(400.))
                .child(self.name.clone())
                .child(
                    button::primary_button("save", "Save", true, &t)
                        .debug_selector(|| "save".into())
                        .on_click(count(p)),
                )
                .child(button::secondary_button("cancel", "Cancel", &t).on_click(count(p)))
                .child(icon_button("close", Icon::Close, "Close", &t).on_click(count(p)))
                .child(Row::new("general", "general").build(&t).on_click(count(p)))
                .child(
                    crate::form::link("forgot", "Forgot it?", t.colors.accent_text, &t)
                        .on_click(count(p)),
                )
        }
    }

    /// The shared controls in [`Dialog`], after its field.
    const CONTROLS: usize = 5;

    fn open(cx: &mut TestAppContext) -> (Entity<Dialog>, &mut VisualTestContext) {
        cx.update(crate::keys::bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let colors = crate::shell::input_colors(&Theme::load(true));
            Dialog {
                scope: cx.focus_handle(),
                name: cx.new(|cx| TextInput::new("Name", colors, cx)),
                presses: Rc::default(),
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let name = view.read(cx).name.focus_handle(cx);
            window.focus(&name, cx);
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn name_focused(view: &Entity<Dialog>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| view.read(cx).name.focus_handle(cx).is_focused(window))
    }

    #[gpui::test]
    fn tab_walks_every_shared_control_and_wraps_to_the_field(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let mut seen = Vec::new();
        for _ in 0..CONTROLS {
            cx.simulate_keystrokes("tab");
            let (focused, in_dialog) = cx.update(|window, cx| {
                let scope = view.read(cx).scope.clone();
                (window.focused(cx), scope.contains_focused(window, cx))
            });
            assert!(!name_focused(&view, cx), "Tab left the field");
            assert!(in_dialog, "and stayed inside the dialog");
            let focused = focused.expect("a control has focus");
            assert!(!seen.contains(&focused), "each Tab reaches a new control");
            seen.push(focused);
        }
        cx.simulate_keystrokes("tab");
        assert!(
            name_focused(&view, cx),
            "after the last control, Tab wraps to the field"
        );
    }

    /// A key going down and coming up again: GPUI presses a control on the key up.
    fn press(cx: &mut VisualTestContext, key: &'static str) {
        let keystroke = Keystroke::parse(key).expect("a key");
        cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(KeyUpEvent { keystroke });
    }

    #[gpui::test]
    fn enter_and_space_press_the_focused_control(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        cx.simulate_keystrokes("tab");
        press(cx, "enter");
        press(cx, "space");
        assert_eq!(view.read_with(cx, |d, _| d.presses.get()), 2);
    }

    #[gpui::test]
    fn a_click_presses_a_control_and_leaves_focus_in_the_field(cx: &mut TestAppContext) {
        let (view, cx) = open(cx);
        let save = cx.debug_bounds("save").expect("Save was drawn");
        cx.simulate_click(save.center(), Modifiers::none());
        assert_eq!(view.read_with(cx, |d, _| d.presses.get()), 1);
        assert!(
            name_focused(&view, cx),
            "the click didn't move focus to the button or the dialog"
        );
    }

    /// `.tab_stop(true)` on an element, with no `.focusable()` just before it: the
    /// mistake #118 and #177 fixed, as `file:line`.
    fn bare_tab_stops(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("a source folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                bare_tab_stops(&path, found);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("a source file");
            let lines: Vec<&str> = source.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let before = i.checked_sub(1).map(|j| lines[j].trim());
                if line.trim() == ".tab_stop(true)" && before != Some(".focusable()") {
                    found.push(format!("{}:{}", path.display(), i + 1));
                }
            }
        }
    }

    #[test]
    fn no_control_is_a_tab_stop_without_a_focus_handle() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        bare_tab_stops(&src, &mut found);
        assert!(
            found.is_empty(),
            "use `.map(reachable)` instead of `.tab_stop(true)` alone: {found:#?}"
        );
    }
}
