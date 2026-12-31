//! How the Docs page is drawn.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, Entity, ExternalPaths, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, NavigationDirection, ParentElement as _,
    Pixels, Render, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::docs::DocSummaryDto;

use super::super::here;
use super::super::nameable::Nameable;
use super::super::person::{Wants, is_someone};
use super::super::reader::{COLUMN, Heard, OnHeard};
use super::super::together::Status;
use super::branches::DocAction;
use super::{
    BackInDocs, CloseBranch, CommentOnDoc, CopyFromDoc, DocsAsk, DocsPage, FirstDoc, Inside,
    LIST_CONTEXT, LastDoc, NextDoc, OpenBranch, OpenDoc, PAGE_CONTEXT, Part, PreviousDoc, Together,
};
use crate::call_in_view::{
    Place as CallPlace, ROOM_ABOVE, ROOM_HIGH, ROOM_WIDE, beside_call, redraw_after_this,
};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::thread_summary::{ago, ago_spoken};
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

pub(super) const KEYS: &str = "Up and Down move through the list. Enter opens.";
pub(super) const TREE_KEYS: &str = "Up and Down move through the list. Right shows what’s inside, Left hides \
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
/// Around the column of text.
const AROUND: f32 = 24.0;
/// The least the list of docs is beside your call's picture.
const LIST_LEAST: f32 = 560.0;

impl DocsPage {
    /// How wide the window is, without what your call has of it.
    pub(super) fn wide(&self, window: &Window) -> Pixels {
        let call = match self.call {
            Some(CallPlace::BesidePage) => ROOM_WIDE,
            _ => 0.0,
        };
        window.viewport_size().width - px(call)
    }

    /// Your call's picture is there from now on, or isn't (`call_in_view.rs`).
    pub(crate) fn make_room_for_call(&mut self, place: Option<CallPlace>, cx: &mut Context<Self>) {
        if self.call == place {
            return;
        }
        self.call = place;
        redraw_after_this(cx);
    }

    /// Whether your call's picture has room beside what's open, `wide` with it, such that no
    /// row and no line of text moves up or down when it comes or goes.
    pub(crate) fn has_room_for_call(&self, wide: f32, window: &Window) -> bool {
        // What you write in there has a header of its own.
        if self.writing.is_some() {
            return false;
        }
        let whole = window.viewport_size().width;
        let less = whole - px(ROOM_WIDE);
        if self.seeing.is_none() {
            match &self.inside {
                Some(inside) if matches!(inside.part, Part::History(_)) => {
                    return Self::history_is_as_roomy(less, whole);
                }
                None if self.bin.is_some() => return Self::bin_is_as_roomy(less),
                None => return wide >= ROOM_WIDE + LIST_LEAST,
                Some(_) => {}
            }
        }
        // The column of text keeps its width.
        // Comments beside it are wider with the picture over them than the room is.
        wide >= ROOM_ABOVE + COLUMN + 2.0 * AROUND
    }

    pub(super) fn beside_page(&self) -> bool {
        self.call == Some(CallPlace::BesidePage)
    }

