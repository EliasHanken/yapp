//! The list of pages: one line each, in the columns of [`crate::ui::list`]. It stands in folders,
//! or by the day pages were changed ("Latest"), and gets shorter as you type what you look for. Over it are
//! the field for that, the choice between the two, and New.
//!
//! What's in it is in [`sections`], what's found in the text of pages in [`in_text`], one row of it
//! in [`row`], New in [`new`], the names of whom a page is only for in [`only_for`], and dragging
//! one in [`carrying`].

mod carrying;
mod in_text;
mod new;
mod only_for;
mod row;
mod sections;

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels, Point, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    container_query, div, point, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_domain::{DocId, WorkspaceId};

pub(super) use self::row::LOCK;
pub(super) use self::sections::Shows;

use self::carrying::{Cargo, Carrying, Over};
use self::in_text::InText;
use self::only_for::OnlyFor;
use self::row::{HERE, ONLY_FOR, WHEN, WHO};
use self::sections::{Entry, Section};
use super::view::{KEYS, TREE_KEYS};
use super::{DocsPage, FindDoc, ForYou, NewDoc, NewDocFolder, OVERVIEW_CONTEXT, Place, RenameDoc};
use crate::call_in_view::{ROOM_WIDE, beside_call};
use crate::docs::{Spot, Whose};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::search::{SelectNext, SelectPrev};
use crate::segmented::{segment, segmented};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::empty_state::empty_state;
use crate::ui::icon_button::{IconButton, icon_button};
use crate::ui::keycap::keycap;
use crate::ui::list::{self, Heights, Held, Room, column_names, group, group_name};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::look::Look;
use crate::ui::menu::ContextMenu;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::tabs::Tabs;
use crate::ui::waiting::loading;
use crate::workspace_icon::{WorkspaceIcon, picture_of};

pub(crate) const FIND_CONTEXT: &str = "FindDoc";

/// How long "3 min" may be wrong.
const EVERY: Duration = Duration::from_secs(30);
const FIELD: f32 = 210.0;
/// A list this wide has room for the field's words beside all else in its header. In one less
/// wide it's a button.
const FIELD_FROM: f32 = 560.0;
/// What a line that couldn't be loaded takes, with its button.
const FAILED: f32 = 44.0;
const UNDER_ALL: f32 = 8.0;
/// Of the community's icon over its pages.
const ICON: f32 = 18.0;
/// What's said where the list is empty is no wider than this.
const EMPTY: f32 = 460.0;

/// What the list of pages keeps besides the pages.
pub(super) struct Overview {
    /// It stands by day, not in folders. Kept on this device, for each community.
    by_day: bool,
    ways: Tabs,
    find: Entity<TextInput>,
    /// What's in that field.
    typed: String,
    /// What's found for that in the text of pages.
    in_text: InText,
    /// In a narrow list the field is there only once it's asked for.
    shows_field: bool,
    new_menu: ContextMenu<()>,
    /// Where something new was said to go, for as long as New's menu is open.
    new_in: Option<Spot>,
    only_for: OnlyFor,
    carrying: Option<Carrying>,
    /// Where a row was pressed last: a drag begins there.
    pressed: Point<Pixels>,
    /// The page that was open at the last draw.
    was_in: Option<(WorkspaceId, DocId)>,
    /// Those you left: the next list says how they were by then.
    left: HashSet<(WorkspaceId, DocId)>,
    /// Something else is shown, and what changes in the lists isn't told.
    pub(super) missed: bool,
    /// The row that was brought into sight last, and in which list.
    shown_at: Option<(DocId, Shows)>,
    /// Draws the times again now and then, while the list is what's shown.
    ticks: Option<Task<()>>,
    _subs: [Subscription; 3],
}

