//! A button with words. One look per job:
//! - [`primary_button`]: the one main action of a dialog, page or card (Save, Create,
//!   Message): white on a dark theme, black on a light one.
//!   [`answering_button`] is the same for one that can say what's still missing.
//! - [`secondary_button`]: an action beside it (Cancel, Close), on a quiet fill.
//! - [`ghost_button`]: a quiet action in a row or a panel, with no frame until hovered.
//! - [`danger_button`]: what can't be undone (Delete, Ban, Sign out), after a confirm.
//!
//! Each returns the button for the caller to add `.on_click`.

use gpui::{
    Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, div,
    prelude::FluentBuilder as _, px,
};

use crate::segmented::LOW_CORNER;
use crate::theme::Theme;
use crate::ui::focus::{reachable, ring_around, says_disabled};
use crate::ui::press::{Fill, ROUND, face, pointed_fill};

/// Which of the looks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Primary,
    /// Primary, lower and less round, as what's in a message field.
    Low,
    Secondary,
    /// A secondary one over something else.
    Over {
        fill: Hsla,
        round: f32,
    },
    Ghost,
    Danger,
}

/// The place of a [`ghost_button`] that says `label`, before it's known whether it comes: as
/// large, and nothing to anyone.
pub fn ghost_place(label: impl Into<SharedString>, t: &Theme) -> Div {
    sized(div(), t).invisible().child(label.into())
}

/// As large as a button is around its words.
fn sized<D: Styled>(d: D, t: &Theme) -> D {
    d.px(px(14.0))
        .py(px(5.0))
        .border_1()
        .text_size(px(t.size.body))
        .font_weight(FontWeight::MEDIUM)
}

/// The main action. A disabled one is dimmed and says so; its handler should ignore clicks while
/// busy.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    button_that(enabled, id, label, Kind::Primary, t).when(!enabled, off)
}

/// The main action where a press that comes too early still gets an answer, such as what's
/// missing. Until it's `ready` it looks like a disabled one but isn't: whoever uses a screen
/// reader can press it and hear why. Only while `busy` is it disabled.
pub fn answering_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    ready: bool,
    busy: bool,
    t: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    primary_button(id, label, !busy, t)
        // For tests; a caller's own takes its place.
        .debug_selector(move || selector.to_string())
        .when(!ready && !busy, dimmed)
}

/// A button that does nothing for now: dimmed, and a screen reader says that it can't be used.
fn off(button: Stateful<Div>) -> Stateful<Div> {
    dimmed(says_disabled(button))
}

/// How a button looks that does nothing now, or not yet what it says.
fn dimmed(button: Stateful<Div>) -> Stateful<Div> {
    button.opacity(0.6).cursor_default()
}

/// `button` can't be used for now, and `why` is read after its name: dimmed, in its place. The
/// keys still get to it. Its press is the owner's to ignore, as with
/// [`IconButton::not_yet`](super::icon_button::IconButton::not_yet). Made with
/// [`secondary_button_if`] or its like, it doesn't give either.
pub fn not_yet(button: Stateful<Div>, why: &'static str) -> Stateful<Div> {
    says_disabled(button)
        .aria_description(why)
        .opacity(0.5)
        .cursor_default()
}

/// An action beside the main one (Cancel, Close).
pub fn secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Secondary, t)
}

/// [`secondary_button`] that does nothing for now unless `enabled`: dimmed, it says so, and it
/// doesn't give. One whose press says what's missing isn't for this: see [`answering_button`].
pub fn secondary_button_if(
    enabled: bool,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button_that(enabled, id, label, Kind::Secondary, t).when(!enabled, off)
}

/// A quiet action with no frame until hovered.
pub fn ghost_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Ghost, t)
}

/// [`ghost_button`], as [`secondary_button_if`].
pub fn ghost_button_if(
    enabled: bool,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button_that(enabled, id, label, Kind::Ghost, t).when(!enabled, off)
}

/// What can't be undone, in the danger colour.
pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Danger, t)
}

/// [`danger_button`], as [`secondary_button_if`].
pub fn danger_button_if(
    enabled: bool,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button_that(enabled, id, label, Kind::Danger, t).when(!enabled, off)
}

/// [`danger_button`] where a press that comes too early still gets an answer, as with
/// [`answering_button`].
pub fn answering_danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    ready: bool,
    busy: bool,
    t: &Theme,
) -> Stateful<Div> {
    danger_button_if(!busy, id, label, t).when(!ready && !busy, dimmed)
}

/// The one action of something in the chat that belongs to the message field, such as a yes to an
/// agent's plan: as low and as round as the buttons there.
pub(crate) fn low_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Low, t)
}

/// An action that lies over what it's about (New lines), so it's filled with `fill`. `round` is
/// its corner.
pub(crate) fn button_over(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    fill: Hsla,
    round: f32,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Over { fill, round }, t)
}

fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Kind,
    t: &Theme,
) -> Stateful<Div> {
    button_that(true, id, label, kind, t)
}

