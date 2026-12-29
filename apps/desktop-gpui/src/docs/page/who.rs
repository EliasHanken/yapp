//! Who wrote a version of a page, each of them someone to press.

use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;
use yapp_protocol::http::UserDto;

use super::super::person::is_someone;
use super::super::{authors, who_and_when};
use super::{DocsAsk, DocsPage};
use crate::blocking::shown_name;
use crate::ui::focus::reachable;

impl DocsPage {
    /// Who wrote `version` and when, then `more`. The keys get to each of them.
    pub(super) fn render_who(
        &self,
        version: &DocSummaryDto,
        more: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let names = authors(version).iter().enumerate().map(|(ix, author)| {
            let shown = self.name_for_keys(
                format!("doc-by-{ix}"),
                author,
                shown_name(author).to_owned(),
                cx,
            );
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

    /// `user`'s `name`, which has their card and their menu, for the mouse and the keys.
    pub(super) fn name_for_keys(
        &self,
        id: String,
        user: &UserDto,
        name: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let says = format!("{}’s profile", shown_name(user));
        reachable(self.name_to_press(id, user, name, cx))
            .role(Role::Button)
            .aria_label(SharedString::from(says))
            .focus_visible(|s| s.underline())
    }

    /// `user`'s `name`, which has their card and their menu.
    fn name_to_press(
        &self,
        id: String,
        user: &UserDto,
        name: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selector = format!("doc-by: {}", shown_name(user));
        let shown = div()
            .id(SharedString::from(id))
            .debug_selector(move || selector)
            .min_w_0()
            .truncate()
            .hover(|s| s.underline())
            .child(name);
        let page = cx.entity().downgrade();
        is_someone(shown, user, move |someone, _, cx| {
            let _ = page.update(cx, |_, cx| cx.emit(DocsAsk::Someone(someone)));
        })
    }
}

/// `text`, with a space at its start that isn't lost.
fn kept_together(text: String) -> String {
    match text.strip_prefix(' ') {
        Some(rest) => format!("\u{a0}{rest}"),
        None => text,
    }
}
