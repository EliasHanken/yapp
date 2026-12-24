//! Parts of the pages made of titled cards (Roles, who can see a channel): the card, a field
//! in a frame, and people as pills.

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};

use crate::settings::choice_card;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::section_label::section_label;

/// A titled card, named for a screen reader.
pub(crate) fn group(title: &'static str, t: &Theme) -> Stateful<Div> {
    choice_card(t)
        .id(title)
        .role(Role::Group)
        .aria_label(title)
        .child(section_label(title, t))
}

/// A field in a frame, as the finder over the settings menu has.
pub(crate) fn framed(input: gpui::Entity<TextInput>, t: &Theme) -> Div {
    div()
        .px(Theme::space(2))
        .py(px(4.0))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(t.colors.line)
        .bg(t.colors.bg)
        .child(input)
}

pub(crate) fn small_button(id: String, label: String, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(SharedString::from(id))
        .role(Role::Button)
        .aria_label(SharedString::from(label))
        .map(reachable)
        .flex()
        .items_center()
        .gap(px(4.0))
        .p(px(2.0))
        .rounded(px(t.radius.sm))
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.bg(c.hover))
}

/// Someone who has the role, with the button that takes it from them.
pub(crate) fn person_pill(who: String, take: Option<Stateful<Div>>, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(t.radius.sm))
        .bg(c.hover)
        .child(who)
        .children(take)
}
