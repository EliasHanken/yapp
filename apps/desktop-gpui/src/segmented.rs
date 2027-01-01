//! A segmented control: a few choices side by side in one rounded strip, the chosen one
//! filled as the main action is, which glides from one to the next. For assistive technology, a
//! radio group of radio buttons. The owner adds each [`segment`] with its own click handler.

use gpui::{
    AnyElement, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use crate::paged::find::Findable as _;
use crate::theme::Theme;
use crate::ui::focus::ring_around;
use crate::ui::gliding::{Look, here, pill, words};
use crate::ui::press::ROUND;
use crate::ui::tooltip::Tooltip;

/// The strip, named `name` for assistive technology. Add the segments as children.
pub fn segmented(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex()
        .p(px(2.0))
        .gap(px(2.0))
        .rounded_full()
        .bg(t.colors.fill)
        .child(pill(Look::new(t.colors.act, ROUND)))
}

/// One choice in the strip, as wide as its share of it.
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    choice(id, label.clone(), chosen, t)
        .flex_1()
        .min_w_0()
        .flex()
        .justify_center()
        .py(px(5.0))
        .px(Theme::space(3))
        .child(words(label, chosen, ink(t)))
}

/// One choice shown by its `shape`, only as wide as that is, and what choosing it does
/// (`hint`) on hover; the chosen one says its word too.
pub fn shape_segment(
    id: impl Into<ElementId>,
    shape: AnyElement,
    label: &'static str,
    hint: &'static str,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    choice(id, label, chosen, t)
        .aria_description(hint)
        .tooltip(Tooltip::builder(format!("{label}: {hint}"), *t))
        .flex()
        .items_center()
        .gap(px(6.0))
        .py(px(5.0))
        .px(px(8.0))
        .child(shape)
        .map(|d| match chosen {
            true => d.min_w_0().child(words(label, chosen, ink(t))),
            false => d.flex_none(),
        })
}

/// A choice's words: at rest, and chosen.
fn ink(t: &Theme) -> [Hsla; 2] {
    [t.colors.soft, t.colors.on_act]
}

/// A choice in the strip, for the caller to fill, that the keyboard reaches.
fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(chosen.into())
        .focusable()
        .tab_stop(true)
        .rounded_full()
        .text_size(px(t.size.small))
        .cursor_pointer()
        // For the keyboard's ring; what marks the chosen one is the strip's.
        .border_1()
        .border_color(gpui::transparent_black())
        .map(|d| match chosen {
            true => d
                .text_color(c.on_act)
                .font_weight(FontWeight::SEMIBOLD)
                .child(here().inset(px(-1.0))),
            false => d
                .text_color(c.soft)
                .hover(|s| s.bg(c.hover).text_color(c.text)),
        })
        .focus_visible(|s| match chosen {
            true => s.shadow(ring_around(&c)),
            false => s.border_color(c.focus_ring),
        })
        .when(chosen, |d| d.takes_found_keys())
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;

    struct Levels;

    impl Render for Levels {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            segmented("levels", "Noise suppression", &t)
                .child(segment("off", "Off", false, &t))
                .child(segment("standard", "Standard", false, &t))
                .child(segment("strong", "Strong", true, &t))
        }
    }

    #[gpui::test]
    fn it_is_a_named_radio_group_of_its_choices(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Levels);
        let tree = a11y_tree::tree(cx);
        let group = tree.one("RadioGroup");
        assert_eq!(group.label.as_deref(), Some("Noise suppression"));
        let labels: Vec<_> = tree
            .children_of(group)
            .iter()
            .map(|n| (n.role.as_str(), n.label.as_deref()))
            .collect();
        assert_eq!(
            labels,
            [
                ("RadioButton", Some("Off")),
                ("RadioButton", Some("Standard")),
                ("RadioButton", Some("Strong")),
            ]
        );
    }
}
