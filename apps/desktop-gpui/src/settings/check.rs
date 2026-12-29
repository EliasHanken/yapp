//! A settings row that turns something on or off, with a line saying what it covers.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};

use super::SettingsPanel;
use super::find::Findable as _;
use crate::theme::Theme;
use crate::ui::check_box::check_box;
use crate::ui::focus::says_disabled;

/// A setting that is on or off.
pub(super) struct Check {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub checked: bool,
    /// Off while the setting it belongs to is off as a whole.
    pub enabled: bool,
}

impl SettingsPanel {
    /// The row for `check`; clicking it calls `toggle` with the new value.
    pub(super) fn check_row(
        &self,
        check: Check,
        toggle: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Check {
            id,
            label,
            detail,
            checked,
            enabled,
        } = check;
        div()
            .id(id)
            .debug_selector(|| id.to_owned())
            .role(Role::CheckBox)
            .aria_label(SharedString::from(format!("{label}: {detail}")))
            .aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .when(enabled, |d| d.focusable())
            .tab_stop(enabled)
            .flex()
            .items_start()
            .gap(Theme::space(3))
            .px(Theme::space(2))
            .py(px(6.0))
            .rounded(px(t.radius.sm))
            .when(!enabled, |d| says_disabled(d).opacity(0.5))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.bg(c.hover))
                    .on_click(cx.listener(move |this, _, _, cx| toggle(this, !checked, cx)))
            })
            .child(check_box(&t, checked).mt(px(2.0)))
            .child(
                // `flex_1` and `min_w_0` let a long detail wrap inside its card instead
                // of running past the edge.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(t.size.small)).child(label))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(detail),
                    ),
            )
            .when(enabled, |d| d.takes_found_keys())
            .findable(label)
            .into_any_element()
    }
}
