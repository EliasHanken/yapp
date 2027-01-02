//! A square button showing only an icon, 28 px. Quiet until hovered; its tooltip says
//! what it does and its shortcut, and the same words name it for screen readers. Use it
//! for every action in a header, a row or a toolbar; use [`button`](super::button) when
//! the action needs words.

use std::rc::Rc;

use gpui::{
    App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Toggled, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::focus::{reachable, ring_around, says_disabled};
use crate::ui::look::Look;
use crate::ui::press::{Fill, ROUND, face, pointed_fill};
use crate::ui::tooltip::{Tips as _, Tooltip};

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
    not_yet: bool,
    words: Option<SharedString>,
    tint: Option<Hsla>,
    over: Option<Hsla>,
    framed: Option<Hsla>,
    round: Option<f32>,
    says_now: Option<SaysNow>,
    no_tooltip: bool,
}

/// The tooltip's words, made as it's shown.
type SaysNow = Rc<dyn Fn(&App) -> SharedString>;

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
            not_yet: false,
            words: None,
            tint: None,
            over: None,
            framed: None,
            round: None,
            says_now: None,
            no_tooltip: false,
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

    /// It can't be used yet, and its hint says why: dimmed, in the place it will have. The
    /// keys still get to it, so the reason can be read. Its press is the owner's to ignore.
    pub fn not_yet(mut self) -> Self {
        self.not_yet = true;
        self
    }

    /// Words beside the icon, where there's room for them. They don't name it.
    pub fn words(mut self, words: impl Into<SharedString>) -> Self {
        self.words = Some(words.into());
        self
    }

    /// Its icon in `color` instead of the quiet one, pointed at or not: for what ends
    /// something.
    pub fn tint(mut self, color: Hsla) -> Self {
        self.tint = Some(color);
        self
    }

    /// It lies over something else, so it's filled with `fill` at rest.
    pub fn over(mut self, fill: Hsla) -> Self {
        self.over = Some(fill);
        self
    }

    /// A hairline round it.
    pub fn framed(mut self, line: Hsla) -> Self {
        self.framed = Some(line);
        self
    }

    /// Another corner than an icon button has.
    pub fn round(mut self, round: f32) -> Self {
        self.round = Some(round);
        self
    }

    /// What its tooltip says, asked for as it comes up: for words that change by the minute.
    pub fn says_now(mut self, says: impl Fn(&App) -> SharedString + 'static) -> Self {
        self.says_now = Some(Rc::new(says));
        self
    }

    /// What opens as the pointer rests on it says what it does, in its tooltip's place.
    pub fn no_tooltip(mut self) -> Self {
        self.no_tooltip = true;
        self
    }

    pub fn build(self, t: &Theme) -> Stateful<Div> {
        let c = t.colors;
        let look = self.look.unwrap_or(Look::Rest);
        let paint = look.paint(&c);
        let ink = self.tint.unwrap_or(paint.ink);
        let pointed_at = self.tint.unwrap_or(match look {
            _ if self.not_yet => ink,
            Look::Rest if self.danger => c.danger,
            Look::Rest => c.text,
            _ => paint.ink,
        });
        let hint = self.hint.filter(|hint| *hint != self.label);
        let says = hint.clone().unwrap_or_else(|| self.label.clone());
        let (keys, theme, says_now) = (self.keys.clone(), *t, self.says_now);
        let tooltip = move |window: &mut Window, cx: &mut App| {
            let says = says_now
                .as_ref()
                .map_or_else(|| says.clone(), |now| now(cx));
            Tooltip::with_keys(says, keys.as_deref(), theme)(window, cx)
        };
        let ring_outside = self.ring_outside;
        let round = self.round.unwrap_or(ROUND);
        let rest = Fill {
            color: paint.fill.or(self.over),
            line: paint.edge.or(self.framed),
        };
        let lit = match look {
            _ if self.not_yet => rest,
            Look::Rest | Look::OnItsWay { .. } => Fill {
                color: Some(pointed_fill(rest.color, t)),
                ..rest
            },
            Look::CutOff => Fill {
                line: Some(c.danger),
                ..rest
            },
            Look::Sending | Look::Open => rest,
        };
        let face = face(rest, round).pointed_at(lit).gives(!self.not_yet);
        let selector = self.id.clone();
        div()
            .id(self.id)
            // For tests; a caller's own takes its place.
            .debug_selector(move || selector.to_string())
            .role(gpui::Role::Button)
            .aria_label(self.label)
            .when_some(hint, |d, hint| d.aria_description(hint))
            .when_some(self.look, |d, look| {
                let on = look.is_on();
                d.aria_toggled(if on { Toggled::True } else { Toggled::False })
            })
            .map(reachable)
            .h(px(t.layout.icon_button))
            .map(|d| match &self.words {
                Some(_) => d.gap(px(6.0)).pl(px(7.0)).pr(px(9.0)),
                None => d.w(px(t.layout.icon_button)),
            })
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(round))
            .border_1()
            // Its place alone, for the keyboard's ring: the rest is the face's.
            .border_color(gpui::transparent_black())
            .group(GROUP)
            .map(|d| match self.not_yet {
                true => says_disabled(d).opacity(0.5).cursor_default(),
                false => d
                    .hover(|s| match look {
                        Look::Sending => s.opacity(0.9),
                        _ => s,
                    })
                    .cursor_pointer(),
            })
            .focus_visible(|s| match ring_outside {
                true => s.shadow(ring_around(&c)),
                false => s.border_color(c.focus_ring),
            })
            .when(!self.no_tooltip, |d| d.tip(tooltip))
            .map(|d| face.of(d))
            .child(
                icon(self.glyph, t.layout.icon, ink)
                    .group_hover(GROUP, move |s| s.text_color(pointed_at)),
            )
            .children(self.words.map(|words| {
                div()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(words)
            }))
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
    label: impl Into<SharedString>,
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
                .child(
                    IconButton::new("call", Icon::Voice, "Call")
                        .hint("They're offline")
                        .not_yet()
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

    #[gpui::test]
    fn one_that_cant_be_used_yet_says_so_and_why(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Header);
        let tree = a11y_tree::tree(cx);
        let call = tree.labelled("Call");
        assert!(call.disabled && !tree.labelled("Camera").disabled);
        assert_eq!(call.description.as_deref(), Some("They're offline"));
    }
}
