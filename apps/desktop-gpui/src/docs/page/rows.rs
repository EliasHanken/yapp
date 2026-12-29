//! The versions of a doc as rows.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;

use super::super::person::{Someone, Wants, is_someone};
use super::super::{authors, who_and_when};
use super::{DocsAsk, DocsPage, Inside};
use crate::blocking::shown_name;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::focus::reachable;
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
    fn two_lines(&self, name: String, under: impl IntoElement) -> Div {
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
                // Only when it was called something else.
                let called = version.title.as_str();
                let called = (called != inside.about.title).then_some(called);
                let says = who_and_when(version, now, &self.tz);
                let says = match called {
                    Some(called) => format!("{name}. {says} · {called}"),
                    None => format!("{name}. {says}"),
                };
                let under = self.render_who(version, called, false, cx);
                let id = format!("doc-version-{}", version.version);
                let selector = id.clone();
                let version: DocSummaryDto = version.clone();
                let row = (self.row(id.into(), Role::ListItem, says, chosen, window))
                    .debug_selector(move || selector.clone())
                    .child(self.two_lines(name, under))
                    .when(chosen, |row| {
                        let at = self.version_at.clone();
                        let drawn = gpui::canvas(move |now, _, _| at.set(now), |_, _, _, _| {});
                        row.relative().child(drawn.absolute().inset_0())
                    })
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

    /// Who wrote `version` and when, then `more`: each of them someone to press. The keys get to
    /// them if they're `reachable`; in a list, its row has the first one's menu.
    pub(super) fn render_who(
        &self,
        version: &DocSummaryDto,
        more: Option<&str>,
        by_key: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let number = version.version;
        let names = authors(version).iter().enumerate().map(|(ix, author)| {
            let name = shown_name(author).to_owned();
            let selector = format!("doc-by: {name}");
            let shown = div()
                .id(SharedString::from(format!("doc-by-{number}-{ix}")))
                .debug_selector(move || selector)
                .min_w_0()
                .truncate()
                .hover(|s| s.underline())
                .child(name.clone());
            let shown = match by_key {
                true => reachable(shown)
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{name}’s profile")))
                    .focus_visible(|s| s.underline()),
                false => shown,
            };
            let page = cx.entity().downgrade();
            let shown = is_someone(shown, author, move |someone, _, cx| {
                let _ = page.update(cx, |_, cx| cx.emit(DocsAsk::Someone(someone)));
            });
            div()
                .min_w_0()
                .flex()
                .when(ix > 0, |d| d.child(",\u{a0}"))
                .child(shown)
        });
        let names: Vec<Div> = names.collect();
        // What's after the names, or in place of them.
        let whole = who_and_when(version, OffsetDateTime::now_utc(), &self.tz);
        let named: Vec<&str> = authors(version).iter().map(shown_name).collect();
        let rest = whole.strip_prefix(&named.join(", ")).unwrap_or(&whole);
        let rest = match more {
            Some(more) => format!("{rest} · {more}"),
            None => rest.to_owned(),
        };
        div().min_w_0().flex().children(names).child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(kept_together(rest)),
        )
    }

    /// The Menu key in the versions: the menu of who wrote the one it's on.
    pub(super) fn show_author(&mut self, cx: &mut Context<Self>) {
        let inside = self.inside.as_ref();
        let version = inside.and_then(|i| i.versions.loaded()?.versions.get(i.at));
        let author = version.and_then(|version| authors(version).first());
        if let Some(user) = author.cloned() {
            let wants = Wants::Menu(self.version_at.get().bottom_left());
            cx.emit(DocsAsk::Someone(Someone { user, wants }));
        }
    }
}

/// `text`, with a space at its start that isn't lost.
fn kept_together(text: String) -> String {
    match text.strip_prefix(' ') {
        Some(rest) => format!("\u{a0}{rest}"),
        None => text,
    }
}
