//! The box of a choice that is on or off: a tick on the accent fill when on, an empty
//! outline when off. The caller makes the row around it the control (its role, name and
//! state, and what a click does).

use gpui::{
    Div, ElementId, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, div, prelude::FluentBuilder as _, px,
};

use crate::icons::{Icon, icon};
use crate::paged::find::Findable as _;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// A whole choice: the box and its words, one control a screen reader hears as a
/// checkbox with its state, that Tab reaches and Space or Enter flips. The caller adds
/// what a click does.
pub fn check_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    div()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label.clone())
        .aria_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        })
        .map(reachable)
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .px(px(2.0))
        .rounded(px(t.radius.sm))
        .cursor_pointer()
        .text_color(if checked { c.text } else { c.muted })
        .hover(|s| s.text_color(c.text))
        .focus_visible(|s| s.bg(c.hover))
        .child(check_box(t, checked))
        .child(
            div()
                .debug_selector(|| "check-row-label".to_owned())
                // As wide as what's left beside the box, so long words wrap.
                .min_w_0()
                .child(label),
        )
        .takes_found_keys()
}

/// The box, `checked` or not.
pub fn check_box(t: &Theme, checked: bool) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(t.radius.xs - 2.0))
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .border_color(if checked { c.act } else { c.muted })
        // A tick on the fill, so on reads as on alone and greyed out (#119).
        .when(checked, |d| {
            d.bg(c.act).child(icon(Icon::Check, 12.0, c.on_act))
        })
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, Window};

    use super::*;

    struct Choice(bool);

    impl Render for Choice {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(check_row(
                "also",
                "Also send to #general",
                self.0,
                &Theme::load(false),
            ))
        }
    }

    /// Slice 8: a screen reader hears the choice as a checkbox with its words and its
    /// state, ticked or not.
    #[gpui::test]
    fn a_check_row_reports_its_state(cx: &mut gpui::TestAppContext) {
        for (on, said) in [(true, "True"), (false, "False")] {
            let (_, cx) = cx.add_window_view(|_, _| Choice(on));
            let tree = crate::a11y_tree::tree(cx);
            let row = tree.one("CheckBox");
            assert_eq!(row.label.as_deref(), Some("Also send to #general"));
            assert_eq!(row.toggled.as_deref(), Some(said), "on: {on}");
        }
    }

    struct Narrow;

    impl Render for Narrow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let label = "Show cards for GitHub links in The Tin Kettle Club of Lower Mossgate";
            let row = check_row("cards", label, true, &Theme::load(false));
            div().flex().flex_col().w(px(240.0)).child(row)
        }
    }

    #[gpui::test]
    fn a_long_label_wraps_instead_of_running_out(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Narrow);
        let label = cx.debug_bounds("check-row-label").expect("drawn");
        assert!(label.right() <= px(240.0), "{label:?}");
    }
}
