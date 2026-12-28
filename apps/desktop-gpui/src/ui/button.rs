//! A button with words. One look per job:
//! - [`primary_button`]: the one main action of a dialog or page (Save, Create).
//! - [`secondary_button`]: an action beside it (Cancel, Close); framed by a hairline.
//! - [`ghost_button`]: a quiet action in a row or a panel, with no frame until hovered.
//! - [`danger_button`]: what can't be undone (Delete, Ban, Sign out), after a confirm.
//! - [`ink_button`]: the one main action on a card (Message on a profile card): filled
//!   with the text colour, so it's dark on a light theme and light on a dark one.
//!
//! Each returns the button for the caller to add `.on_click`.

use gpui::{
    Div, ElementId, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::reachable;

/// Which of the four looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
    Ink,
}

/// The place of a [`ghost_button`] that says `label`, before it's known whether it comes: as
/// large, and nothing to anyone.
pub fn ghost_place(label: impl Into<SharedString>, t: &Theme) -> Div {
    sized(div(), t).invisible().child(label.into())
}

/// As large as a button is around its words.
fn sized<D: Styled>(d: D, t: &Theme) -> D {
    d.px(Theme::space(3))
        .py(px(6.0))
        .border_1()
        .text_size(px(t.size.body))
        .font_weight(FontWeight::MEDIUM)
}

/// The main action. A disabled one is dimmed; its handler should ignore clicks while
/// busy.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Primary, t).when(!enabled, |d| d.opacity(0.6).cursor_default())
}

/// `button` can't be used for now, and `why` is read after its name: dimmed, in its place. The
/// keys still get to it. Its press is the owner's to ignore, as with
/// [`IconButton::not_yet`](super::icon_button::IconButton::not_yet).
pub fn not_yet(button: Stateful<Div>, why: &'static str) -> Stateful<Div> {
    button
        .aria_description(why)
        .opacity(0.5)
        .cursor_default()
        // GPUI has no disabled state, AccessKit's says it.
        .a11y_synthetic_children(|b| b.parent_node().set_disabled())
}

/// An action beside the main one (Cancel, Close).
pub fn secondary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Secondary, t)
}

/// A quiet action with no frame until hovered.
pub fn ghost_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Ghost, t)
}

/// What can't be undone, in the danger colour.
pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Danger, t)
}

/// The main action on a card, in ink: the text colour as its fill.
pub fn ink_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    button(id, label, Kind::Ink, t)
}

fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: Kind,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    let (fill, words, frame) = match kind {
        Kind::Primary => (Some(c.accent_strong), c.on_strong, c.accent_strong),
        Kind::Danger => (Some(c.danger_strong), c.on_strong, c.danger_strong),
        Kind::Ink => (Some(c.text), c.bg, c.text),
        Kind::Secondary => (None, c.text, c.line),
        Kind::Ghost => (None, c.soft, gpui::transparent_black()),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .map(reachable)
        .flex()
        .justify_center()
        .map(|d| sized(d, t))
        .rounded(px(t.radius.sm))
        .border_color(frame)
        .when_some(fill, |d, fill| d.bg(fill))
        .text_color(words)
        .cursor_pointer()
        .map(|d| match fill {
            // A filled button darkens a touch; a frame or nothing fills in.
            Some(_) => d.hover(|s| s.opacity(0.9)),
            None => d.hover(|s| s.bg(c.hover).text_color(c.text)),
        })
        .focus_visible(|s| s.border_color(c.focus_ring))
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
                .child(ink_button("message", "Message", &t))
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
            ["Save", "Cancel", "Show more", "Ban", "Message"].map(|n| Some(n.to_owned()))
        );
    }
}
