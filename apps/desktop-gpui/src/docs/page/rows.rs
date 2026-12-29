//! The versions of a doc as rows.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;

use super::super::who_and_when;
use super::{DocsPage, Inside};
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::pill;
use crate::ui::scrollbar::Scrolls as _;

impl DocsPage {
    /// One line of a list, chosen by the keys or not. `says` is all of it for a screen reader.
    fn row(
        &self,
        id: SharedString,
        role: Role,
        says: String,
        chosen: bool,
        window: &Window,
    ) -> Stateful<Div> {
        let (t, c) = (self.theme, self.theme.colors);
        let chosen = chosen && self.rows.is_focused(window);
        div()
            .id(id)
            .role(role)
            .aria_label(SharedString::from(says))
            .when(chosen, |d| {
                d.aria_selected(true)
                    .aria_active_descendant()
                    .bg(c.selected)
            })
            .w_full()
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(match chosen && window.last_input_was_keyboard() {
                true => c.focus_ring,
                false => gpui::transparent_black(),
            })
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
    }

    /// `name` over `under`.
    fn two_lines(&self, name: String, under: String) -> Div {
        let (t, c) = (self.theme, self.theme.colors);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
            .child(
                div()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(under),
            )
    }

    /// A row the keys are on stays in sight.
    fn kept_in_sight(&self, row: Stateful<Div>, chosen: bool, window: &Window) -> AnyElement {
        if !chosen || !self.rows.is_focused(window) || !window.last_input_was_keyboard() {
            return row.into_any_element();
        }
        let asks = gpui::canvas(
            |bounds, window, _| window.request_autoscroll(bounds),
            |_, _, _, _| {},
        );
        row.relative()
            .child(asks.absolute().inset_0())
            .into_any_element()
    }

    pub(super) fn render_history(
        &self,
        inside: &Inside,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let versions = match &inside.versions {
            Remote::Loading => return self.render_loading(),
            Remote::Failed(why) => return self.render_failed(why, cx),
            Remote::Loaded(all) => &all.versions,
        };
        let now = OffsetDateTime::now_utc();
        let rows: Vec<AnyElement> = (versions.iter().enumerate())
            .map(|(ix, version)| {
                let chosen = inside.at == ix;
                let name = match ix {
                    0 => format!("Version {}, the newest", version.version),
                    _ => format!("Version {}", version.version),
                };
                let mut under = who_and_when(version, now, &self.tz);
                // Only when it was called something else.
                if version.title != inside.about.title {
                    under = format!("{under} · {}", version.title);
                }
                let id = format!("doc-version-{}", version.version);
                let selector = id.clone();
                let says = format!("{name}. {under}");
                let version: DocSummaryDto = version.clone();
                let row = (self.row(id.into(), Role::ListItem, says, chosen, window))
                    .debug_selector(move || selector.clone())
                    .child(self.two_lines(name, under))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(inside) = &mut this.inside {
                            inside.at = ix;
                        }
                        this.open_version(version.clone(), cx)
                    }));
                self.kept_in_sight(row, chosen, window)
            })
            .collect();
        self.scrolling("docs-versions-scroll")
            .p(Theme::space(2))
            .when(versions.len() == 1, |d| {
                d.child(pill::tag("No older versions yet", &t))
            })
            .children(rows)
            .scrolls_with(&self.list_scroll, &t)
            .into_any_element()
    }
}
