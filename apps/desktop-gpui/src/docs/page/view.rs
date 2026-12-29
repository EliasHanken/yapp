//! How the Docs page is drawn.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, Entity, ExternalPaths, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, NavigationDirection, ParentElement as _,
    Pixels, Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_protocol::docs::DocSummaryDto;

use super::super::here;
use super::super::nameable::Nameable;
use super::super::person::{Wants, is_someone};
use super::super::reader::{COLUMN, Heard, OnHeard};
use super::super::together::Status;
use super::branches::DocAction;
use super::{
    BackInDocs, CloseBranch, CommentOnDoc, CopyFromDoc, DocsAsk, DocsPage, FirstDoc, Inside,
    LIST_CONTEXT, LastDoc, NextDoc, OpenBranch, OpenDoc, PAGE_CONTEXT, Part, Place, PreviousDoc,
    Together,
};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
use crate::ui::button;
use crate::ui::empty_state::empty_state;
use crate::ui::focus::reachable;
use crate::ui::icon_button::{IconButton, danger_icon_button, icon_button};
use crate::ui::in_view::follow;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::look::Look;
use crate::ui::menu::{MenuItem, ShowMenu};
use crate::ui::problem::problem;
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::tooltip::Tooltip;
use crate::ui::way_back::{self, GoBack, back_to};

const KEYS: &str = "Up and Down move through the list. Enter opens.";
const TREE_KEYS: &str = "Up and Down move through the list. Right shows what’s inside, Left hides \
                         it. Enter opens.";

const ONLY_SOME: &str = "Only some see it";

/// A window this wide shows a doc's name in the header. In a narrower one it's only over the
/// text, right below.
const NAME_FROM: f32 = 760.0;
/// In a window this wide there's room to say what it means that there's no connection: beside five
/// pictures and "+3". In a narrower one that's in the tooltip.
const STATUS_FROM: f32 = 1100.0;
/// In a narrower window than this there's no room for pictures beside "+3".
const FACES_FROM: f32 = 620.0;
/// In a window this wide the comments stand beside the text, and else under it.
const BESIDE_FROM: f32 = 1040.0;
/// How wide they are beside it.
const COMMENTS_WIDE: f32 = 320.0;

