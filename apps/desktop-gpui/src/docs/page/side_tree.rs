//! The pages beside the one that's open (#965): the tree they stand in, at the left under the
//! header, with the open one in sight and marked. What's opened in it is what's opened in the list.
//!
//! You hide it and have it back with the button that's first in the header, and that's kept on
//! this device. It stands there only where the text has room beside it ([`has_room`]): comments and
//! your call's picture go first. Elsewhere the button lays it over the page, until you chose one,
//! press beside it, or the keys go on.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Pixels, Role, ScrollHandle, SharedString,
    Size, StatefulInteractiveElement as _, Styled as _, Window, container_query, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::DocId;
use yapp_protocol::docs::DocSummaryDto;

use super::super::reader::COLUMN;
use super::super::tree::{self, Line, Within};
use super::branches::DocAction;
use super::view::{AROUND, COMMENTS_WIDE, TREE_KEYS};
use super::{
    CloseBranch, DocsPage, FirstDoc, LIST_CONTEXT, LastDoc, NextDoc, OVERVIEW_CONTEXT, OpenBranch,
    OpenDoc, Part, Place, PreviousDoc, RenameDoc,
};
use crate::call_in_view::{Place as CallPlace, ROOM_ABOVE, ROOM_WIDE};
use crate::docs::is_folder;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::sidebar::Sits;
use crate::small_moves::{just_now, sliding_over, time};
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::list::{self, AFTER_LEAD, Heights, Held, ListRow, Room};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::look::Look;
use crate::ui::menu::{ContextMenu, MenuEvent, ShowMenu};
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::ui_font::{ui_font, width_of};

/// How wide it is.
const WIDE: f32 = 240.0;
/// The least the text keeps beside it.
const TEXT_LEAST: f32 = 520.0;
/// Over its first row and under its last.
const ENDS: f32 = 8.0;
/// What a row has besides its name: the space around it, the arrow's place, and the icon.
const NOT_NAME: f32 = 2.0 * 16.0 + 1.0 + 22.0 + AFTER_LEAD;
/// Each level is so much further in.
const STEP: f32 = 12.0;
const DOT: f32 = 6.0;

/// What stands beside the text at its right.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Beside {
    Comments,
    Call,
}

/// Whether it has room in a page `room` wide, with `beside` the text already.
///
/// Alone with the text it leaves that [`TEXT_LEAST`]. With comments or your call's picture there
/// too the text has to keep its whole column: that picture comes by itself, and no line may move
/// up or down for it (`DocsPage::has_room_for_call`).
fn has_room(room: f32, beside: Option<Beside>) -> bool {
    let left = room - WIDE - 2.0 * AROUND;
    match beside {
        None => left >= TEXT_LEAST,
        Some(Beside::Comments) => left >= COMMENTS_WIDE.max(ROOM_ABOVE) + COLUMN,
        Some(Beside::Call) => left >= ROOM_WIDE + COLUMN,
    }
}

/// It lies over the page.
struct Over {
    since: Instant,
    /// The button was pressed with the keys, and gets them back.
    by_keys: bool,
}

pub(super) struct SideTree {
    /// How wide the page is, as the shell says.
    room: f32,
    over: Option<Over>,
    /// It's there, as of the last draw.
    pub(super) is_shown: bool,
    button: FocusHandle,
    rows: FocusHandle,
    had_keys: bool,
    cursor: Option<DocId>,
    scroll: ScrollHandle,
    /// Scrolled to at the next draw, if it isn't in sight.
    to_show: Option<DocId>,
    /// The open page was in sight at the last draw.
    sees_open: bool,
    menu: ContextMenu<DocId>,
    /// A dialog may have been asked for from here: the keys come back here after it, and not to the
    /// page.
    asked: bool,
}

impl SideTree {
    pub(super) fn new(cx: &mut App) -> Self {
        SideTree {
            room: 0.0,
            over: None,
            is_shown: false,
            button: cx.focus_handle().tab_stop(true),
            rows: cx.focus_handle().tab_stop(true),
            had_keys: false,
            cursor: None,
            scroll: ScrollHandle::new(),
            to_show: None,
            sees_open: false,
            menu: ContextMenu::new(cx),
            asked: false,
        }
    }

