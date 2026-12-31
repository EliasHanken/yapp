//! A menu's rows. Each takes the room up to the next, so the pointer is always on one: the
//! space between two and the line between groups belong to the rows beside them.

use gpui::{
    Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Toggled, accesskit, div,
    prelude::FluentBuilder as _, px,
};

use super::{Entry, MenuItem};
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::focus::set_disabled;
use crate::ui::shortcut;
use crate::ui::switch::switch;

/// Between two rows.
const GAP: Pixels = px(1.0);
/// Between a row and the line beside it.
const BESIDE_LINE: Pixels = px(4.0);

/// Along a row: the icon's place, the ends' marks, and the space between any two.
pub(super) const GLYPH: Pixels = px(16.0);
pub(super) const CHECK: Pixels = px(14.0);
pub(super) const CHEVRON: Pixels = px(12.0);
pub(super) const BETWEEN: Pixels = px(8.0);
/// Left and right of what's in a row together: its padding, its room's and the menu's border.
pub(super) const AROUND: Pixels = px(26.0);

/// The room entry `i` takes, with the line above it if there is one.
pub(super) fn room<A>(entries: &[Entry<A>], i: usize, line: Hsla) -> Div {
    let is_line = |i: Option<usize>| {
        i.and_then(|i| entries.get(i))
            .is_some_and(|e| matches!(e, Entry::Separator))
    };
    let under_line = is_line(i.checked_sub(1));
    let above = match (i, under_line) {
        (0, _) => Pixels::ZERO,
        (_, true) => px(1.0) + BESIDE_LINE,
        (_, false) => GAP,
    };
    let below = match is_line(Some(i + 1)) {
        true => BESIDE_LINE,
        false => Pixels::ZERO,
    };
    div()
        .flex_none()
        .px(Theme::space(1))
        .pt(above)
        .pb(below)
        .when(under_line, |d| {
            let line = div().h(px(1.0)).bg(line);
            let line = line
                .absolute()
                .top_0()
                .left(Theme::space(1))
                .right(Theme::space(1));
            d.relative().child(line)
        })
}

/// How a row is drawn.
pub(super) struct Look {
    /// The keys or the pointer are on it, or its submenu is open.
    pub(super) lit: bool,
    /// It's what Enter takes: screen readers are told the keys are on it.
    pub(super) active: bool,
    /// It has a submenu, open or not.
    pub(super) opens: Option<bool>,
}

/// `item` in its `room`. The row to put more in (a submenu beside it), and what to do with it.
pub(super) fn item<A>(
    item: MenuItem<A>,
    id: SharedString,
    room: Div,
    look: Look,
    t: &Theme,
) -> (Stateful<Div>, Div) {
    let c = t.colors;
    let words = if item.danger { c.danger } else { c.text };
    let glyph = if item.danger { c.danger } else { c.muted };
    let label = item.label.clone();
    let (enabled, submenu) = (item.enabled, look.opens.is_some());
    let selector = format!("menu: {label}");
    let area = room
        .id(id)
        .debug_selector(move || selector)
        .role(match (item.checked, item.switch) {
            (Some(_), true) => Role::MenuItemCheckBox,
            (Some(_), false) => Role::MenuItemRadio,
            (None, _) => Role::MenuItem,
        })
        .aria_label(label.clone())
        .when_some(item.detail.clone(), |d, detail| d.aria_description(detail))
        .when_some(item.checked, |d, checked| {
            d.aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
        })
        .when(look.active, |d| d.aria_active_descendant())
        .when_some(look.opens, |d, open| d.aria_expanded(open))
        // The pointer moves the highlight, so there's no hover style of its own: one row is
        // ever drawn lit, the one Enter takes.
        .when(enabled, |d| d.cursor_pointer())
        // GPUI has no word for an element that opens a menu; AccessKit's lets screen readers
        // say it.
        .a11y_synthetic_children(move |b| {
            if !enabled {
                set_disabled(b.parent_node());
            }
            if submenu {
                b.parent_node().set_has_popup(accesskit::HasPopup::Menu);
            }
        });
    let row = div()
        .relative()
        .flex()
        .items_center()
        .gap(BETWEEN)
        .px(Theme::space(2))
        .py(px(5.0))
        .rounded(px(t.radius.sm))
        .text_size(px(t.size.body))
        .text_color(words)
        .when(look.lit, |d| d.bg(c.hover))
        .when(!enabled, |d| d.opacity(0.5))
        .child(
            div()
                .w(GLYPH)
                .flex_none()
                .flex()
                .justify_center()
                .children(item.glyph.map(|g| icon(g, 14.0, glyph).into_any_element()))
                .children(item.lead),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().truncate().child(label))
                .children(item.detail.map(|detail| {
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(detail)
                })),
        )
        .children(
            (item
                .keys
                .map(|keys| SharedString::from(shortcut::label(keys))))
            .or(item.hint)
            .map(|hint| {
                let shown = hint.clone();
                div()
                    .debug_selector(move || format!("hint: {shown}"))
                    .flex_none()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(hint)
            }),
        )
        .map(|d| match (item.checked, item.switch) {
            (Some(on), true) => d.child(switch(on, t)),
            (Some(true), false) => d.child(icon(Icon::Check, CHECK.into(), c.accent)),
            _ => d,
        })
        .when(submenu, |d| {
            d.child(icon(Icon::Disclose, CHEVRON.into(), c.muted))
        });
    (area, row)
}