    /// Whether comments stand beside the text, as far as the window goes.
    pub(crate) fn comments_beside(&self, window: &Window, cx: &App) -> bool {
        let inside = self.inside.as_ref();
        let shown = inside.filter(|inside| {
            let live = inside.live();
            matches!(inside.part, Part::Newest)
                && live.is_some_and(|live| live.read(cx).comments_shown().is_some())
        });
        let alone = self.writing.is_none() && self.seeing.is_none();
        alone && shown.is_some() && window.viewport_size().width >= px(BESIDE_FROM)
    }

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
        let wide = window.viewport_size().width;
        let small = wide < px(NAME_FROM);
        // Over a page people type in, what's seldom needed is behind ⋯.
        let more = live.filter(|_| read);
        let more = more.and_then(|_| self.render_more(&inside.about, cx));
        let in_menu = more.is_some();
        let header = self
            .header()
            .child(
                back_to("docs-back", "Docs", Some(keys::BACK.here(cx)), &t)
                    .track_focus(&self.back)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.go_back(window, cx);
                    })),
            )
            .map(|d| match small {
                true => d.child(div().flex_1()),
                false => d
                    .child(way_back::inside(&t))
                    .child(self.heading(inside.about.title.clone().into())),
            });
        let status = live.and_then(|live| self.render_status(live, wide < px(STATUS_FROM), cx));
        let copy = || {
            IconButton::new("docs-copy", Icon::Copy, "Copy as Markdown")
                .build(&t)
                .debug_selector(|| "docs-copy".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.copy_as_markdown(cx)))
        };
        header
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
            .when(live.is_none() && self.may_delete(&inside.about), |d| {
                let about = inside.about.clone();
                d.child(
                    danger_icon_button("docs-delete", Icon::Delete, "Delete the page", &t)
                        .debug_selector(|| "docs-delete".to_owned())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.ask_to_delete(&about, cx)),
                        ),
                )
            })
            .into_any_element()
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
    pub(super) fn walked(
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
            })
            .when(self.inside.is_none() && self.bin.is_none(), |d| {
                d.on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                    let at = this.cursor.and_then(|at| this.find(at));
                    if let Some(id) = at.filter(|d| this.menu_for(d).is_some()).map(|d| d.id) {
                        this.bring_into_sight();
                        this.menu.keyed(id, window, cx);
                        cx.notify();
                    }
                }))
            })
            // The versions of the page that's open.
            .when(self.inside.is_some(), |d| {
                d.on_action(cx.listener(|this, _: &ShowMenu, _, cx| this.show_author(cx)))
            })
            .child(body)
            .into_any_element()
    }

    /// Where a doc stands, over its name: the workspace and what it's in, each to go to.
    fn render_way(&self, about: &DocSummaryDto, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let place = self.place(about.workspace_id);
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

    /// What the pointer does to a text that's read.
    pub(super) fn on_heard(&self, cx: &Context<Self>) -> OnHeard {
        let page = cx.entity().downgrade();
        Rc::new(move |heard, window, cx| {
            let _ = page.update(cx, |this, cx| match heard {
                Heard::Link(text, address) => cx.emit(DocsAsk::OpenLink(text, address)),
                Heard::Name(who, at) => cx.emit(DocsAsk::Person(who, at)),
                Heard::Select(block, event) => {
                    window.focus(&this.reading, cx);
                    this.with_reader(cx, |reader| {
                        reader.select(block, event);
                        Some(())
                    });
                    cx.notify();
                }
                Heard::Right(pressed) => {
                    window.focus(&this.reading, cx);
                    this.with_reader(cx, |reader| {
                        reader.pressed_right(pressed);
                        Some(())
                    });
                }
            });
        })
    }

    /// The text of what's open, with who saved it.
    fn render_text(&self, inside: &Inside, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let text = match &inside.text {
            Remote::Loading => return self.render_loading(),
            Remote::Failed(why) => return self.render_failed(why, cx),
            Remote::Loaded(text) => text,
        };
        let on = self.on_heard(cx);
        let about = &text.doc.summary;
        let people = Nameable::of(&self.client, Some(about.workspace_id), cx);
        let closed = about.closed.then_some(ONLY_SOME);
        let under = div()
            .flex()
            .child("Saved by\u{a0}")
            .child(self.render_who(about, closed, cx));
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
        let (column, under_call) = match self.call {
            Some(CallPlace::AboveComments) => (ROOM_ABOVE, ROOM_HIGH),
            _ => (COMMENTS_WIDE, 0.0),
        };
        match self.wide(window) >= px(BESIDE_FROM) {
            true => both.child(page).child(
                div()
                    .flex_none()
                    .w(px(column))
                    .h_full()
                    .pt(px(under_call))
                    .bg(self.theme.colors.sidebar)
                    .border_l_1()
                    .border_color(line)
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().child(comments)),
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
            .place
            .iter()
            .flat_map(|p| p.open.values().flat_map(|by| &by.people));
        let listed = listed.filter_map(|id| self.known.get(*id)?.avatar);
        let changed = match (&self.inside, &self.writing) {
            (None, None) => self.pictures_in_list(),
            _ => Vec::new(),
        };
        let faces = (inside.map(|picture| (picture, here::IN_HEADER)))
            .chain(listed.map(|picture| (picture, here::IN_LIST)))
            .chain(changed.into_iter().map(|picture| (picture, here::IN_LIST)))
            .chain((self.faces_in_history().into_iter()).map(|picture| (picture, here::IN_LIST)));
        for (picture, size) in faces.collect::<Vec<_>>() {
            (self.images).picture(picture, size, &self.client, &self.rt, cx, |page| {
                &mut page.images
            });
        }
        if self.inside.is_none() && self.writing.is_none() {
            self.ask_for_icon(cx);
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
        let words = says.clone();
        let shown = match narrow {
            true => short.into(),
            false => says.clone(),
        };
        let selector = format!("doc-status: {short}");
        let status = div()
            .id(id)
            .debug_selector(move || selector)
            .role(role)
            .map(|d| match role {
                Role::Label => d.aria_value(words),
                _ => d.aria_label(words),
            })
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
        self.overview_settles(window, cx);
        // Back in the list all of them are asked for.
        if let Some(left) = self.follow_reading().filter(|_| !self.shows_list()) {
            self.reload(left, cx);
        }
        self.mind_the_list(cx);
        self.fit_history(window, cx);
        self.ask_for_pictures(window, cx);
        // Not from what's over the page, such as a question.
        if std::mem::take(&mut self.refocus) && self.scope.contains_focused(window, cx) {
            window.focus(&self.focus_handle(cx), cx);
        }
        let seeing = self.seeing.as_ref().filter(|_| self.writing.is_none());
        // A header of its own above, which stays as wide as it is.
        let mut shown: Vec<AnyElement> = match (&self.writing, &self.inside) {
            _ if seeing.is_some() => {
                let shown = seeing.map(|seeing| self.render_seeing(seeing, cx));
                shown.into_iter().flatten().collect()
            }
            (Some((editor, _)), _) => vec![editor.clone().into_any_element()],
            (None, Some(inside)) => {
                let (header, body) = match (&inside.part, inside.live()) {
                    (Part::History(history), _) => (
                        self.render_history_header(inside, history, window, cx),
                        self.render_history(history, window, cx),
                    ),
                    (Part::Newest, live) => (
                        self.render_header_inside(inside, window, cx),
                        match live {
                            Some(live) => self.render_live(inside, live, window, cx),
                            None => self.render_text(inside, cx),
                        },
                    ),
                };
                let copies = self.render_copies(cx);
                [header].into_iter().chain(copies).chain([body]).collect()
            }
            (None, None) if let Some(bin) = &self.bin => {
                self.render_bin(bin, window, cx).into_iter().collect()
            }
            (None, None) => {
                vec![self.render_overview(cx)]
            }
        };
        // The list and the text you write have their header in them.
        let header = (shown.len() > 1).then(|| shown.remove(0));
        let gives = self.beside_page() && header.is_some();
        let under = beside_call(
            gives,
            div().flex_1().min_h_0().flex().flex_col().children(shown),
        );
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
            .children(header)
            .child(under)
            .children(wrong)
            .children(not_told)
            .children(self.render_text_menu(cx))
    }
}