    /// `doc` was opened, or made: the keys are on it from now on, and it's in sight.
    pub(super) fn goes_to(&mut self, doc: DocId) {
        (self.cursor, self.to_show) = (Some(doc), Some(doc));
    }

    /// Something else is shown.
    pub(super) fn chose(&mut self) {
        (self.over, self.asked) = (None, false);
    }

    /// The list came. The `open` page may stand elsewhere in it: it stays in sight if it was, or
    /// comes into it if it `moved`.
    pub(super) fn heard(&mut self, open: DocId, moved: bool) {
        if moved || self.sees_open {
            self.to_show = Some(open);
        }
    }
}

/// A key that walks the tree.
#[derive(Clone, Copy)]
enum Walk {
    Up,
    Down,
    First,
    Last,
    In,
    Out,
}

impl DocsPage {
    /// The page has this much room from now on.
    pub(crate) fn is_as_wide(&mut self, room: f32, cx: &mut Context<Self>) {
        if self.side.room != room {
            self.side.room = room;
            crate::call_in_view::redraw_after_this(cx);
        }
    }

    /// Where the tree is; `None` where there's none: over the list, in a page's history, over your
    /// copy of it, and while something is written apart.
    fn tree_is(&self, window: &Window, cx: &App) -> Option<Sits> {
        let inside = self.inside.as_ref()?;
        let is_page = matches!(inside.part, Part::Newest) && self.place.is_some();
        if !is_page || self.writing.is_some() || self.seeing.is_some() {
            return None;
        }
        let hidden = self.everywhere.hides_tree.get();
        Some(match self.tree_fits(window, cx) {
            true if !hidden => Sits::Beside,
            _ if self.side.over.is_some() => Sits::Over,
            _ => Sits::Away,
        })
    }

    fn tree_fits(&self, window: &Window, cx: &App) -> bool {
        let beside = match self.call {
            Some(CallPlace::BesidePage) => Some(Beside::Call),
            _ => (self.comments_beside(window, cx)).then_some(Beside::Comments),
        };
        has_room(self.side.room, beside)
    }