impl Overview {
    pub(super) fn new(
        client: &ClientHandle,
        whose: Whose,
        theme: &Theme,
        cx: &mut Context<DocsPage>,
    ) -> Self {
        let find = cx.new(|cx| {
            let mut input = TextInput::new("Find a page", input_colors(theme), cx);
            input.set_label("Find a page", cx);
            input
        });
        let subs = [
            cx.subscribe(&find, |this: &mut DocsPage, find, _: &Changed, cx| {
                this.overview.typed = find.read(cx).text().trim().to_owned();
                if this.overview.is_finding() {
                    this.cursor = this.walked_docs().first().copied();
                    this.went_there = false;
                }
                this.keep_cursor();
                this.look_in_texts(cx);
                cx.notify();
            }),
            cx.subscribe(&find, |this: &mut DocsPage, _, _: &Submit, cx| {
                if this.overview.is_finding() {
                    this.open_at_keys(cx)
                }
            }),
            cx.subscribe(&find, |this: &mut DocsPage, _, _: &Cancel, cx| {
                if !this.stop_finding(cx) {
                    this.refocus = true;
                    cx.notify();
                }
            }),
        ];
        Overview {
            by_day: whose.is_some_and(|workspace| client.docs_by_day(workspace)),
            ways: Tabs::new(cx),
            find,
            typed: String::new(),
            in_text: InText::default(),
            shows_field: false,
            new_menu: ContextMenu::new(cx),
            new_in: None,
            only_for: OnlyFor::default(),
            carrying: None,
            pressed: Point::default(),
            was_in: None,
            left: HashSet::new(),
            missed: false,
            shown_at: None,
            ticks: None,
            _subs: subs,
        }
    }

    pub(super) fn set_theme(&self, theme: &Theme, cx: &mut App) {
        let colors = input_colors(theme);
        self.find
            .update(cx, |input, cx| input.set_colors(colors, cx));
    }

    /// The list that was to say how pages of `workspace` were when you left them didn't come. A
    /// later one doesn't say that: more may have changed since.
    pub(super) fn forget_left(&mut self, workspace: WorkspaceId) {
        self.left.retain(|(of, _)| *of != workspace);
    }

    fn is_finding(&self) -> bool {
        !self.typed.is_empty()
    }
}

