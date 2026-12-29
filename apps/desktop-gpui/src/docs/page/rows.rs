//! The rows of the Docs page's lists: the tree under each workspace's name, and the versions
//! of a doc.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;

use super::super::editor::Subject;
use super::super::here;
use super::super::naming::Naming;
use super::super::person::{Someone, Wants, is_someone};
use super::super::tree::{self, Line};
use super::super::{Spot, authors, is_folder, who_and_when};
use super::{DocsAsk, DocsPage, Inside, Place};
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::load_failed::retry_button;
use crate::ui::pill;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;

/// Around a row, so its ⋯ shows with the pointer anywhere on it.
const ROW: &str = "doc-row";

/// How far in each level stands. The deepest is five of them in, which leaves room for a name
/// in the narrowest window.
const STEP_IN: f32 = 18.0;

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

    /// A doc in the tree: what it holds is behind the arrow, what can be done with it behind ⋯
    /// and a right-click.
    fn render_line(
        &self,
        line: &Line<'_>,
        now: OffsetDateTime,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let doc = line.doc;
        let (id, title, folder) = (doc.id, doc.title.clone(), is_folder(doc));
        let chosen = self.cursor == Some(id);
        // Of a folder it's only what's in it that matters.
        let saved = (!folder).then(|| who_and_when(doc, now, &self.tz));
        let closed = doc.closed.then(|| "only some see it".to_owned());
        let about = saved.into_iter().chain(line.holds_in_words());
        let about: Vec<String> = about.chain(closed).collect();
        let says = match folder {
            true => format!("{title}. Folder, {}", about.join(", ")),
            false => format!("{title}. {}", about.join(", ")),
        };
        let here = self.who_is_in(doc);
        let says = match here.users.is_empty() {
            true => says,
            false => format!("{says}. Open now: {}", here.names()),
        };
        let arrow = match line.open {
            true => Icon::Unfold,
            false => Icon::Disclose,
        };
        let arrow = div()
            .id(SharedString::from(format!("doc-arrow-{id}")))
            .debug_selector({
                let title = title.clone();
                move || format!("doc-arrow-{title}")
            })
            .flex_none()
            .size(px(t.layout.icon_button))
            .mx(px(-4.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.radius.sm))
            .when(line.holds > 0, |d| {
                d.hover(|s| s.bg(c.selected))
                    .child(icon(arrow, 14.0, c.muted))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle(id, cx)
                    }))
            });
        let glyph = if folder { Icon::Folder } else { Icon::File };
        let menu = self.menu_for(doc);
        let more = menu.is_some().then(|| {
            icon_button(
                SharedString::from(format!("doc-more-{id}")),
                Icon::More,
                "More",
                &t,
            )
            .aria_label(SharedString::from(format!("Menu for {title}")))
            .debug_selector({
                let title = title.clone();
                move || format!("doc-more-{title}")
            })
            // The Menu key opens it on the row the keys are on.
            .tab_stop(false)
            .opacity(if chosen { 1.0 } else { 0.0 })
            .group_hover(ROW, |s| s.opacity(1.0))
            .on_click(cx.listener(move |this, click, window, cx| {
                cx.stop_propagation();
                this.menu.button_clicked(id, click, window, cx);
                cx.notify();
            }))
        });
        let has_menu = menu.is_some();
        let shown = menu.filter(|_| self.menu.target() == Some(&id));
        let shown = shown.and_then(|menu| {
            (self.menu).render(menu, |this| &mut this.menu, Self::choose_from_menu, &t, cx)
        });
        let pressed = doc.clone();
        let row = self
            .row(
                format!("doc-{id}").into(),
                Role::TreeItem,
                says,
                chosen,
                window,
            )
            .group(ROW)
            .relative()
            .debug_selector(move || format!("doc-{title}"))
            .aria_level(line.level)
            .aria_position_in_set(line.nth)
            .aria_size_of_set(line.of)
            .when(line.holds > 0, |d| d.aria_expanded(line.open))
            .on_click(cx.listener(move |this, _, _, cx| this.press(pressed.clone(), cx)))
            .when(has_menu, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press, window, cx| {
                        this.cursor = Some(id);
                        this.menu.right_clicked(id, press, window, cx);
                        cx.notify();
                    }),
                )
            })
            .pl(Theme::space(3) + px(STEP_IN * (line.level as f32 - 1.0)))
            .child(arrow)
            .child(icon(glyph, t.layout.icon, c.muted).flex_none())
            .child(self.two_lines(doc.title.clone(), about.join(" · ")))
            .children(here::small_row(id, &here, &self.images, &t))
            .when(doc.closed, |d| {
                d.child(icon(Icon::PrivateChannel, 14.0, c.muted).flex_none())
            })
            .children(more)
            .children(shown);
        self.kept_in_sight(row, chosen, window)
    }

    /// A workspace's docs under its name.
    pub(super) fn render_place(
        &self,
        ix: usize,
        place: &Place,
        now: OffsetDateTime,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let quiet = |words: &'static str| {
            div()
                .px(Theme::space(3))
                .py(Theme::space(2))
                .text_color(c.muted)
                .child(words)
                .into_any_element()
        };
        let rows: Vec<AnyElement> = match &place.docs {
            Remote::Loading => vec![quiet("Loading…")],
            Remote::Failed(why) => vec![
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(problem(why.clone(), &t).id(("docs-problem", ix)))
                    .child(
                        retry_button(("docs-retry", ix), &t)
                            .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                    )
                    .into_any_element(),
            ],
            Remote::Loaded(all) if all.docs.is_empty() => vec![quiet("No docs yet.")],
            Remote::Loaded(all) => (tree::lines(&all.docs, &self.opened).iter())
                .map(|line| self.render_line(line, now, window, cx))
                .collect(),
        };
        let name = SharedString::from(place.name.clone());
        div()
            .id(("docs-place", ix))
            .role(Role::Group)
            .aria_label(name.clone())
            .flex()
            .flex_col()
            .child(
                div()
                    .px(Theme::space(3))
                    .h(px(t.layout.icon_button))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.muted)
                            .child(name),
                    )
                    .when(place.may_write(), |d| {
                        d.children(self.new_here(ix, place, cx))
                    }),
            )
            .children(rows)
            .into_any_element()
    }

    /// The buttons for something new at the top of a workspace's tree.
    fn new_here(&self, ix: usize, place: &Place, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme;
        let at = Spot {
            workspace: place.id,
            parent: None,
            name: place.name.clone(),
        };
        let page = {
            let at = at.clone();
            button::ghost_button(("docs-new", ix), "New page", &t)
                .flex_none()
                .aria_label(SharedString::from(format!("New page in {}", at.name)))
                .debug_selector(move || format!("docs-new-{ix}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.write(Subject::New(at.clone()), window, cx)
                }))
                .into_any_element()
        };
        let folder = self.client.server_has_doc_trees().then(|| {
            let says = format!("New folder in {}", at.name);
            IconButton::new(("docs-new-folder", ix), Icon::Folder, "New folder")
                .build(&t)
                .aria_label(SharedString::from(says))
                .debug_selector(move || format!("docs-new-folder-{ix}"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(DocsAsk::Name(Naming::Folder(at.clone())))
                }))
                .into_any_element()
        });
        folder.into_iter().chain([page]).collect()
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
