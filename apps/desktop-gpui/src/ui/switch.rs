//! A switch in a row: what it is on the left, and whether it's on at the right. For things
//! that are on or off for others, such as what a role may do; a choice of your own in
//! Settings is a check row ([`crate::ui::check_box`]).

use gpui::{
    AnimationExt as _, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Toggled,
    bounds, div, point, prelude::FluentBuilder as _, px, size, transparent_black,
};

use crate::motion::{COLOUR, mix};
use crate::theme::Theme;
use crate::ui::focus::{reachable, says_disabled};
use crate::ui::gliding::{Look, pill_at};

/// The row: `lead` (an icon) before `name`, `detail` in small under it. One that isn't
/// `enabled` can't be reached with the keyboard, says so, and shows how it stands.
pub fn switch_row(
    id: impl Into<ElementId>,
    lead: impl IntoElement,
    name: impl Into<SharedString>,
    detail: Option<SharedString>,
    on: bool,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let name = name.into();
    let said = match &detail {
        Some(detail) => SharedString::from(format!("{name}. {detail}")),
        None => name.clone(),
    };
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(said)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .when(enabled, |d| {
            reachable(d)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.bg(c.hover))
        })
        .when(!enabled, |d| says_disabled(d).opacity(0.6))
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .px(Theme::space(2))
        .py(px(6.0))
        .rounded(px(t.radius.md))
        .child(lead)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_color(c.text).child(name))
                .children(detail.map(|detail| {
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(detail)
                })),
        )
        .child(switch(on, t))
}

/// How wide a switch is.
pub(super) const WIDTH: Pixels = px(32.0);

/// The knob, and the room round it inside the switch's line.
const KNOB: f32 = 12.0;
const ROOM: f32 = 2.0;

/// The switch itself, 18 high. Its knob glides over, and the colours go with it. It goes in
/// something with an id, one for each.
pub(super) fn switch(on: bool, t: &Theme) -> impl IntoElement + use<> {
    let c = t.colors;
    div()
        .flex_none()
        .relative()
        .w(WIDTH)
        .h(px(18.0))
        .rounded_full()
        .border_1()
        .with_spring("switch", COLOUR.to(on), move |switch, at| {
            let color = |off, lit| mix(off, lit, at.0);
            let far = f32::from(WIDTH) - 2.0 - ROOM - KNOB;
            let left = if on { far } else { ROOM };
            let knob = bounds(point(px(left), px(ROOM)), size(px(KNOB), px(KNOB)));
            let look = Look::new(color(c.muted, c.on_strong), KNOB / 2.0);
            switch
                .border_color(color(c.muted, c.accent_strong))
                .bg(color(transparent_black(), c.accent_strong))
                .child(pill_at(look, on.to_string(), knob))
        })
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;

    struct Row {
        on: bool,
        enabled: bool,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let detail = Some("They can read, but not write".into());
            let t = Theme::load(false);
            switch_row(
                "s",
                div(),
                "Time people out",
                detail,
                self.on,
                self.enabled,
                &t,
            )
        }
    }

    #[gpui::test]
    fn a_switch_says_what_it_is_and_whether_its_on(cx: &mut TestAppContext) {
        for (on, said) in [(true, "True"), (false, "False")] {
            let (_, cx) = cx.add_window_view(|_, _| Row { on, enabled: true });
            let tree = crate::a11y_tree::tree(cx);
            let row = tree.one("Switch");
            let label = row.label.as_deref();
            assert_eq!(label, Some("Time people out. They can read, but not write"));
            assert_eq!(row.toggled.as_deref(), Some(said));
        }
    }

    #[gpui::test]
    fn a_switch_you_cant_turn_says_so_and_still_how_it_stands(cx: &mut TestAppContext) {
        for enabled in [true, false] {
            let (_, cx) = cx.add_window_view(|_, _| Row { on: true, enabled });
            let tree = crate::a11y_tree::tree(cx);
            let row = tree.one("Switch");
            assert_eq!(row.disabled, !enabled);
            assert_eq!(row.toggled.as_deref(), Some("True"));
        }
    }
}
