//! A square button showing only an icon, 28 px. Quiet until hovered; its tooltip says
//! what it does and its shortcut, and the same words name it for screen readers. Use it
//! for every action in a header, a row or a toolbar; use [`button`](super::button) when
//! the action needs words.

use gpui::{
    BoxShadow, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};

use crate::icons::{Icon, icon};
use crate::theme::{Theme, ThemeColors};
use crate::ui::focus::reachable;
use crate::ui::look::Look;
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
    hint: Option<SharedString>,
    look: Option<Look>,
    ring_outside: bool,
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
            hint: None,
            look: None,
            ring_outside: false,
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

    /// What a press does now, where that differs from its name: the tooltip says this
    /// instead, and a screen reader reads it after the name.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// For a button that turns something on and off or shows it: how that is now. It's
    /// drawn, and announced as pressed or not.
    pub fn look(mut self, look: Look) -> Self {
        self.look = Some(look);
        self
    }

    /// The keyboard's ring goes around it with a gap, not on its edge: it couldn't be seen
    /// on a filled button. For buttons with room around them.
    pub fn ring_outside(mut self) -> Self {
        self.ring_outside = true;
        self
    }

    /// Its icon in `color` instead of the quiet one, pointed at or not: for what ends
    /// something.
    pub fn tint(mut self, color: Hsla) -> Self {
        self.tint = Some(color);
        self
    }

    pub fn build(self, t: &Theme) -> Stateful<Div> {
        let c = t.colors;
        let look = self.look.unwrap_or(Look::Rest);
        let paint = look.paint(&c);
        let ink = self.tint.unwrap_or(paint.ink);
        let pointed_at = self.tint.unwrap_or(match look {
            Look::Rest if self.danger => c.danger,
            Look::Rest => c.text,
            _ => paint.ink,
        });
        let hint = self.hint.filter(|hint| *hint != self.label);
        let says = hint.clone().unwrap_or_else(|| self.label.clone());
        let tooltip = Tooltip::with_keys(says, self.keys.as_deref(), *t);
        let ring_outside = self.ring_outside;
        div()
            .id(self.id)
            .role(gpui::Role::Button)
            .aria_label(self.label)
            .when_some(hint, |d, hint| d.aria_description(hint))
            .when_some(self.look, |d, look| {
                let on = look.is_on();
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
            .border_color(paint.edge.unwrap_or(gpui::transparent_black()))
            .group(GROUP)
            .when_some(paint.fill, |d, fill| d.bg(fill))
            .hover(|s| match look {
                Look::Rest | Look::OnItsWay { .. } => s.bg(c.hover),
                Look::Sending => s.opacity(0.9),
                Look::CutOff => s.border_color(c.danger),
                Look::Open => s,
            })
            .focus_visible(|s| match ring_outside {
                true => s.shadow(ring(&c)),
                false => s.border_color(c.focus_ring),
            })
            .cursor_pointer()
            .tooltip(tooltip)
            .child(
                icon(self.glyph, t.layout.icon, ink)
                    .group_hover(GROUP, move |s| s.text_color(pointed_at)),
            )
    }
}

/// A ring 2 px wide with a gap of 2 px, around what has it. Shadows without blur, drawn
/// one over the other and under the button itself, so nothing moves when it comes.
fn ring(c: &ThemeColors) -> Vec<BoxShadow> {
    let around = |color, spread| BoxShadow {
        color,
        offset: gpui::point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(spread),
        inset: false,
    };
    vec![around(c.focus_ring, 4.0), around(c.panel, 2.0)]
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
                        .look(Look::Open)
                        .build(&t),
                )
                .child(
                    IconButton::new("camera", Icon::Camera, "Camera")
                        .hint("Turn on camera")
                        .look(Look::Rest)
                        .ring_outside()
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
        assert_eq!((pins.toggled.as_deref(), &pins.description), (None, &None));
        assert_eq!(
            tree.labelled("Details panel").toggled.as_deref(),
            Some("True")
        );
        let camera = tree.labelled("Camera");
        assert_eq!(camera.toggled.as_deref(), Some("False"));
        assert_eq!(camera.description.as_deref(), Some("Turn on camera"));
    }
}