impl DocsPage {
    pub(super) fn header(&self) -> Div {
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
    pub(super) fn heading(&self, name: SharedString) -> Stateful<Div> {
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
        let may_write = self.may_change(&inside.about);
        let live = inside.live();
        let read = match live {
            Some(live) => live.read(cx).about().is_some(),
            None => inside.text.loaded().is_some(),
        };
        let title = inside.about.title.clone();
        let wide = window.viewport_size().width;
        let small = wide < px(NAME_FROM);
        let (to, name): (&'static str, String) = match &inside.part {
            Part::Newest => ("Docs", title),
            Part::History => ("Doc", format!("History of {title}")),
            Part::Old(version) => ("History", format!("{}, version {}", title, version.version)),
        };
        // Over a page people type in, what's seldom needed is behind ⋯.
        let more = live.filter(|_| read);
        let more = more.and_then(|_| self.render_more(&inside.about, cx));
        let in_menu = more.is_some();
        let header = self
            .header()
            .child(
                back_to("docs-back", to, Some(keys::BACK.here(cx)), &t)
                    .track_focus(&self.back)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.go_back(window, cx);
                    })),
            )
            .map(|d| match (small, &inside.part) {
                (true, Part::Newest) => d.child(div().flex_1()),
                _ => d
                    .child(way_back::inside(&t))
                    .child(self.heading(name.into())),
            });
        let status = live.filter(|_| matches!(inside.part, Part::Newest));
        let status = status.and_then(|live| self.render_status(live, wide < px(STATUS_FROM), cx));
        let copy = || {
            IconButton::new("docs-copy", Icon::Copy, "Copy as Markdown")
                .build(&t)
                .debug_selector(|| "docs-copy".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.copy_as_markdown(cx)))
        };
        match &inside.part {
            Part::Newest => header
                .children(status)
                .children(live.and_then(|live| self.render_people(live, wide, cx)))
                .when(read && !in_menu, |d| d.child(copy()))
                .children(
                    live.filter(|_| read)
                        .and_then(|live| self.render_comments_button(live, cx)),
                )
                .children(live.filter(|_| may_write && read).map(|live| {
                    let (glyph, words) = match live.read(cx).reads() {
                        true => (Icon::Edit, "Write"),
                        false => (Icon::Show, "Preview"),
                    };
                    let live = live.clone();
                    icon_button("docs-preview", glyph, words, &t)
                        .debug_selector(|| "docs-preview".to_owned())
                        .on_click(move |_, _, cx| live.update(cx, |l, cx| l.toggle_preview(cx)))
                }))
                .children((may_write && !in_menu).then(|| {
                    icon_button("docs-history", Icon::Pending, "History", &t)
                        .debug_selector(|| "docs-history".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.open_history(cx)))
                }))
                .when(live.is_none() && self.may_set_access(&inside.about), |d| {
                    let about = inside.about.clone();
                    d.child(
                        IconButton::new(
                            "docs-access",
                            Icon::PrivateChannel,
                            "Who can see and change it",
                        )
                        .build(&t)
                        .debug_selector(|| "docs-access".to_owned())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.show_access(about.clone(), cx)),
                        ),
                    )
                })
                .when(may_write && read && live.is_none(), |d| {
                    d.child(
                        icon_button("docs-edit", Icon::Edit, "Edit", &t)
                            .debug_selector(|| "docs-edit".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                    )
                })
                .children(more)
                .when(live.is_none() && self.may_take_out(&inside.about), |d| {
                    let about = inside.about.clone();
                    d.child(
                        danger_icon_button("docs-delete", Icon::Delete, "Delete the page", &t)
                            .debug_selector(|| "docs-delete".to_owned())
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.ask_to_delete(&about, cx)),
                            ),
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

    /// Shows and hides what's said about the page, with how many threads are open. With
    /// something selected in the page it begins a comment on that.
    fn render_comments_button(&self, live: &Entity<Together>, cx: &App) -> Option<AnyElement> {
        let t = self.theme;
        let (open, is_shown) = {
            let live = live.read(cx);
            let open = live.comments()?.read(cx).open_ones();
            (open, live.comments_shown().is_some())
        };
        let does = if is_shown { "Hide" } else { "Show" };
        let label = match open {
            0 => format!("{does} the comments"),
            n => format!("{does} the comments, {n} open"),
        };
        let live = live.clone();
        let button = IconButton::new("docs-comments", Icon::Thread, "Comments");
        let button = match open {
            0 => button,
            n => button.words(n.to_string()),
        };
        let button = button
            .look(Look::open(is_shown))
            .build(&t)
            .aria_label(SharedString::from(label))
            .debug_selector(|| "docs-comments".to_owned())
            .on_click(move |_, window, cx| {
                live.update(cx, |live, cx| match is_shown {
                    true => live.show_comments(false, cx),
                    false => {
                        live.comment(window, cx);
                    }
                })
            });
        Some(button.into_any_element())
    }

    /// ⋯ over a page people type in, with what can be done with it.
    fn render_more(&self, about: &DocSummaryDto, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, id) = (self.theme, about.id);
        let menu = (self.menu_for(about)?)
            .separator()
            .item(MenuItem::new(DocAction::Copy, "Copy as Markdown").icon(Icon::Copy))
            .item(MenuItem::new(DocAction::History, "History").icon(Icon::Pending));
        let more = icon_button("docs-more", Icon::More, "More", &t)
            .aria_label(SharedString::from(format!("Menu for {}", about.title)))
            .debug_selector(|| "docs-more".to_owned())
            .on_click(cx.listener(move |this, click, window, cx| {
                this.menu.button_clicked(id, click, window, cx);
                cx.notify();
            }));
        let shown = (self.menu.target() == Some(&id)).then_some(menu);
        let shown = shown.and_then(|menu| {
            (self.menu).render(menu, |this| &mut this.menu, Self::choose_from_menu, &t, cx)
        });
        let more = div().relative().flex_none().child(more).children(shown);
        Some(more.into_any_element())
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
        if loaded && !may_write && self.lines().next().is_none() {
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
            .scrolls_with(&self.list_scroll, &t)
            .into_any_element()
    }

    /// A list in here, which has yet to be given `scrolls_with` for its scrollbar.
    pub(super) fn scrolling(&self, id: &'static str) -> Stateful<Div> {
        div()
            .on_children_prepainted(follow(&self.list_scroll))
            .id(id)
            .size_full()
            .flex()
            .flex_col()
    }

    pub(super) fn render_loading(&self) -> AnyElement {
        div()
            .p(Theme::space(5))
            .text_color(self.theme.colors.muted)
            .child("Loading…")
            .into_any_element()
    }

    pub(super) fn render_failed(&self, why: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let again = retry_button("docs-retry-inside", &t)
            .debug_selector(|| "docs-retry-inside".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.retry(cx)));
        load_failed(why.to_owned(), again, &t).into_any_element()
    }

    /// A list the keys walk: the docs, or the versions of one.
    fn walked(
        &self,
        role: Role,
        label: String,
        body: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // On a button inside it, Enter presses that button.
        let own_keys = self.rows.is_focused(window);
        div()
            .id("docs-list")
            .debug_selector(|| "docs-list".to_owned())
            .role(role)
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
            .when(own_keys, |d| {
                d.on_action(cx.listener(|this, _: &OpenDoc, _, cx| this.open_at_keys(cx)))
            })
            .when(role == Role::Tree, |d| {
                d.on_action(cx.listener(|this, _: &OpenBranch, _, cx| this.go_in(cx)))
                    .on_action(cx.listener(|this, _: &CloseBranch, _, cx| this.go_out(cx)))
                    .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                        let at = this.cursor.and_then(|at| this.find(at));
                        if let Some(id) = at.filter(|d| this.menu_for(d).is_some()).map(|d| d.id) {
                            this.menu.keyed(id, window, cx);
                            cx.notify();
                        }
                    }))
            })
            .when(role == Role::List, |d| {
                d.on_action(cx.listener(|this, _: &ShowMenu, _, cx| this.show_author(cx)))
            })
            .child(body)
            .into_any_element()
    }

    /// Where a doc stands, over its name: the workspace and what it's in, each to go to.
    fn render_way(&self, about: &DocSummaryDto, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let place = self.places.iter().find(|p| p.id == about.workspace_id);
        let place = place.map(|p| (p.name.clone(), None));
        let over = self.way_to(about).into_iter();
        let over = over.map(|doc| (doc.title.clone(), Some(doc.clone())));
        let parts = place.into_iter().chain(over).enumerate();
        let parts = parts.map(|(ix, (name, doc))| {
            let name = SharedString::from(name);
            let part = reachable(div().id(("doc-way", ix)))
                .role(Role::Link)
                .aria_label(name.clone())
                .debug_selector(move || format!("doc-way-{ix}"))
                .max_w(px(240.0))
                .truncate()
                .px(Theme::space(1))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .hover(|s| s.bg(c.hover).text_color(c.text))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to(doc.clone(), cx)))
                .child(name);
            div()
                .min_w_0()
                .flex()
                .items_center()
                .when(ix > 0, |d| d.child(way_back::inside(&t)))
                .child(part)
        });
        div()
            .id("doc-way")
            .role(Role::Navigation)
            .aria_label("Where this page is")
            .ml(px(-4.0))
            .mb(Theme::space(1))
            .flex()
            .flex_wrap()
            .items_center()
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .children(parts)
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
                Heard::Name(who, at) => cx.emit(DocsAsk::Person(who, at)),
                Heard::Select(block, event) => {
                    window.focus(&this.reading, cx);
                    if let Some(Remote::Loaded(text)) = this.inside.as_mut().map(|i| &mut i.text) {
                        text.reader.select(block, event);
                    }
                    cx.notify();
                }
                Heard::Right(pressed) => {
                    window.focus(&this.reading, cx);
                    if let Some(Remote::Loaded(text)) = this.inside.as_mut().map(|i| &mut i.text) {
                        text.reader.pressed_right(pressed);
                    }
                }
            });
        });
        let about = &text.doc.summary;
        let people = Nameable::of(&self.client, Some(about.workspace_id), cx);
        let closed = about.closed.then_some(ONLY_SOME);
        let under = div()
            .flex()
            .child("Saved by\u{a0}")
            .child(self.render_who(about, closed, true, cx));
        let words = match text.reader.is_empty() {
            true => div()
                .text_color(c.muted)
                .child("This page is empty.")
                .into_any_element(),
            false => text
                .reader
                .render(self.pictures.read(cx), &people, &t, &on)
                .into_any_element(),
        };
        let region = div()
            .id("doc-reading")
            .debug_selector(|| "doc-reading".to_owned());
        scrolls(region, &self.text_scroll)
            .role(Role::Document)
            .aria_label(SharedString::from(about.title.clone()))
            .key_context(scroll_keys::KEY_CONTEXT)
            .track_focus(&self.reading)
            .flex_1()
            .min_h_0()
            .p(Theme::space(6))
            .child(self.column(about, Some(under.into_any_element()), words, cx))
            .scrolls_with(&self.text_scroll, &t)
            .into_any_element()
    }

    /// The page people type in: to write, or to read as it changes.
    fn render_live(
        &self,
        inside: &Inside,
        live: &Entity<Together>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let about = &inside.about;
        let (reads, scroll, keys) = {
            let live = live.read(cx);
            (
                live.reads(),
                live.scroll().clone(),
                live.reading_keys().clone(),
            )
        };
        let under = about.closed.then(|| ONLY_SOME.into_any_element());
        let region = div()
            .on_children_prepainted(follow(&scroll))
            .id("doc-live")
            .debug_selector(|| "doc-live".to_owned());
        let region = match reads {
            true => scrolls(region, &scroll)
                .role(Role::Document)
                .aria_label(SharedString::from(about.title.clone()))
                .key_context(scroll_keys::KEY_CONTEXT)
                .track_focus(&keys),
            false => region,
        };
        let page = region
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(Theme::space(6))
            .child(self.column(about, under, live.clone().into_any_element(), cx))
            .scrolls_with(&scroll, &self.theme);
        let Some(comments) = live.read(cx).comments_shown().cloned() else {
            return page.into_any_element();
        };
        let line = self.theme.colors.line;
        let both = div().flex_1().min_h_0().flex();
        match window.viewport_size().width >= px(BESIDE_FROM) {
            true => both.child(page).child(
                div()
                    .flex_none()
                    .w(px(COMMENTS_WIDE))
                    .border_l_1()
                    .border_color(line)
                    .child(comments),
            ),
            false => both.flex_col().child(page).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(line)
                    .child(comments),
            ),
        }
        .into_any_element()
    }

    /// Who else has the page open, in the header. Pressing one shows their card, and goes to where
    /// they are in the text.
    fn render_people(
        &self,
        live: &Entity<Together>,
        wide: Pixels,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let c = self.theme.colors;
        let now = live.read(cx);
        let writes_too = !now.reads();
        let page = cx.entity().downgrade();
        let most = match wide {
            _ if wide >= px(NAME_FROM) => here::AT_MOST,
            _ if wide >= px(FACES_FROM) || now.people().len() + now.unnamed_people() <= 2 => 2,
            _ => 0,
        };
        here::row(
            now.people(),
            now.unnamed_people(),
            most,
            &self.images,
            &self.theme,
            |face, person| {
                let Some(user) = &person.user else {
                    return face;
                };
                let goes = person.writes && writes_too;
                let (live, id) = (live.clone(), person.id);
                let page = page.clone();
                is_someone(reachable(face), user, move |someone, window, cx| {
                    if goes && matches!(someone.wants, Wants::Card(..)) {
                        live.update(cx, |live, cx| live.go_to(id, window, cx));
                    }
                    let _ = page.update(cx, |_, cx| cx.emit(DocsAsk::Someone(someone)));
                })
                .role(Role::Button)
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|s| s.border_color(c.focus_ring))
            },
        )
    }

    /// Have the pictures of who's here made. They're drawn once they're ready.
    fn ask_for_pictures(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.images.set_scale(window.scale_factor());
        let live = self.inside.as_ref().and_then(Inside::live);
        let people = live.map_or(&[][..], |live| live.read(cx).people());
        let inside = people.iter().filter_map(|p| p.user.as_ref()?.avatar);
        let listed = self
            .places
            .iter()
            .flat_map(|p| p.open.values().flat_map(|by| &by.people));
        let listed = listed.filter_map(|id| self.known.get(*id)?.avatar);
        let faces = (inside.map(|picture| (picture, here::IN_HEADER)))
            .chain(listed.map(|picture| (picture, here::IN_LIST)));
        for (picture, size) in faces.collect::<Vec<_>>() {
            (self.images).picture(picture, size, &self.client, &self.rt, cx, |page| {
                &mut page.images
            });
        }
    }

    /// How it goes with what's written, in the header: a checkmark once it's saved, that says when
    /// and opens the versions, and words while it isn't.
    fn render_status(
        &self,
        live: &Entity<Together>,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (t, c) = (self.theme, self.theme.colors);
        let (short, says, is_wrong): (_, SharedString, _) = match live.read(cx).status()? {
            Status::Saved => return self.render_saved(live, cx),
            Status::OnItsWay(short, full) => (short, full.into(), false),
            Status::NotConnected(more) => {
                let short = "Not connected";
                (short, format!("{short}. {more}").into(), true)
            }
        };
        // Said out loud only when it isn't as it should be: not at each pause in writing.
        let (id, role) = match is_wrong {
            true => ("doc-not-connected", Role::Status),
            false => ("doc-status", Role::Label),
        };
        let shown = match narrow {
            true => short.into(),
            false => says.clone(),
        };
        let selector = format!("doc-status: {short}");
        let status = div()
            .id(id)
            .debug_selector(move || selector)
            .role(role)
            .aria_label(says.clone())
            .flex_none()
            .px(Theme::space(1))
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .when(narrow, |d| d.tooltip(Tooltip::builder(says, t)))
            .when(is_wrong, |d| d.child(icon(Icon::Offline, 14.0, c.warning)))
            .child(shown);
        Some(status.into_any_element())
    }

    fn render_saved(&self, live: &Entity<Together>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let says = live.read(cx).saved(ago_spoken, &self.tz)?;
        let (about, tz) = (live.clone(), self.tz.clone());
        let short = move |cx: &App| about.read(cx).saved(ago, &tz).unwrap_or_default().into();
        let asks = live.clone();
        let button = IconButton::new("doc-status", Icon::Check, says)
            .says_now(short)
            .build(&self.theme)
            .aria_description("Opens its versions")
            .on_hover(move |is_on_it, _, cx| {
                if *is_on_it {
                    asks.update(cx, |live, cx| live.ask_version(cx));
                }
            })
            .on_click(cx.listener(|this, _, _, cx| this.open_history(cx)));
        Some(button.into_any_element())
    }

    /// A page's name over its `words`, with where it stands and what's to know about it.
    fn column(
        &self,
        about: &DocSummaryDto,
        under: Option<AnyElement>,
        words: AnyElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let (t, c) = (self.theme, self.theme.colors);
        div()
            .w_full()
            .max_w(px(COLUMN))
            .mx_auto()
            .flex()
            .flex_col()
            .child(self.render_way(about, cx))
            .child(
                div()
                    .text_size(px(t.size.title + 9.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(about.title.clone()),
            )
            .child(
                div()
                    .mt(Theme::space(1))
                    .mb(Theme::space(if under.is_some() { 5 } else { 3 }))
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .children(under),
            )
            .child(words)
    }
}

impl Render for DocsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, c) = (self.theme, self.theme.colors);
        self.menu.settle(window, cx);
        self.text_menu.settle(window, cx);
        self.mind_the_list();
        self.ask_for_pictures(window, cx);
        // Not from what's over the page, such as a question.
        if std::mem::take(&mut self.refocus) && self.scope.contains_focused(window, cx) {
            window.focus(&self.focus_handle(cx), cx);
        }
        let seeing = self.seeing.as_ref().filter(|_| self.writing.is_none());
        let shown: Vec<AnyElement> = match (&self.writing, &self.inside) {
            _ if seeing.is_some() => {
                let shown = seeing.map(|seeing| self.render_seeing(seeing, cx));
                shown.into_iter().flatten().collect()
            }
            (Some((editor, _)), _) => vec![editor.clone().into_any_element()],
            (None, Some(inside)) => {
                let header = self.render_header_inside(inside, window, cx);
                let body = match inside.part {
                    Part::History => {
                        let rows = self.render_history(inside, window, cx);
                        let label = format!("Versions of {}. {KEYS}", inside.about.title);
                        self.walked(Role::List, label, rows, window, cx)
                    }
                    Part::Newest | Part::Old(_) => match inside.live() {
                        Some(live) => self.render_live(inside, live, window, cx),
                        None => self.render_text(inside, cx),
                    },
                };
                let copies = self.render_copies(cx);
                [header].into_iter().chain(copies).chain([body]).collect()
            }
            (None, None) => {
                let header = self.header().child(self.heading("Docs".into()));
                let list = self.render_list(window, cx);
                let label = format!("Docs of your workspaces. {TREE_KEYS}");
                let list = self.walked(Role::Tree, label, list, window, cx);
                let header = header.into_any_element();
                let copies = self.render_copies(cx);
                [header].into_iter().chain(copies).chain([list]).collect()
            }
        };
        let live = self.inside.as_ref().and_then(Inside::live);
        let live = live.filter(|_| self.writing.is_none());
        let wrong = live.and_then(|live| live.read(cx).went_wrong().cloned());
        let wrong = self.went_wrong.clone().or(wrong).map(|why| {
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
        let not_told = live.and_then(|live| Some((live.clone(), live.read(cx).not_told()?)));
        let not_told = not_told.map(|(live, says)| {
            let hide = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                live.update(cx, |live, cx| live.heard_not_told(cx))
            };
            div()
                .flex_none()
                .px(Theme::space(4))
                .py(Theme::space(1))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(
                    div()
                        .id("doc-not-told")
                        .role(Role::Status)
                        .aria_label(SharedString::from(says.clone()))
                        .flex_1()
                        .min_w_0()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(says),
                )
                .child(
                    icon_button("doc-not-told-hide", Icon::Close, "Hide this", &t)
                        .debug_selector(|| "doc-not-told-hide".to_owned())
                        .on_click(hide),
                )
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
            .on_action(cx.listener(|this, _: &CommentOnDoc, window, cx| {
                if !this.comment(window, cx) {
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
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_clicked))
            // Not into the channel behind it. The text you write in takes its own.
            .on_drop(cx.listener(|_, _: &ExternalPaths, _, cx| {
                let says = "Drop a picture on the text of a page you can write in.";
                cx.emit(DocsAsk::Say(says.into()));
            }))
            .on_action(cx.listener(Self::show_text_menu))
            .children(shown)
            .children(wrong)
            .children(not_told)
            .children(self.render_text_menu(cx))
    }
}
