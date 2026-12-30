//! A slider on a page or in a dialog, in the look of a menu's ([`crate::ui::menu`]): Tab
//! goes to it, ← → (and ↑ ↓) move it a step, Home and End take it to its ends.

use std::rc::Rc;

use gpui::{
    AccessibleAction, App, InteractiveElement as _, KeyDownEvent, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::menu::Scale;
use super::menu::slider::{Move, track};
use crate::theme::Theme;

/// What it goes over: `scale`'s steps, counted from `least`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Range {
    pub least: u8,
    pub scale: Scale,
}

impl Range {
    /// From `least` to `most`, with `usual` marked.
    pub(crate) const fn new(least: u8, most: u8, step: u8, usual: u8) -> Self {
        Range {
            least,
            scale: Scale {
                most: most - least,
                step,
                usual: usual - least,
            },
        }
    }
}

/// The slider named `label`, at `at`; `set` hears where it's moved to.
pub(crate) fn slider(
    id: &'static str,
    label: &'static str,
    range: Range,
    at: u8,
    set: impl Fn(u8, &mut Window, &mut App) + 'static,
    t: &Theme,
) -> Stateful<gpui::Div> {
    let c = t.colors;
    let Range { least, scale } = range;
    let along = at.saturating_sub(least);
    let to =
        Rc::new(move |along: u8, window: &mut Window, cx: &mut App| set(least + along, window, cx));
    let step = |by: Move| {
        let to = to.clone();
        move |window: &mut Window, cx: &mut App| to(scale.moved(along, by), window, cx)
    };
    let (more, less) = (step(Move::More), step(Move::Less));
    let keyed = to.clone();
    div()
        .id(id)
        .role(Role::Slider)
        .aria_label(label)
        .aria_value(SharedString::from(format!("{at} %")))
        .aria_numeric_value(f64::from(at))
        .aria_numeric_value_step(f64::from(scale.step))
        .aria_min_numeric_value(f64::from(least))
        .aria_max_numeric_value(f64::from(least + scale.most))
        .on_a11y_action(AccessibleAction::Increment, move |_, window, cx| {
            more(window, cx)
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, window, cx| {
            less(window, cx)
        })
        .focusable()
        .tab_stop(true)
        .on_key_down(move |key: &KeyDownEvent, window, cx| {
            if key.keystroke.modifiers.modified() {
                return;
            }
            let by = match key.keystroke.key.as_str() {
                "left" | "down" => Move::Less,
                "right" | "up" => Move::More,
                "home" => Move::Least,
                "end" => Move::Most,
                _ => return,
            };
            cx.stop_propagation();
            keyed(scale.moved(along, by), window, cx);
        })
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(track(scale, along, id.into(), to, t))
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Modifiers, MouseButton, Render, TestAppContext, point};

    use super::*;
    use crate::a11y_tree;

    struct Strength(u8);

    impl Render for Strength {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let set = cx.listener(|this, at: &u8, _, cx| {
                this.0 = *at;
                cx.notify();
            });
            let range = Range::new(15, 100, 5, 50);
            let t = Theme::load(true);
            let set = move |at, window: &mut Window, cx: &mut App| set(&at, window, cx);
            div()
                .size_full()
                .child(slider("strength", "Strength", range, self.0, set, &t))
        }
    }

    #[gpui::test]
    fn the_keys_and_the_pointer_move_it_between_its_ends(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Strength(50));
        cx.update(|window, cx| window.focus_next(cx));
        for (key, at) in [("right", 55), ("down", 50), ("end", 100), ("up", 100)] {
            cx.simulate_keystrokes(key);
            assert_eq!(view.read_with(cx, |v, _| v.0), at, "{key}");
        }
        cx.simulate_keystrokes("home left");
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.one("Slider").value.as_deref(), Some("15 %"));

        let line = cx.debug_bounds("strength-line").expect("drawn");
        let far = point(line.right() + px(50.0), line.center().y);
        cx.simulate_mouse_down(line.center(), MouseButton::Left, Modifiers::none());
        assert!((55..=60).contains(&view.read_with(cx, |v, _| v.0)));
        cx.simulate_mouse_move(far, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(far, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(far, MouseButton::Left, Modifiers::none());
        assert_eq!(view.read_with(cx, |v, _| v.0), 100);
    }
}
