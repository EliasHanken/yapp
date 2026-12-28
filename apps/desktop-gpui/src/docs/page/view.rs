//! How the Docs page is drawn.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, Focusable as _, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, NavigationDirection, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;

use super::super::editor::Subject;
use super::super::reader::{COLUMN, Heard, OnHeard};
use super::super::who_and_when;
use super::{
    BackInDocs, CopyFromDoc, DocsAsk, DocsPage, FirstDoc, Inside, LIST_CONTEXT, LastDoc, NextDoc,
    OpenDoc, PAGE_CONTEXT, Part, Place, PreviousDoc,
};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::empty_state::empty_state;
use crate::ui::icon_button::{IconButton, danger_icon_button};
use crate::ui::in_view::follow;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::pill;
use crate::ui::problem::problem;
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::way_back::{self, GoBack, back_to};

const KEYS: &str = "Up and Down move through the list. Enter opens.";

/// A window this wide shows a doc's name in the header and its buttons in words. In a
/// narrower one the buttons are icons, and the name is only over the text, right below.
pub(in crate::docs) const WORDS_FROM: f32 = 760.0;

impl DocsPage {
    fn header(&self) -> Div {
        div()
            .flex_none()
            .h(px(self.theme.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .border_b_1()
            .border_color(self.theme.colors.line)
    }

    /// What's shown, by name.
    fn heading(&self, name: SharedString) -> Stateful<Div> {
        div()
            .id("docs-title")
            .role(Role::Heading)
            .aria_label(name.clone())
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .child(name)
    }

    /// The header over what's inside: the way back, its name, and what you can do with it.
    fn render_header_inside(
        &self,
        inside: &Inside,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let may_write = self.may_write_in(inside.about.workspace_id);
        let read = inside.text.loaded().is_some();
        let title = inside.about.title.clone();
        let narrow = window.viewport_size().width < px(WORDS_FROM);
        let (to, name): (&'static str, String) = match &inside.part {
            Part::Newest => ("Docs", title),
            Part::History => ("Doc", format!("History of {title}")),
            Part::Old(version) => ("History", format!("{}, version {}", title, version.version)),
        };
        let header = self
            .header()
            .child(
                back_to("docs-back", to, Some(keys::BACK.here(cx)), &t)
                    .track_focus(&self.back)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.go_back(window, cx);
                    })),
            )
            .map(|d| match (narrow, &inside.part) {
                (true, Part::Newest) => d.child(div().flex_1()),
                _ => d
                    .child(way_back::inside(&t))
                    .child(self.heading(name.into())),
            });
        let copy = || {
            IconButton::new("docs-copy", Icon::Copy, "Copy as Markdown")
                .build(&t)
                .debug_selector(|| "docs-copy".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.copy_as_markdown(cx)))
        };
        let button = |id: &'static str, glyph, words: &'static str| match narrow {
            true => IconButton::new(id, glyph, words).build(&t),
            false => button::ghost_button(id, words, &t),
        };
        match &inside.part {
            Part::Newest => header
                .when(read, |d| d.child(copy()))
                .child(
                    button("docs-history", Icon::Pending, "History")
                        .debug_selector(|| "docs-history".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.open_history(cx))),
                )
                .when(may_write, |d| {
                    let about = inside.about.clone();
                    d.when(read, |d| {
                        d.child(
                            button("docs-edit", Icon::Edit, "Edit")
                                .debug_selector(|| "docs-edit".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                        )
                    })
                    .child(
                        danger_icon_button("docs-delete", Icon::Delete, "Delete the doc", &t)
                            .debug_selector(|| "docs-delete".to_owned())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DocsAsk::Delete(Box::new(about.clone())))
                            })),
                    )
                })
                .into_any_element(),
            Part::History => header.into_any_element(),
            Part::Old(_) => header
                .when(read, |d| {
                    d.child(copy()).when(may_write, |d| {
                        let free = self.asking.is_none();
                        d.child(
                            button::primary_button("docs-restore", "Restore", free, &t)
                                .debug_selector(|| "docs-restore".to_owned())
                                .on_click(cx.listener(|this, _, _, cx| this.restore(cx))),
                        )
                    })
                })
                .into_any_element(),
        }
    }

    /// One line of a list: `name` over `under`, chosen by the keys or not.
    fn row(
        &self,
        id: SharedString,
        (name, under): (String, String),
        chosen: bool,
        window: &Window,
    ) -> Stateful<Div> {
        let (t, c) = (self.theme, self.theme.colors);
        let chosen = chosen && self.rows.is_focused(window);
        div()
            .id(id)
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("{name}. {under}")))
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
            .flex_col()
            .gap(px(2.0))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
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

    /// A workspace's docs under its name.
    fn render_place(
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
            Remote::Loaded(all) => (all.docs.iter())
                .map(|doc| {
                    let chosen = self.cursor == Some(doc.id);
                    let under = who_and_when(doc, now, &self.tz);
                    let (id, title) = (doc.id, doc.title.clone());
                    let about = doc.clone();
                    let row = self
                        .row(format!("doc-{id}").into(), (title, under), chosen, window)
                        .debug_selector({
                            let title = doc.title.clone();
                            move || format!("doc-{title}")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.open(about.clone(), cx)));
                    self.kept_in_sight(row, chosen, window)
                })
                .collect(),
        };
        let name = SharedString::from(place.name.clone());
        let (id, workspace) = (place.id, place.name.clone());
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
                    .justify_between()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.muted)
                            .child(name),
                    )
                    .when(place.may_write(), |d| {
                        d.child(
                            button::ghost_button(("docs-new", ix), "New doc", &t)
                                .flex_none()
                                .aria_label(SharedString::from(format!("New doc in {workspace}")))
                                .debug_selector(move || format!("docs-new-{ix}"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let subject = Subject::New(id, workspace.clone());
                                    this.write(subject, window, cx)
                                })),
                        )
                    }),
            )
            .children(rows)
            .into_any_element()
    }

    /// What there is to read, or why there's nothing.
    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // The same trouble with every workspace is said once.
        let whys: Option<Vec<&String>> = (self.places.iter())
            .map(|p| match &p.docs {
                Remote::Failed(why) => Some(why),
                _ => None,
            })
            .collect();
        if let Some(why) = whys.and_then(|all| all.first().map(|why| (*why).clone())) {
            let again = retry_button("docs-retry-all", &t)
                .debug_selector(|| "docs-retry-all".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.retry(cx)));
            return load_failed(why, again, &t).into_any_element();
        }
        let loaded = self.places.iter().all(|p| p.docs.loaded().is_some());
        let may_write = self.places.iter().any(Place::may_write);
        if loaded && !may_write && self.listed().next().is_none() {
            let hint =
                "When someone who runs a workspace writes one, everyone in it finds it here.";
            return empty_state(Icon::Book, "No docs yet", Some(hint.into()), &t)
                .into_any_element();
        }
        let now = OffsetDateTime::now_utc();
        let places = self.places.iter().enumerate();
        let places: Vec<AnyElement> = places
            .map(|(ix, place)| self.render_place(ix, place, now, window, cx))
            .collect();
        self.scrolling("docs-scroll")
            .p(Theme::space(2))
            .gap(Theme::space(4))
            .children(places)
            .into_any_element()
    }

    fn scrolling(&self, id: &'static str) -> Stateful<Div> {
        div()
            .on_children_prepainted(follow(&self.list_scroll))
            .id(id)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .flex()
            .flex_col()
    }

    fn render_history(
        &self,
        inside: &Inside,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let versions = match &inside.versions {
            Remote::Loading => return self.render_loading(),
            Remote::Failed(why) => return self.render_failed(why, cx),
            Remote::Loaded(versions) => versions,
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
                let version: DocSummaryDto = version.clone();
                let row = (self.row(id.into(), (name, under), chosen, window))
                    .debug_selector(move || selector.clone())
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
            .into_any_element()
    }

    fn render_loading(&self) -> AnyElement {
        div()
            .p(Theme::space(5))
            .text_color(self.theme.colors.muted)
            .child("Loading…")
            .into_any_element()
    }

    fn render_failed(&self, why: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let again = retry_button("docs-retry-inside", &t)
            .debug_selector(|| "docs-retry-inside".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.retry(cx)));
        load_failed(why.to_owned(), again, &t).into_any_element()
    }

    /// A list the keys walk: the docs, or the versions of one.
    fn walked(&self, label: String, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("docs-list")
            .debug_selector(|| "docs-list".to_owned())
            .role(Role::List)
            .aria_label(SharedString::from(label))
            .key_context(LIST_CONTEXT)
            .track_focus(&self.rows)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &NextDoc, _, cx| this.step(|at, _| at + 1, cx)))
            .on_action(cx.listener(|this, _: &PreviousDoc, _, cx| {
                this.step(|at, _| at.saturating_sub(1), cx)
            }))
            .on_action(cx.listener(|this, _: &FirstDoc, _, cx| this.step(|_, _| 0, cx)))
            .on_action(cx.listener(|this, _: &LastDoc, _, cx| this.step(|_, last| last, cx)))
            .on_action(cx.listener(|this, _: &OpenDoc, _, cx| this.open_at_keys(cx)))
            .child(body)
            .into_any_element()
    }

    /// The text of what's open, with who saved it.
    fn render_text(&self, inside: &Inside, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let text = match &inside.text {
            Remote::Loading => return self.render_loading(),
            Remote::Failed(why) => return self.render_failed(why, cx),
            Remote::Loaded(text) => text,
        };
        let page = cx.entity().downgrade();
        let on: OnHeard = Rc::new(move |heard, window, cx| {
            let _ = page.update(cx, |this, cx| match heard {
                Heard::Link(text, address) => cx.emit(DocsAsk::OpenLink(text, address)),
                Heard::Select(block, event) => {
                    window.focus(&this.reading, cx);
                    if let Some(Remote::Loaded(text)) = this.inside.as_mut().map(|i| &mut i.text) {
                        text.reader.select(block, event);
                    }
                    cx.notify();
                }
            });
        });
        let about = &text.doc.summary;
        let saved = who_and_when(about, OffsetDateTime::now_utc(), &self.tz);
        let place = self.places.iter().find(|p| p.id == about.workspace_id);
        let under = match place {
            Some(place) => format!("{} · Saved by {saved}", place.name),
            None => format!("Saved by {saved}"),
        };
        let words = match text.reader.is_empty() {
            true => div()
                .text_color(c.muted)
                .child("This doc is empty.")
                .into_any_element(),
            false => text
                .reader
                .render(self.pictures.read(cx), &t, &on)
                .into_any_element(),
        };
        let title = SharedString::from(about.title.clone());
        let region = div()
            .id("doc-reading")
            .debug_selector(|| "doc-reading".to_owned());
        scrolls(region, &self.text_scroll)
            .role(Role::Document)
            .aria_label(title.clone())
            .key_context(scroll_keys::KEY_CONTEXT)
            .track_focus(&self.reading)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.text_scroll)
            .p(Theme::space(6))
            .child(
                div()
                    .w_full()
                    .max_w(px(COLUMN))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(t.size.title + 9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .mt(Theme::space(1))
                            .mb(Theme::space(5))
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .child(under),
                    )
                    .child(words),
            )
            .into_any_element()
    }
}