/// A button that gives as it's pressed, or doesn't.
fn button_that(
    gives: bool,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Kind,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    let (color, words, line) = match kind {
        Kind::Primary | Kind::Low => (Some(c.act), c.on_act, None),
        Kind::Danger => (Some(c.danger_strong), c.on_danger, None),
        Kind::Secondary => (Some(c.fill), c.text, None),
        Kind::Over { fill, .. } => (Some(fill), c.text, Some(c.line)),
        Kind::Ghost => (None, c.soft, None),
    };
    let round = match kind {
        Kind::Over { round, .. } => round,
        Kind::Low => LOW_CORNER,
        _ => ROUND,
    };
    // A filled button pales a touch when it's pointed at; a frame or nothing fills in.
    let strong = matches!(kind, Kind::Primary | Kind::Low | Kind::Danger);
    let pointed_at = match strong {
        true => color,
        false => Some(pointed_fill(color, t)),
    };
    let face = face(Fill { color, line }, round)
        .pointed_at(Fill {
            color: pointed_at,
            line,
        })
        .gives(gives);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .map(reachable)
        .flex()
        .justify_center()
        .map(|d| sized(d, t))
        .when(matches!(kind, Kind::Low), |d| d.px(px(12.0)).py(px(2.0)))
        .rounded(px(round))
        // Its place alone, for the keyboard's ring: the rest is the face's.
        .border_color(gpui::transparent_black())
        .text_color(words)
        .cursor_pointer()
        .map(|d| match strong {
            true => d
                .hover(|s| s.opacity(0.88))
                .focus_visible(|s| s.shadow(ring_around(&c))),
            false => d
                .hover(|s| s.text_color(c.text))
                .focus_visible(|s| s.border_color(c.focus_ring)),
        })
        .map(|d| face.of(d))
        .child(label)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;

    struct Buttons;

    impl Render for Buttons {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            div()
                .child(primary_button("save", "Save", true, &t))
                .child(secondary_button("cancel", "Cancel", &t))
                .child(ghost_button("more", "Show more", &t))
                .child(danger_button("ban", "Ban", &t))
        }
    }

    struct Saving(bool);

    impl Render for Saving {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            primary_button("save", "Save", !self.0, &Theme::load(false))
        }
    }

    #[gpui::test]
    fn a_main_action_that_waits_says_so(cx: &mut TestAppContext) {
        for waits in [true, false] {
            let (_, cx) = cx.add_window_view(|_, _| Saving(waits));
            assert_eq!(a11y_tree::tree(cx).one("Button").disabled, waits);
        }
    }

    struct Asking {
        ready: bool,
        busy: bool,
    }

    impl Render for Asking {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            answering_button("send", "Send", self.ready, self.busy, &Theme::load(false))
                .on_click(|_, _, _| {})
        }
    }

    #[gpui::test]
    fn one_that_answers_is_disabled_only_while_its_busy(cx: &mut TestAppContext) {
        for (ready, busy) in [(true, false), (false, false), (true, true), (false, true)] {
            let (_, cx) = cx.add_window_view(|_, _| Asking { ready, busy });
            let tree = a11y_tree::tree(cx);
            assert_eq!(tree.one("Button").disabled, busy, "ready: {ready}");
        }
    }

    struct OnlyIf(bool);

    impl Render for OnlyIf {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            div()
                .child(secondary_button_if(self.0, "code", "New code", &t))
                .child(ghost_button_if(self.0, "done", "Done", &t))
                .child(danger_button_if(self.0, "off", "Turn off", &t))
        }
    }

    #[gpui::test]
    fn whatever_look_has_one_that_does_nothing_for_now_says_so(cx: &mut TestAppContext) {
        for enabled in [true, false] {
            let (_, cx) = cx.add_window_view(|_, _| OnlyIf(enabled));
            let tree = a11y_tree::tree(cx);
            for name in ["New code", "Done", "Turn off"] {
                assert_eq!(tree.labelled(name).disabled, !enabled, "{name}");
            }
        }
    }

    struct Deleting {
        ready: bool,
        busy: bool,
    }

    impl Render for Deleting {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            answering_danger_button("delete", "Delete", self.ready, self.busy, &t)
        }
    }

    #[gpui::test]
    fn a_dangerous_one_that_answers_is_disabled_only_while_its_busy(cx: &mut TestAppContext) {
        for (ready, busy) in [(true, false), (false, false), (true, true), (false, true)] {
            let (_, cx) = cx.add_window_view(|_, _| Deleting { ready, busy });
            let tree = a11y_tree::tree(cx);
            assert_eq!(tree.one("Button").disabled, busy, "ready: {ready}");
        }
    }

    #[gpui::test]
    fn every_look_is_a_button_named_by_its_words(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Buttons);
        let tree = a11y_tree::tree(cx);
        let names: Vec<_> = tree
            .with_role("Button")
            .iter()
            .map(|b| b.label.clone())
            .collect();
        assert_eq!(
            names,
            ["Save", "Cancel", "Show more", "Ban"].map(|n| Some(n.to_owned()))
        );
    }
}