    /// Before each draw: over the page it goes once the keys are elsewhere, and they're never left
    /// in it when it does.
    pub(super) fn settle_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.side.menu.settle(window, cx);
        let side = &self.side;
        let on_button = side.button.is_focused(window);
        let in_it = side.rows.is_focused(window) || side.menu.target().is_some();
        if !(on_button || in_it) || self.tree_is(window, cx) != Some(Sits::Over) {
            self.side.over = None;
        }
        let is_shown = matches!(self.tree_is(window, cx), Some(Sits::Beside | Sits::Over));
        let was_shown = std::mem::replace(&mut self.side.is_shown, is_shown);
        if is_shown && !was_shown {
            let open = self.inside.as_ref().map(|inside| inside.about.id);
            (self.side.cursor, self.side.to_show) = (open, open);
        }
        let has_keys = self.side.rows.is_focused(window);
        let page = self.focus_handle(cx);
        if !is_shown && has_keys {
            window.focus(&page, cx);
        }
        // No dialog came, or it's closed.
        let is_back = page.is_focused(window);
        if self.side.asked && (!is_shown || has_keys || is_back) {
            self.side.asked = false;
            if is_shown && is_back {
                window.focus(&self.side.rows, cx);
            }
        }
    }

    /// The keys go from it to the page, and from over the page it goes away. Whether they were in
    /// it.
    pub(super) fn leave_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let over = self.side.over.take();
        if over.is_none() && !self.side.rows.is_focused(window) {
            return false;
        }
        let keys = match over {
            Some(Over { by_keys: true, .. }) => self.side.button.clone(),
            _ => self.focus_handle(cx),
        };
        window.focus(&keys, cx);
        cx.notify();
        true
    }

    fn press_tree_button(
        &mut self,
        press: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sits = self.tree_is(window, cx);
        if self.tree_fits(window, cx) {
            let hidden = sits == Some(Sits::Beside);
            self.everywhere.hides_tree.set(hidden);
            if let Err(e) = self.client.keep_docs_tree_hidden(hidden) {
                log::warn!("keeping whether the pages are hidden: {e}");
            }
        } else if sits == Some(Sits::Over) {
            self.leave_tree(window, cx);
        } else {
            self.side.over = Some(Over {
                since: time(),
                by_keys: press.is_keyboard(),
            });
            window.focus(&self.side.rows, cx);
        }
        cx.notify();
    }

    /// First in the header of an open page.
    pub(super) fn render_tree_button(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_shown = self.tree_is(window, cx)? != Sits::Away;
        let does = match is_shown {
            true => "Hide the pages",
            false => "Show the pages",
        };
        let button = IconButton::new("docs-tree-button", Icon::Tree, does)
            .look(Look::open(is_shown))
            .build(&self.theme)
            .debug_selector(|| "docs-tree-button".to_owned())
            .track_focus(&self.side.button)
            .on_click(cx.listener(Self::press_tree_button));
        Some(button.into_any_element())
    }

    /// What's under the header, `page`, with the tree beside it or over it.
    pub(super) fn beside_tree(
        &self,
        page: gpui::Div,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let around = |page: gpui::Div| div().relative().flex_1().min_h_0().flex().child(page);
        match (self.tree_is(window, cx), &self.side.over) {
            (Some(Sits::Beside), _) => {
                let tree = self.render_tree(cx);
                (div().flex_1().min_h_0().flex())
                    .child(tree)
                    .child(page.min_w_0())
            }
            (Some(Sits::Over), Some(over)) => {
                let beside = div()
                    .debug_selector(|| "docs-tree-scrim".to_owned())
                    .absolute()
                    .inset_0()
                    .bg(self.theme.colors.scrim)
                    .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                        this.leave_tree(window, cx);
                        // What's under it would take the keys now.
                        window.prevent_default();
                    }));
                let tree = div().h_full().occlude().shadow_lg();
                let tree = tree.child(self.render_tree(cx));
                around(page.min_w_0()).child(
                    (div().absolute().inset_0().overflow_hidden().occlude())
                        .child(beside)
                        .child(sliding_over(tree, just_now(over.since))),
                )
            }
            _ => page,
        }
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let place = self.place.as_ref();
        let body = match place.map(|p| &p.docs) {
            Some(Remote::Failed(why)) => {
                let again = retry_button("docs-tree-retry", &t)
                    .on_click(cx.listener(|this, _, _, cx| this.load_place(cx)));
                load_failed(why.clone(), again, &t).into_any_element()
            }
            Some(Remote::Loaded(_)) => {
                let rows = cx.processor(|this, size: Size<Pixels>, window, cx| {
                    this.render_branches(f32::from(size.height), window, cx)
                });
                (container_query(rows).absolute().inset_0()).into_any_element()
            }
            _ => self.render_loading(),
        };
        let name = place.map_or("", |p| &p.name);
        let tree = div()
            .id("docs-tree")
            .debug_selector(|| "docs-tree".to_owned())
            .role(Role::Tree)
            .aria_label(SharedString::from(format!("Pages of {name}. {TREE_KEYS}")))
            .key_context(LIST_CONTEXT)
            .track_focus(&self.side.rows)
            .relative()
            .flex_none()
            .w(px(WIDE))
            .h_full()
            .bg(c.bg)
            .border_r_1()
            .border_color(c.line)
            .on_action(walks::<PreviousDoc>(Walk::Up, cx))
            .on_action(walks::<NextDoc>(Walk::Down, cx))
            .on_action(walks::<FirstDoc>(Walk::First, cx))
            .on_action(walks::<LastDoc>(Walk::Last, cx))
            .on_action(walks::<OpenBranch>(Walk::In, cx))
            .on_action(walks::<CloseBranch>(Walk::Out, cx))
            .on_action(cx.listener(|this, _: &OpenDoc, _, cx| {
                match this.at_in_tree().cloned() {
                    Some(doc) => this.press_in_tree(doc, cx),
                    // There's only a button in it.
                    None => cx.propagate(),
                }
            }))
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                let at = this.at_in_tree().filter(|doc| this.menu_for(doc).is_some());
                if let Some(id) = at.map(|doc| doc.id) {
                    this.side.goes_to(id);
                    this.side.menu.keyed(id, window, cx);
                    cx.notify();
                }
            }))
            .child(body);
        // The keys of the list that are about one of its rows.
        div()
            .flex_none()
            .h_full()
            .key_context(OVERVIEW_CONTEXT)
            .on_action(cx.listener(|this, _: &RenameDoc, _, cx| {
                let at = this.at_in_tree().filter(|doc| this.may_change(doc));
                if let Some(doc) = at.cloned() {
                    this.side.asked = true;
                    this.ask_for_name(doc, cx);
                }
            }))
            .child(tree)
            .into_any_element()
    }

    /// Which of `lines` the keys are on: where they went, else the open page, or what that's in.
    fn keys_in(&self, lines: &[Line]) -> Option<usize> {
        let place = |doc: DocId| lines.iter().position(|line| line.doc.id == doc);
        let at = self.side.cursor.and_then(place);
        at.or_else(|| self.marked_in(lines).and_then(place))
            .or((!lines.is_empty()).then_some(0))
    }

    fn at_in_tree(&self) -> Option<&DocSummaryDto> {
        let lines: Vec<Line> = self.lines().collect();
        self.keys_in(&lines).map(|at| lines[at].doc)
    }

    /// The open page in `lines`, or while that isn't shown, the closest there is around it.
    fn marked_in(&self, lines: &[Line]) -> Option<DocId> {
        let open = self.find(self.inside.as_ref()?.about.id)?;
        let way = self.way_to(open).into_iter().chain([open]);
        let mut way: Vec<DocId> = way.map(|doc| doc.id).collect();
        way.reverse();
        (way.into_iter()).find(|id| lines.iter().any(|line| line.doc.id == *id))
    }

    fn walk_tree(&mut self, walk: Walk, cx: &mut Context<Self>) {
        let lines: Vec<Line> = self.lines().collect();
        let Some(at) = self.keys_in(&lines) else {
            return;
        };
        let (line, last) = (&lines[at], lines.len() - 1);
        let to = match walk {
            Walk::Up => at.saturating_sub(1),
            Walk::Down => (at + 1).min(last),
            Walk::First => 0,
            Walk::Last => last,
            Walk::In if line.holds == 0 => at,
            Walk::In if line.open => at + 1,
            Walk::Out if !line.open => {
                let mut before = lines[..at].iter();
                before.rposition(|l| l.level < line.level).unwrap_or(at)
            }
            Walk::In | Walk::Out => {
                let doc = line.doc.id;
                return self.toggle_in_tree(doc, cx);
            }
        };
        let doc = lines[to].doc.id;
        self.side.goes_to(doc);
        cx.notify();
    }

    fn toggle_in_tree(&mut self, doc: DocId, cx: &mut Context<Self>) {
        self.open_or_close(doc);
        self.side.goes_to(doc);
        // The list has the same ones open.
        self.keep_cursor();
        cx.notify();
    }

    /// A folder shows what's in it, or hides it; a page is opened.
    fn press_in_tree(&mut self, doc: DocSummaryDto, cx: &mut Context<Self>) {
        if is_folder(&doc) {
            return self.toggle_in_tree(doc.id, cx);
        }
        self.side.chose();
        match self.is_in(doc.id) {
            true => {
                self.side.goes_to(doc.id);
                self.refocus = true;
                cx.notify();
            }
            false => self.open(doc, cx),
        }
    }

    fn choose_in_tree(
        &mut self,
        event: MenuEvent<DocAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of = self.side.menu.close(window, cx);
        self.side.asked = true;
        self.chose_for(of, event, window, cx);
    }

    /// The rows in sight of a tree that's `high`, and empty space for the rest.
    fn render_branches(
        &mut self,
        high: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_keys = self.side.rows.is_focused(window);
        let had_keys = std::mem::replace(&mut self.side.had_keys, has_keys);
        let docs = self.place.as_ref().map_or(&[][..], Place::docs);
        // Not by way of `self`, which is changed below.
        let lines = tree::lines(docs, &self.opened);
        let at = self.keys_in(&lines).map(|at| lines[at].doc.id);
        let marked = self.marked_in(&lines);
        let heights = std::iter::repeat_n(list::ROW, lines.len());
        let heights = Heights::new([ENDS].into_iter().chain(heights).chain([ENDS]));
        let places: HashMap<DocId, usize> = (lines
            .iter()
            .enumerate()
            .map(|(ix, line)| (line.doc.id, ix + 1)))
        .collect();

        if has_keys && !had_keys && window.last_input_was_keyboard() {
            self.side.to_show = at;
        }
        let down = |side: &SideTree| -f32::from(side.scroll.offset().y);
        let show = |side: &SideTree, doc: Option<DocId>| {
            let row = *places.get(&doc?)?;
            Some(heights.to_show(row..row + 1, down(side), high))
        };
        if let Some(to) = show(&self.side, self.side.to_show) {
            self.side.to_show = None;
            if let Some(to) = to {
                self.side.scroll.set_offset(point(px(0.0), px(-to)));
            }
        }
        self.side.sees_open = show(&self.side, marked) == Some(None);
        self.side.menu.to_be_drawn();
        cx.defer_in(window, |this, window, cx| {
            // Its row went out of sight, and it with it.
            if this.side.menu.close_unseen(window, cx) {
                // The tree stays where it was scrolled to.
                this.side.had_keys = true;
                cx.notify();
            }
        });

        let within = tree::within(docs, |doc| self.is_new(doc));
        let seen = heights.in_sight(down(&self.side), high);
        let (from, to) = (seen.start.max(1), seen.end.min(lines.len() + 1).max(1));
        let from = from.min(to);
        let shown = &lines[from - 1..to - 1];
        let drawn: Vec<AnyElement> = shown
            .iter()
            .map(|line| {
                let id = line.doc.id;
                let held = match (at == Some(id) && has_keys, marked == Some(id)) {
                    // The keys are in its menu, and this is the row that's about.
                    _ if self.side.menu.target() == Some(&id) => Held::Keys { frame: false },
                    // Two rows would look the same if a press alone marked one.
                    (true, _) if window.last_input_was_keyboard() => Held::Keys { frame: true },
                    (_, true) => Held::Chosen,
                    _ => Held::No,
                };
                self.render_branch(line, within.get(&id), held, window, cx)
            })
            .collect();
        let space = |rows| div().flex_none().h(px(heights.of(rows)));
        div()
            .id("docs-tree-scroll")
            .size_full()
            .flex()
            .flex_col()
            .px(Theme::space(2))
            .child(space(0..from))
            .children(drawn)
            .child(space(to..lines.len() + 2))
            .scrolls_with(&self.side.scroll, &self.theme)
            .into_any_element()
    }

    fn render_branch(
        &self,
        line: &Line,
        within: Option<&Within>,
        held: Held,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c, doc) = (self.theme, self.theme.colors, line.doc);
        let (id, title) = (doc.id, SharedString::from(doc.title.clone()));
        let glyph = match (is_folder(doc), line.open) {
            (true, true) => Icon::ShowInFolder,
            (true, false) => Icon::Folder,
            (false, _) => Icon::File,
        };
        let what = is_folder(doc).then(|| "Folder".to_owned());
        let only_some = doc.closed.then(|| "only some see it".to_owned());
        let more: Vec<String> = (what.into_iter())
            .chain(line.holds_in_words())
            .chain(only_some)
            .collect();
        let says = match more.is_empty() {
            true => doc.title.clone(),
            false => format!("{title}. {}", more.join(", ")),
        };
        let is_new = self.is_new(doc);
        let new_inside = !line.open && within.is_some_and(|within| within.has_new);
        let is_open = self.is_in(id);
        let about = [
            (is_open, "It’s open."),
            (
                !is_open && held == Held::Chosen,
                "The page that’s open is in it.",
            ),
            (is_new, "Changed since you last opened it."),
            (
                !is_new && new_inside,
                "Something in it changed since you last opened it.",
            ),
        ];
        let about: Vec<&str> = about.iter().filter(|(is, _)| *is).map(|a| a.1).collect();

        let arrow = (line.holds > 0)
            .then(|| self.render_arrow(line, &self.side.rows, Self::toggle_in_tree, cx));
        let mut row = ListRow::new(Room::Narrow, Role::TreeItem, title.clone(), says)
            .held(held)
            .in_tree(line.level, arrow)
            .lead(icon(glyph, t.layout.icon, c.muted));
        let mut taken = NOT_NAME + t.layout.icon + STEP * (line.level - 1) as f32;
        let beside = f32::from(Theme::space(2));
        if doc.closed {
            row = row.beside(self.render_lock());
            taken += beside + super::overview::LOCK;
        }
        if is_new || new_inside {
            let selector = format!("tree-new-{title}");
            let dot = div().debug_selector(move || selector).flex_none();
            row = row.beside(dot.size(px(DOT)).rounded_full().bg(c.accent_text));
            taken += beside + DOT;
        }
        let has_menu = self.may_change(doc);
        if has_menu {
            row = row.actions(self.render_more_button(
                doc,
                &self.side.rows,
                |this| &mut this.side.menu,
                cx,
            ));
        }
        let is_asked = self.side.menu.target() == Some(&id);
        let shown = is_asked.then(|| self.menu_in_list(doc)).flatten();
        let shown = shown.and_then(|menu| {
            (self.side.menu).render(
                menu,
                |this| &mut this.side.menu,
                Self::choose_in_tree,
                &t,
                cx,
            )
        });
        let mut font = ui_font();
        font.weight = gpui::FontWeight::MEDIUM;
        let wide = width_of(window.text_system(), &title, t.size.body, font);
        let is_cut = f32::from(wide) > WIDE - taken;
        let selector = format!("tree-{title}");
        let pressed = doc.clone();
        row.build(SharedString::from(format!("tree-{id}")), &t)
            .debug_selector(move || selector)
            .aria_position_in_set(line.nth)
            .aria_size_of_set(line.of)
            .aria_level(line.level)
            .when(line.holds > 0, |d| d.aria_expanded(line.open))
            .when(!about.is_empty(), |d| {
                d.aria_description(SharedString::from(about.join(" ")))
            })
            .when(is_cut && shown.is_none(), |d| {
                d.tip_beside(Tooltip::builder(title, t))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.press_in_tree(pressed.clone(), cx)))
            .when(has_menu, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press, window, cx| {
                        window.focus(&this.side.rows, cx);
                        this.side.goes_to(id);
                        this.side.menu.right_clicked(id, press, window, cx);
                        // The text beside it has a menu too.
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
            })
            .children(shown)
            .into_any_element()
    }
}