impl Render for DocsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, c) = (self.theme, self.theme.colors);
        // Not from what's over the page, such as a question.
        if std::mem::take(&mut self.refocus) && self.scope.contains_focused(window, cx) {
            window.focus(&self.focus_handle(cx), cx);
        }
        let shown: Vec<AnyElement> = match (&self.writing, &self.inside) {
            (Some((editor, _)), _) => vec![editor.clone().into_any_element()],
            (None, Some(inside)) => {
                let header = self.render_header_inside(inside, window, cx);
                let body = match inside.part {
                    Part::History => {
                        let rows = self.render_history(inside, window, cx);
                        let label = format!("Versions of {}. {KEYS}", inside.about.title);
                        self.walked(label, rows, cx)
                    }
                    Part::Newest | Part::Old(_) => self.render_text(inside, cx),
                };
                vec![header, body]
            }
            (None, None) => {
                let header = self.header().child(self.heading("Docs".into()));
                let list = self.render_list(window, cx);
                let label = format!("Docs of your workspaces. {KEYS}");
                vec![header.into_any_element(), self.walked(label, list, cx)]
            }
        };
        let wrong = self.went_wrong.clone().map(|why| {
            div()
                .flex_none()
                .px(Theme::space(4))
                .py(Theme::space(2))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(icon(Icon::Failed, t.layout.icon, c.danger))
                .child(problem(why, &t))
        });
        div()
            .id("docs-page")
            .debug_selector(|| "docs-page".to_owned())
            .key_context(PAGE_CONTEXT)
            .track_focus(&self.scope)
            .size_full()
            .flex()
            .flex_col()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .on_action(cx.listener(|this, _: &CopyFromDoc, _, cx| {
                if !this.copy_selection(cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &BackInDocs, window, cx| {
                if !this.go_back(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                if !this.go_back(window, cx) {
                    cx.propagate();
                }
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| {
                    if this.go_back(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .children(shown)
            .children(wrong)
    }
}
