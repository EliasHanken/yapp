//! A square button showing only an icon, 28 px. Quiet until hovered; its tooltip says
//! what it does and its shortcut, and the same words name it for screen readers. Use it
//! for every action in a header, a row or a toolbar; use [`button`](super::button) when
//! the action needs words.

use gpui::{
    Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, div, prelude::FluentBuilder as _, px,
};

use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::tooltip::Tooltip;

/// An SVG takes its own colour, not its parent's: the button brightens it on hover
/// through this group.
const GROUP: &str = "icon-button";

/// An icon button, set up by its methods and made by [`IconButton::build`]; add
/// `.on_click` to what it returns.
pub struct IconButton {
    id: ElementId,
    glyph: Icon,
    label: SharedString,
    keys: Option<SharedString>,
    danger: bool,
    toggled: Option<bool>,
    tint: Option<Hsla>,
}

impl IconButton {
    /// `label` says what it does, in a few words ("Pinned messages").
    pub fn new(id: impl Into<ElementId>, glyph: Icon, label: impl Into<SharedString>) -> Self {
        IconButton {
            id: id.into(),
            glyph,
            label: label.into(),
            keys: None,
            danger: false,
            toggled: None,
            tint: None,
        }
    }

    /// Its shortcut, as GPUI writes key bindings (`"mod-i"`), shown in the tooltip.
    pub fn shortcut(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    /// For something that removes, bans or ends: the icon turns the danger colour on
    /// hover, so a row's quiet icons say which ones bite.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// A button that shows or hides something (a panel): lit while it's shown, and
    /// announced as pressed.
    pub fn toggled(mut self, on: bool) -> Self {
        self.toggled = Some(on);
        self
    }

    /// Its icon in `color` instead of the quiet one, pointed at or not: for what ends
    /// something, or is off and shouldn't be missed.
    pub fn tint(mut self, color: Hsla) -> Self {
        self.tint = Some(color);
        self
    }

    pub fn build(self, t: &Theme) -> Stateful<Div> {
        let c = t.colors;
        let hover = (self.tint).unwrap_or(if self.danger { c.danger } else { c.text });
        let on = self.toggled == Some(true);
        let quiet = self.tint.unwrap_or(if on { c.text } else { c.soft });
        let tooltip = Tooltip::with_keys(self.label.clone(), self.keys.as_deref(), *t);
        div()
            .id(self.id)
            .role(gpui::Role::Button)
            .aria_label(self.label)
            .when_some(self.toggled, |d, on| {
                d.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .map(reachable)
            .size(px(t.layout.icon_button))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .group(GROUP)
            .when(on, |d| d.bg(c.hover))
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .tooltip(tooltip)
            .child(
                icon(self.glyph, t.layout.icon, quiet)
                    .group_hover(GROUP, move |s| s.text_color(hover)),
            )
    }
}

/// A quiet icon button named `label`.
pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: &'static str,
    t: &Theme,
) -> Stateful<Div> {
    IconButton::new(id, glyph, label).build(t)
}

/// An icon button for something that removes, bans or ends (see [`IconButton::danger`]).
pub fn danger_icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: &'static str,
    t: &Theme,
) -> Stateful<Div> {
    IconButton::new(id, glyph, label).danger().build(t)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;

    struct Header;

    impl Render for Header {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div()
                .child(IconButton::new("pins", Icon::Pin, "Pinned messages").build(&t))
                .child(
                    IconButton::new("details", Icon::Members, "Details panel")
                        .shortcut("mod-i")
                        .toggled(true)
                        .build(&t),
                )
        }
    }

    #[gpui::test]
    fn it_is_a_named_button_and_a_toggle_says_whether_it_is_on(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Header);
        let tree = a11y_tree::tree(cx);
        let pins = tree.labelled("Pinned messages");
        assert_eq!(pins.role, "Button");
        assert_eq!(pins.toggled, None);
        assert_eq!(
            tree.labelled("Details panel").toggled.as_deref(),
            Some("True")
        );
    }
}