fn walks<A: 'static>(
    walk: Walk,
    cx: &Context<DocsPage>,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _: &A, _, cx| this.walk_tree(walk, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How wide the text is in a page `room` wide, with or without your call's picture.
    fn text(room: f32, comments: bool, call: bool) -> f32 {
        let beside = match (comments, call) {
            (true, _) => Some(Beside::Comments),
            (false, true) => Some(Beside::Call),
            _ => None,
        };
        let taken = match (comments, call) {
            (true, true) => ROOM_ABOVE,
            (true, false) => COMMENTS_WIDE,
            (false, true) => ROOM_WIDE,
            _ => 0.0,
        };
        let tree = if has_room(room, beside) { WIDE } else { 0.0 };
        (room - taken - tree - 2.0 * AROUND).min(COLUMN)
    }

    #[test]
    fn no_line_moves_as_your_calls_picture_comes_or_goes_beside_it() {
        // From where that has room (`has_room_for_call`).
        let from = (ROOM_ABOVE + COLUMN + 2.0 * AROUND) as usize;
        for room in from..2400 {
            for comments in [false, true] {
                let [without, with] = [false, true].map(|call| text(room as f32, comments, call));
                assert_eq!(without, with, "{room}, comments: {comments}");
            }
        }
    }

    #[test]
    fn it_stands_there_while_the_text_has_room() {
        assert!(has_room(808.0, None) && !has_room(807.0, None));
        for beside in [Beside::Comments, Beside::Call] {
            assert!(!has_room(1300.0, Some(beside)) && has_room(1320.0, Some(beside)));
        }
    }
}