impl DocsPage {
    /// Call with each draw, for the menu of New.
    pub(super) fn overview_settles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overview.new_menu.settle(window, cx);
    }

    /// The whole list again, with the keys in it. Whether something was typed or asked for.
    pub(super) fn stop_finding(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.overview.is_finding() && !self.overview.shows_field {
            return false;
        }
        self.overview.shows_field = false;
        self.overview.typed.clear();
        self.overview.in_text = InText::default();
        self.overview
            .find
            .update(cx, |input, cx| input.set_text("", cx));
        self.keep_cursor();
        self.refocus = true;
        cx.notify();
        true
    }

    /// Before a key of the list does what it's for: a menu that's open would stay over it.
    pub(super) fn close_list_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu.close(window, cx);
        self.overview.new_menu.close(window, cx);
        self.overview.new_in = None;
    }

    /// The list stands in folders, all of it: only there is a folder in its place.
    pub(super) fn show_folders(&mut self, cx: &mut Context<Self>) {
        self.stop_finding(cx);
        if self.overview.by_day {
            self.show_by_day(false, cx);
        }
    }

    fn start_finding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_list_menus(window, cx);
        self.overview.shows_field = true;
        let find = self.overview.find.clone();
        window.focus(&find.focus_handle(cx), cx);
        find.update(cx, |input, cx| input.select_everything(window, cx));
        cx.notify();
    }

    pub(super) fn show_by_day(&mut self, by_day: bool, cx: &mut Context<Self>) {
        self.overview.by_day = by_day;
        let place = self.place.as_ref();
        let kept = place.map_or(Ok(()), |p| self.client.keep_docs_by_day(p.id, by_day));
        if let Err(e) = kept {
            log::warn!("keeping how the pages are listed: {e}");
        }
        self.keep_cursor();
        cx.notify();
    }

    /// The list came: a page you're in, or left just now, is read as it is.
    pub(super) fn heard_list(&mut self) {
        let Some(place) = &self.place else { return };
        let open = self.inside.as_ref().map(|inside| inside.about.id);
        let overview = &mut self.overview;
        let mut reads = self.everywhere.reads.borrow_mut();
        let mut changed = reads.meet(place.id, place.docs());
        for doc in place.docs() {
            if overview.left.contains(&(place.id, doc.id)) || Some(doc.id) == open {
                changed |= reads.read(doc);
            }
        }
        overview.forget_left(place.id);
        drop(reads);
        if changed {
            self.keep_reads();
        }
    }

    fn keep_reads(&self) {
        if let Err(e) = self.client.keep_doc_reads(&self.everywhere.reads.borrow()) {
            log::warn!("keeping which pages you've read: {e}");
        }
    }

    /// See which page is open now. The workspace of one that was left: it may have changed while
    /// you were in it, so that list is to be asked for again.
    pub(super) fn follow_reading(&mut self) -> Option<WorkspaceId> {
        let now = self.inside.as_ref();
        let now = now.map(|inside| (inside.about.workspace_id, inside.about.id));
        let before = std::mem::replace(&mut self.overview.was_in, now);
        if before == now {
            return None;
        }
        if let Some((_, doc)) = now
            && let Some(about) = self.find(doc).cloned()
            && self.everywhere.reads.borrow_mut().read(&about)
        {
            self.keep_reads();
        }
        let left = before?;
        self.overview.left.insert(left);
        Some(left.0)
    }

    /// Draw it again now and then, as "3 min" doesn't stay right.
    pub(super) fn keep_time(&mut self, shows_list: bool, cx: &mut Context<Self>) {
        if !shows_list {
            self.overview.ticks = None;
        } else if self.overview.ticks.is_none() {
            self.overview.ticks = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(EVERY).await;
                    crate::wake::rings();
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            }));
        }
    }

    /// Have the pictures in the list made: who changed what, and the community's icon.
    pub(super) fn pictures_in_list(&self) -> Vec<yapp_domain::ProfileImageId> {
        let docs = self.place.iter().flat_map(Place::docs);
        let mut faces: Vec<_> = docs
            .filter_map(|d| d.changed_by.as_ref().or(d.authors.first())?.avatar)
            .collect();
        faces.sort();
        faces.dedup();
        faces
    }

    fn icon_of(&self, place: &Place) -> WorkspaceIcon {
        let look = self.client.look_for_you(place.id);
        let picture = picture_of(&look).and_then(|id| self.images.ready_picture(id, ICON));
        WorkspaceIcon::of(place.id, &place.name, &look, picture)
    }

    pub(super) fn ask_for_icon(&mut self, cx: &mut Context<Self>) {
        let look = self.place.as_ref().map(|p| self.client.look_for_you(p.id));
        if let Some(id) = look.and_then(|look| picture_of(&look)) {
            (self.images).picture(id, ICON, &self.client, &self.rt, cx, |page| {
                &mut page.images
            });
        }
    }

    /// The list with what's over it, as wide as it's given.
    pub(super) fn render_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let drawn = container_query(cx.processor(|this, room: gpui::Size<Pixels>, window, cx| {
            // Its header stays as wide as it is beside your call's picture.
            let call = if this.beside_page() { ROOM_WIDE } else { 0.0 };
            let less = Room::of(room.width - px(call));
            this.render_overview_in(room.width, less, window, cx)
        }));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(drawn.absolute().inset_0())
            .into_any_element()
    }

    fn render_overview_in(
        &mut self,
        wide: Pixels,
        less: Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let name = self.place.as_ref().map_or("", |p| &p.name);
        let shows = self.shows();
        let is_empty = self.walked_docs().is_empty();
        let (role, label) = match shows {
            Shows::Folders => (Role::Tree, format!("Docs of {name}. {TREE_KEYS}")),
            Shows::ByDay => (Role::List, format!("Pages by when they changed. {KEYS}")),
            Shows::Found => (Role::ListBox, format!("Found. {KEYS}")),
        };
        let names =
            (!is_empty).then(|| column_names("Name", &[HERE, WHO, WHEN, ONLY_FOR], less, &t));
        let body = self.render_body(less, cx);
        let list = self.walked(role, label, body, window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(OVERVIEW_CONTEXT)
            .on_action(cx.listener(|this, _: &FindDoc, window, cx| this.start_finding(window, cx)))
            .on_action(cx.listener(|this, _: &NewDoc, window, cx| {
                this.new_by_key(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewDocFolder, window, cx| {
                this.new_by_key(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RenameDoc, window, cx| {
                this.rename_at_keys(window, cx);
            }))
            .child(self.render_top(wide, window, cx))
            .child(beside_call(
                self.beside_page(),
                (div().flex_1().min_h_0().flex().flex_col())
                    .children(self.render_copies(cx))
                    .children(names.flatten())
                    .child(list),
            ))
            .into_any_element()
    }

    /// The name of the page, after the way back if you came from For you. Then the field, folders or
    /// latest, the bin, and New.
    fn render_top(&self, wide: Pixels, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let has_way = self.for_you != ForYou::No;
        let room = Room::of(wide);
        // The way back takes the room of the field.
        let narrow = match room {
            Room::Narrow => true,
            Room::Middle => has_way || wide < px(FIELD_FROM),
            Room::Wide => false,
        };
        let has_field = !narrow || self.overview.is_finding() || self.overview.shows_field;
        let top = self.header().gap(Theme::space(2));
        let top = top.children(has_way.then(|| self.render_way_out(narrow && has_field, cx)));
        let top = match (narrow, has_field) {
            (false, _) => top
                .when(!has_way, |d| {
                    d.child(self.heading("Docs".into()).flex_none())
                        .child(div().flex_1())
                })
                .child(self.render_field(window, cx).w(px(FIELD)).min_w(px(96.0)))
                .child(self.render_ways(window, cx)),
            (true, true) => top.child(self.render_field(window, cx).flex_1().min_w_0()),
            (true, false) => top
                .when(!has_way, |d| d.child(self.heading("Docs".into())))
                .child(self.render_find_button(cx))
                .child(self.render_latest_button(cx)),
        };
        // With the field in the way there's no room for it in a narrow one, as for the choice.
        let bin = (!narrow || !has_field).then(|| self.render_way_to_bin(room, cx));
        top.children(bin.flatten())
            .children(self.render_new(room, cx))
            .into_any_element()
    }

    fn render_find_button(&self, cx: &mut Context<Self>) -> AnyElement {
        IconButton::new("docs-find-button", Icon::Search, "Find a page")
            .shortcut(keys::FIND_DOC.shown())
            .build(&self.theme)
            .on_click(cx.listener(|this, _, window, cx| this.start_finding(window, cx)))
            .into_any_element()
    }

    fn render_latest_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let by_day = self.overview.by_day;
        IconButton::new("docs-latest-button", Icon::Pending, "Latest first")
            .look(Look::open(by_day))
            .build(&self.theme)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_by_day(!by_day, cx);
                window.focus(&this.rows, cx);
            }))
            .into_any_element()
    }

    /// In folders, or the latest first: one Tab stop, ← and → choose.
    fn render_ways(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, by_day) = (self.theme, self.overview.by_day);
        let ways = &self.overview.ways;
        let choices = [("docs-folders", "Folders"), ("docs-latest", "Latest")];
        let choices = choices.into_iter().enumerate().map(|(ix, (id, label))| {
            let latest = ix == 1;
            let choice = segment(id, label, by_day == latest, &t)
                .debug_selector(move || id.to_owned())
                .tab_stop(false)
                .flex_none()
                .h_full()
                .py_0()
                .items_center()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_by_day(latest, cx);
                    // On with the keys from there: the arrows, and the list's own shortcuts.
                    window.focus(&this.rows, cx);
                }));
            ways.radio(choice.relative(), by_day == latest, window, &t)
        });
        let choices: Vec<_> = choices.collect();
        let page = cx.entity().downgrade();
        let row = segmented("docs-ways", "How the pages are listed", &t);
        let row = row.flex_none().h(px(t.layout.icon_button));
        ways.row(row, usize::from(by_day), 2, window, move |ix, _, cx| {
            let _ = page.update(cx, |this, cx| this.show_by_day(ix == 1, cx));
        })
        .children(choices)
        .into_any_element()
    }

    fn render_field(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (t, c) = (self.theme, self.theme.colors);
        let find = self.overview.find.clone();
        let has_keys = find.focus_handle(cx).is_focused(window);
        let can_clear = !find.read(cx).text().is_empty();
        let clear = icon_button("docs-find-clear", Icon::Close, "Show the whole list", &t)
            .size(px(20.0))
            .on_click(cx.listener(|this, _, window, cx| {
                this.stop_finding(cx);
                window.focus(&this.rows, cx);
            }));
        let end = match can_clear {
            true => clear.into_any_element(),
            false => keycap(keys::FIND_DOC.shown(), &t).into_any_element(),
        };
        div()
            .id("docs-find")
            .debug_selector(|| "docs-find".to_owned())
            .key_context(FIND_CONTEXT)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(|at, _| at + 1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                this.step(|at, _| at.saturating_sub(1), cx)
            }))
            .h(px(t.layout.icon_button))
            .px(Theme::space(2))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(if has_keys { c.focus_ring } else { c.line })
            .bg(c.bg)
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(icon(Icon::Search, 14.0, c.muted).flex_none())
            .child(div().flex_1().min_w_0().child(find))
            .child(end)
    }

    /// The rows, or why there are none.
    fn render_body(&mut self, room: Room, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if let Some(Remote::Failed(why)) = self.place.as_ref().map(|p| &p.docs) {
            let again = retry_button("docs-retry-all", &t)
                .debug_selector(|| "docs-retry-all".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.retry(cx)));
            return load_failed(why.clone(), again, &t).into_any_element();
        }
        let place = self.place.as_ref();
        if place.is_none_or(|p| p.docs.loaded().is_some() && p.docs().is_empty()) {
            return self.render_nothing_yet(cx);
        }
        // One that's still to come, or couldn't be had, is in it too.
        if self.sections(OffsetDateTime::now_utc()).is_empty() {
            let says = SharedString::from(match self.shows() {
                Shows::Found if self.looked_in_texts() => {
                    let typed = &self.overview.typed;
                    format!("No page has “{typed}” in its name or its text.")
                }
                Shows::Found => format!("No page is called “{}”.", self.overview.typed),
                _ => "No pages yet, only folders.".to_owned(),
            });
            return div()
                .id("docs-none-found")
                .role(Role::Status)
                .aria_label(says.clone())
                .p(Theme::space(4))
                .text_color(t.colors.muted)
                .child(says)
                .into_any_element();
        }
        let rows = container_query(cx.processor(
            move |this, size: gpui::Size<Pixels>, window, cx| {
                this.render_rows(room, size.height, window, cx)
            },
        ));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows.absolute().inset_0())
            .into_any_element()
    }

    /// The rows in sight of a list that's `high`, and empty space for the rest.
    fn render_rows(
        &mut self,
        room: Room,
        high: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, now) = (self.theme, OffsetDateTime::now_utc());
        if self.list_got_keys(window) {
            self.bring_into_sight();
        }
        self.bring_cursor(f32::from(high), now);
        self.frame_under_carried(cx);
        self.menu.to_be_drawn();
        cx.defer_in(window, |this, window, cx| {
            // Its row went out of sight, and it with it.
            if this.menu.close_unseen(window, cx) {
                // The keys come back to the list, which stays where it was scrolled to.
                this.list_had_keys = true;
                cx.notify();
            }
        });
        let sections = self.sections(now);
        let heights = heights(&sections);
        let down = -f32::from(self.list_scroll.offset().y);
        let seen = heights.in_sight(down, f32::from(high));
        let cargo = self.cargo();
        let mut at = 0;
        let mut drawn = Vec::with_capacity(sections.len());
        for (nth, section) in sections.iter().enumerate() {
            let rows = at + 1..at + 1 + section.entries.len();
            let (from, to) = (
                seen.start.clamp(rows.start, rows.end),
                seen.end.clamp(rows.start, rows.end),
            );
            let entries = &section.entries[from - rows.start..to - rows.start];
            let entries: Vec<AnyElement> = entries
                .iter()
                .map(|entry| {
                    self.render_entry((nth, entry), (room, cargo.as_ref()), now, window, cx)
                })
                .collect();
            let space = |rows: std::ops::Range<usize>| div().flex_none().h(px(heights.of(rows)));
            let place = self.place.as_ref().filter(|_| section.is_top);
            let icon = place.map(|place| self.icon_of(place).render(ICON).into_any_element());
            let name = group_name(icon, section.name.clone(), section.count, &t);
            let name = match &cargo {
                Some(cargo) if section.is_top => {
                    self.as_landing(name.into_any_element(), cargo, Over::Top)
                }
                _ => name.into_any_element(),
            };
            let selector = format!("docs-top-{}", section.name);
            drawn.push(
                group(("docs-section", nth), section.name.clone())
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(move || selector)
                            .child(name),
                    )
                    .child(space(rows.start..from))
                    .children(entries)
                    .child(space(to..rows.end)),
            );
            at = rows.end;
        }
        let hint = (self.shows() == Shows::Found).then(|| {
            div()
                .flex_none()
                .px(Theme::space(2))
                .py(Theme::space(3))
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child("↑ ↓ to choose, ↵ to open, Esc to get the whole list back")
        });
        self.takes_carried(self.scrolling("docs-scroll"), cx)
            .px(Theme::space(2))
            .children(drawn)
            .children(hint)
            .children(self.called_off_by_a_press(cx))
            .child(div().flex_none().h(px(UNDER_ALL)))
            .scrolls_with(&self.list_scroll, &t)
            .into_any_element()
    }

    /// The row the keys are on is scrolled to at the next draw, also if they were there before.
    pub(super) fn bring_into_sight(&mut self) {
        self.overview.shown_at = None;
    }

    /// Scroll to the row the keys went to.
    fn bring_cursor(&mut self, high: f32, now: OffsetDateTime) {
        let Some(at) = self.cursor.map(|doc| (doc, self.shows())) else {
            return;
        };
        if self.overview.shown_at == Some(at) {
            return;
        }
        let sections = self.sections(now);
        let mut before = 0;
        let row = sections.iter().find_map(|section| {
            let mut entries = section.entries.iter();
            let is_it = |entry: &Entry| matches!(entry, Entry::Doc(d) if d.doc.id == at.0);
            let ix = entries.position(is_it);
            let first = before;
            before += 1 + section.entries.len();
            // The first of them is shown with their name over it.
            ix.map(|ix| match ix {
                0 => first..first + 2,
                ix => first + 1 + ix..first + 2 + ix,
            })
        });
        let Some(row) = row else { return };
        let down = -f32::from(self.list_scroll.offset().y);
        let to = heights(&sections).to_show(row, down, high);
        if let Some(to) = to {
            self.list_scroll.set_offset(point(px(0.0), px(-to)));
        }
        self.overview.shown_at = Some(at);
    }

    fn render_entry(
        &self,
        // Of which section it is, the first being 0.
        (section, entry): (usize, &Entry),
        (room, cargo): (Room, Option<&Cargo>),
        now: OffsetDateTime,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let line = div()
            .flex_none()
            .h(px(list::ROW))
            .px(Theme::space(2))
            .flex()
            .items_center();
        match entry {
            // By its section, so that two on their way at once would be told apart.
            Entry::Coming => (line.id(("docs-coming", section)))
                .child(loading("Loading…", &t))
                .into_any_element(),
            Entry::Quiet(words) => {
                (line.text_color(t.colors.muted).child(*words)).into_any_element()
            }
            Entry::Said(words) => (line.id("docs-found-says"))
                .role(Role::Status)
                .aria_label(*words)
                .text_color(t.colors.muted)
                .child(div().min_w_0().truncate().child(*words))
                .into_any_element(),
            Entry::Failed(why) => line
                .h(px(FAILED))
                .gap(Theme::space(3))
                .child(problem((*why).to_owned(), &t).id("docs-problem"))
                .child(
                    retry_button("docs-retry", &t)
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                )
                .into_any_element(),
            Entry::NotSearched(why) => line
                .h(px(FAILED))
                .gap(Theme::space(3))
                .child(problem((*why).to_owned(), &t).id("docs-search-problem"))
                .child(
                    retry_button("docs-search-again", &t)
                        .debug_selector(|| "docs-search-again".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            // The button goes away: the keys are where the words are.
                            window.focus(&this.overview.find.focus_handle(cx), cx);
                            this.look_in_texts_again(cx);
                        })),
                )
                .into_any_element(),
            Entry::Doc(listed) => {
                let find = self.overview.find.focus_handle(cx);
                let finds = self.shows() == Shows::Found && find.is_focused(window);
                let has_keys = self.rows.is_focused(window) || finds;
                let is_at = self.cursor == Some(listed.doc.id);
                let held = match self.menu.target() {
                    // The keys are in its menu, and this is the row that's about.
                    Some(id) if *id == listed.doc.id => Held::Keys { frame: false },
                    _ => Held::of(is_at, has_keys, window),
                };
                let row = self.render_listed(listed, (room, held), now, cx);
                let row = self.picks_up(row, listed, cx).into_any_element();
                match cargo {
                    Some(cargo) => self.as_landing(row, cargo, Over::Doc(listed.doc.id)),
                    None => row,
                }
            }
        }
    }

    /// The community has no page.
    fn render_nothing_yet(&self, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let Some(spot) = self.new_goes() else {
            let title = "No docs yet";
            let hint = "When someone writes one, you find it here.";
            return empty_state(Icon::Book, title, Some(hint.into()), &t)
                .id("docs-none")
                .role(Role::Status)
                .aria_label(title)
                .into_any_element();
        };
        let title = "Nothing written yet";
        let place = self.place(spot.workspace);
        // Where every member writes, only some may say otherwise.
        let can = match place.and_then(Place::manages) {
            None => "can read them, unless you say otherwise",
            Some(true) => "can read and change them, unless you say otherwise",
            Some(false) => "can read and change them",
        };
        let about = SharedString::from(format!(
            "Pages stay when the chat has moved on. Everyone in {} {can}.",
            spot.name
        ));
        let blank = button_row("docs-blank", &t)
            .aria_label("Blank page, start from nothing")
            .on_click(cx.listener(|this, _, window, cx| this.new_page(None, window, cx)))
            .child(icon(Icon::File, t.layout.icon, c.muted).flex_none())
            .child(div().font_weight(FontWeight::MEDIUM).child("Blank page"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(c.muted)
                    .child("Start from nothing"),
            )
            .child(keycap(keys::NEW_DOC.shown(), &t));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(Theme::space(4))
            .child(
                div()
                    .w_full()
                    .max_w(px(EMPTY))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("docs-nothing-yet")
                            .role(Role::Heading)
                            .aria_label(title)
                            .text_size(px(t.size.title))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("docs-nothing-yet-about")
                            .role(Role::Note)
                            .aria_label(about.clone())
                            .mt(Theme::space(1))
                            .mb(Theme::space(4))
                            .text_color(c.muted)
                            .child(about),
                    )
                    .child(blank),
            )
            .into_any_element()
    }

    /// F2: another name for what the keys are on.
    fn rename_at_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_list_menus(window, cx);
        let doc = self.cursor.and_then(|at| self.find(at));
        if let Some(doc) = doc.filter(|d| self.may_change(d)).cloned() {
            self.ask_for_name(doc, cx);
        }
    }
}

/// A line that is a button, between two hairlines.
fn button_row(id: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .map(crate::ui::focus::reachable)
        .h(px(list::GROUP + 8.0))
        .px(Theme::space(2))
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .border_y_1()
        .border_color(c.line)
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
}

/// How high everything is, each section's name before its rows.
fn heights(sections: &[Section]) -> Heights {
    let of = |entry: &Entry| match entry {
        Entry::Failed(..) | Entry::NotSearched(..) => FAILED,
        Entry::Doc(listed) if listed.piece.is_some() => list::TWO_LINES,
        Entry::Quiet(_) | Entry::Coming | Entry::Said(_) | Entry::Doc(_) => list::ROW,
    };
    Heights::new(
        sections
            .iter()
            .flat_map(|section| std::iter::once(list::GROUP).chain(section.entries.iter().map(of))),
    )
}
