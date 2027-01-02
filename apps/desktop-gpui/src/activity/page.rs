//! The For you page: what needs you, in one list you empty (New · Later today · Seen, not
//! done · Also new). ↑ ↓ Home End move, Enter opens, E is done, J joins an event's voice channel; the
//! keys stay on the list, with the row they're on as its active descendant, so finishing
//! one leaves you on the next. The list holds still while you're on it ([`Board`]): what's
//! new waits behind a button in the header (↑ from the top row brings it in too).
//!
//! The page decides nothing about messages: opening, finishing and putting back are the
//! shell's ([`super`]), which tells it what came of them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div, list,
    prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::{ClientHandle, ConnectionState, Inbox, InboxAbout, InboxKey, InboxRow};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;

use super::FOR_YOU;
use super::answering::{Answer, asker};
use super::board::{Board, Change, Group, Line};
use super::words::{Face, GONE, Words, since};
use crate::avatar::{self, ProfileImages};
use crate::call_in_view::{beside_call, redraw_after_this};
use crate::channel_events::joining::{WayIn, way_in};
use crate::channel_events::next_look::NextLook;
use crate::friends::FriendAction;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::message_list::{now_ms, time_label};
use crate::theme::Theme;
use crate::thread_summary::ago_spoken;
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::empty_state::drawn_empty_state;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{ShowMenu, UnderButton};
use crate::ui::problem::problem;
use crate::ui::scrollbar::HasScrollbar as _;
use crate::ui::section_label::section_label;
use crate::ui::steady::steady_button;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::ui::waiting::loading;

/// Every row is as tall, so one whose words change moves nothing.
const ROW_HEIGHT: f32 = 52.0;
/// The same in a list with the place on a line of its own.
const TALL_ROW_HEIGHT: f32 = 70.0;
/// A friend request there: who asks, what became of it, and the two answers under that. It keeps
/// its height once it's answered.
const TALL_REQUEST_HEIGHT: f32 = 96.0;
/// A list narrower than this hasn't got room for the place beside who it was.
pub(crate) const PLACE_BESIDE_FROM: f32 = 560.0;
const HEADING_HEIGHT: f32 = 36.0;
/// What's at the start of a row that's new.
const DOT: f32 = 6.0;
/// How far beyond the view rows are drawn.
const OVERDRAW: f32 = 200.0;
pub(crate) const LIST_CONTEXT: &str = "Activity";
const KEYS: &str = "Up and Down move through the list. Enter opens, E is done, J joins an \
                    event's voice channel once people gather. Tab gets to Accept and Decline on a \
                    friend request.";

const CLEAR_OFFLINE: &str =
    "Clearing a reminder needs a connection. Try again once you're connected.";
const NOT_YET: &str = "It comes later today. Open it to change that.";
const ANSWER_THERE: &str = "Accept or decline it on the Requests page.";
const ANSWER_HERE: &str = "Accept or decline it. Tab gets to the two.";

actions!(
    yapp_activity,
    [NextRow, PreviousRow, TopRow, BottomRow, OpenRow]
);

/// What the page asks of the shell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ActivityEvent {
    Open(InboxRow),
    /// Finish these; they've left the list already. [`ActivityPage::finished`] or
    /// [`ActivityPage::put_back`] answers.
    Finish(Vec<InboxRow>),
    /// What's unread, one conversation at a time.
    CatchUp,
    /// Join this voice channel, of an event people gather for.
    Join(ChannelId),
    /// Accept or decline this person's friend request. The shell answers with what came of it.
    Answer(UserDto, FriendAction),
    /// This person's menu, at this point in the window.
    PersonMenu(UserDto, Point<Pixels>),
    /// Say this, in a toast.
    Say(&'static str),
}

impl EventEmitter<ActivityEvent> for ActivityPage {}

pub(crate) struct ActivityPage {
    pub(super) theme: Theme,
    rt: crate::job::Jobs,
    pub(super) client: ClientHandle,
    tz: TimeZone,
    /// Client-core has put the list together.
    pub(super) ready: bool,
    pub(super) board: Board,
    /// How it goes with the friend requests you answered here, by who asked.
    pub(super) answers: HashMap<UserId, Answer>,
    /// The row the keys act on.
    pub(super) cursor: Option<InboxKey>,
    /// The row whose conversation is open beside the list.
    beside: Option<InboxKey>,
    list: ListState,
    /// The place has a line of its own.
    narrow: bool,
    /// The page's, for Tab to go round in.
    scope: FocusHandle,
    /// The list's: it has the keys while you go through the rows.
    pub(super) rows: FocusHandle,
    /// Where the row with the keys is, for its menu.
    row_with_keys: UnderButton,
    /// The pointer is on the list.
    pointed_at: bool,
    images: ProfileImages,
    /// Whether your call's picture is beside it.
    beside_call: bool,
    /// When an event's row says something else, or people start or stop gathering for it.
    next_look: NextLook,
}

impl ActivityPage {
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = ActivityPage {
            theme,
            beside_call: false,
            rt,
            client,
            tz: TimeZone::system(),
            ready: false,
            board: Board::default(),
            answers: HashMap::new(),
            cursor: None,
            beside: None,
            narrow: false,
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            scope: cx.focus_handle(),
            rows: cx.focus_handle().tab_stop(true),
            row_with_keys: UnderButton::default(),
            pointed_at: false,
            images: ProfileImages::default(),
            next_look: NextLook::default(),
        };
        page.refresh(false, cx);
        page
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Client-core's list changed. `watched`: the window is in front, or you'll be back
    /// here, so what's listed keeps its place.
    pub(crate) fn refresh(&mut self, watched: bool, cx: &mut Context<Self>) {
        if let Some(inbox) = self.client.inbox_if_ready() {
            self.show(inbox, watched, cx);
        }
    }

    /// Show `inbox`, as client-core has it now.
    pub(super) fn show(&mut self, inbox: Arc<Inbox>, watched: bool, cx: &mut Context<Self>) {
        self.ready = true;
        let still = watched || self.pointed_at;
        self.note_friends();
        self.relist(|board| board.take(inbox, still));
        self.forget_answers();
        cx.notify();
    }

    /// The page is put aside while you look at what you opened from it.
    pub(crate) fn put_aside(&mut self) {
        self.pointed_at = false;
    }

    /// What `row` is about is beside the list now, or (`None`) nothing.
    pub(super) fn has_beside(&mut self, row: Option<InboxKey>, cx: &mut Context<Self>) {
        self.beside = row;
        cx.notify();
    }

    /// The page is `width` wide from the next draw on.
    pub(super) fn is_as_wide_as(&mut self, width: f32) {
        let narrow = width < PLACE_BESIDE_FROM;
        if std::mem::replace(&mut self.narrow, narrow) != narrow {
            self.list.remeasure_items(0..self.board.lines().len());
        }
    }

    fn row_height(&self, key: InboxKey) -> f32 {
        match (self.narrow, key) {
            (true, InboxKey::FriendRequest(_)) => TALL_REQUEST_HEIGHT,
            (true, _) => TALL_ROW_HEIGHT,
            (false, _) => ROW_HEIGHT,
        }
    }

    fn height(&self, line: Line) -> f32 {
        match line {
            Line::Heading(_) => HEADING_HEIGHT,
            Line::Row(key) => self.row_height(key),
        }
    }

    /// Whether the keys are somewhere on the page.
    pub(super) fn has_keys(&self, window: &Window, cx: &App) -> bool {
        self.scope.contains_focused(window, cx)
    }

    /// Client-core has finished `keys`.
    pub(crate) fn finished(&mut self, keys: &[InboxKey], cx: &mut Context<Self>) {
        self.board.answered(keys);
        self.refresh(true, cx);
    }

    /// You're on the page now, for the first time or again: the keys are on a row.
    pub(crate) fn opened(&mut self, cx: &mut Context<Self>) {
        self.beside = None;
        cx.notify();
        if self.cursor.is_none() {
            self.go_to(self.board.first(), cx);
        }
    }

    /// You took back finishing `keys`: they're where they belong, with the keys on the
    /// first of them.
    pub(crate) fn undone(&mut self, keys: &[InboxKey], cx: &mut Context<Self>) {
        self.put_back(keys, cx);
        let first = self.board.keys().find(|key| keys.contains(key));
        if first.is_some() {
            self.go_to(first, cx);
        }
    }

    /// `keys` need you again: they're back where they belong. The keys stay where you
    /// have them.
    pub(crate) fn put_back(&mut self, keys: &[InboxKey], cx: &mut Context<Self>) {
        self.board.answered(keys);
        self.refresh(true, cx);
        self.relist(|board| board.bring_back(keys));
        cx.notify();
    }

    /// Change the board, and the list with it. The row at the top of the view stays
    /// there. The keys stay on their row; if it goes, they go to one that was there
    /// already, never to one that just came in: E would finish what you haven't seen.
    fn relist(&mut self, change: impl FnOnce(&mut Board) -> Change) {
        let top = self.list.logical_scroll_top();
        let at_top = (self.board.lines().get(top.item_ix).copied())
            .filter(|_| top.item_ix > 0 || top.offset_in_item > px(0.0));
        let cursor_line = self.cursor.and_then(|key| self.board.line_of(key));
        let had: HashSet<InboxKey> = self.board.keys().collect();
        let Some((gone, come)) = change(&mut self.board) else {
            return;
        };
        let lines = self.board.lines();
        self.list.splice(gone, come);
        if let Some(item_ix) = at_top.and_then(|line| lines.iter().position(|l| *l == line)) {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: top.offset_in_item,
            });
        }
        if (self.cursor).is_some_and(|key| self.board.line_of(key).is_none()) {
            let nearest = cursor_line.and_then(|line| self.board.nearest(line));
            self.cursor = nearest.filter(|key| had.contains(key));
        }
    }

    /// The row drawn as chosen, which Enter and E are for: none while a button has the
    /// keys.
    fn chosen(&self, window: &Window) -> Option<InboxKey> {
        self.cursor.filter(|_| self.rows.is_focused(window))
    }

    fn go_to(&mut self, row: Option<InboxKey>, cx: &mut Context<Self>) {
        self.cursor = row;
        let line = row.and_then(|key| self.board.line_of(key));
        if let Some(ix) = line {
            // The first row brings its heading into view.
            self.reveal(if ix == 1 { 0 } else { ix });
        }
        cx.notify();
    }

    /// Scroll as little as brings line `ix` into view. Worked out from the lines' own
    /// heights: the list knows only those of lines it has drawn.
    fn reveal(&self, ix: usize) {
        let lines = self.board.lines();
        let top_of = |ix: usize| lines[..ix].iter().map(|l| self.height(*l)).sum::<f32>();
        let (shown, now) = (
            f32::from(self.list.viewport_bounds().size.height),
            self.list.logical_scroll_top(),
        );
        let from = top_of(now.item_ix.min(lines.len())) + f32::from(now.offset_in_item);
        let (top, bottom) = (top_of(ix), top_of(ix) + self.height(lines[ix]));
        let mut to = match (top < from, bottom > from + shown) {
            (true, _) => top,
            // Before the first draw there's no telling: it starts at the top.
            (_, true) if shown > 0.0 => bottom - shown,
            _ => return,
        };
        for (item_ix, line) in lines.iter().enumerate() {
            if to < self.height(*line) {
                let offset_in_item = px(to);
                return self.list.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item,
                });
            }
            to -= self.height(*line);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if by < 0 && self.board.first() == self.cursor && self.board.waiting() > 0 {
            return self.bring_in(cx);
        }
        self.go_to(self.board.beside(self.cursor, by), cx);
    }

    /// List what waits, from the top.
    fn bring_in(&mut self, cx: &mut Context<Self>) {
        self.relist(Board::bring_in);
        self.list.scroll_to(ListOffset::default());
        self.go_to(self.board.first(), cx);
    }

    fn open(&mut self, key: InboxKey, cx: &mut Context<Self>) {
        self.cursor = Some(key);
        match self.board.shown(key) {
            // There's no request to open any more.
            Some(listed) if asker(&listed.row).is_some() && self.board.row(key).is_none() => {
                cx.emit(ActivityEvent::Say(GONE))
            }
            Some(listed) => {
                cx.emit(ActivityEvent::Open(listed.row.clone()));
                self.board.open(key);
            }
            None => cx.emit(ActivityEvent::Say(GONE)),
        }
        cx.notify();
    }

    /// The way into the voice channel of the event `row` is about, while there is one.
    fn way_in(&self, row: &InboxRow, now: OffsetDateTime) -> Option<WayIn> {
        match &row.about {
            InboxAbout::Event { event, .. } => {
                let event = self.client.event_shown(event);
                way_in(&event, now, &self.client)
            }
            _ => None,
        }
    }

    /// The menu of whoever asks to be friends on the row the keys are on.
    fn show_menu(&mut self, window: &Window, cx: &mut Context<Self>) {
        let listed = self.chosen(window).and_then(|key| self.board.shown(key));
        if let Some(from) = listed.and_then(|listed| asker(&listed.row)) {
            let at = self.row_with_keys.at();
            cx.emit(ActivityEvent::PersonMenu(from.clone(), at));
        }
    }

    fn join(&mut self, key: InboxKey, cx: &mut Context<Self>) {
        let now = OffsetDateTime::now_utc();
        if let Some(way) = (self.board.row(key)).and_then(|l| self.way_in(&l.row, now)) {
            cx.emit(ActivityEvent::Join(way.room));
        }
    }

    /// Finish the row `key`; the keys go to the next one.
    fn finish(&mut self, key: InboxKey, cx: &mut Context<Self>) {
        let Some(listed) = self.board.row(key) else {
            // It no longer needed you: only its place goes.
            self.leave(&[key], cx);
            return self.board.answered(&[key]);
        };
        let row = &listed.row;
        let offline = self.client.connection() != ConnectionState::Online;
        if listed.later() {
            return cx.emit(ActivityEvent::Say(NOT_YET));
        }
        if !finishable(&row.about) {
            let here = asker(row).is_some() && self.takes_answers();
            return cx.emit(ActivityEvent::Say(match here {
                true => ANSWER_HERE,
                false => ANSWER_THERE,
            }));
        }
        if offline && row.done_needs_connection() {
            return cx.emit(ActivityEvent::Say(CLEAR_OFFLINE));
        }
        cx.emit(ActivityEvent::Finish(vec![row.clone()]));
        self.leave(&[key], cx);
    }

    /// Finish what's seen; the places of those that no longer needed you go along.
    fn finish_seen(&mut self, cx: &mut Context<Self>) {
        let (seen, gone) = (self.board.seen(), self.board.gone_from_seen());
        let listed = seen.iter().filter_map(|key| self.board.row(*key));
        let rows: Vec<InboxRow> = listed.map(|l| l.row.clone()).collect();
        if rows.is_empty() {
            return;
        }
        cx.emit(ActivityEvent::Finish(rows));
        self.leave(&[seen, gone.clone()].concat(), cx);
        self.board.answered(&gone);
    }

    fn leave(&mut self, keys: &[InboxKey], cx: &mut Context<Self>) {
        let next = self.board.after(keys);
        self.relist(|board| board.leave(keys));
        // With nothing left, what waited came in, and the keys wait for you to move.
        self.go_to(next.filter(|key| self.board.line_of(*key).is_some()), cx);
    }
}

/// Whether Done is for this kind: a request is answered instead.
fn finishable(about: &InboxAbout) -> bool {
    !matches!(
        about,
        InboxAbout::MessageRequest { .. }
            | InboxAbout::FriendRequest { .. }
            | InboxAbout::Requests { .. }
    )
}

/// "2 new", or what puts rows that only kept their place where they belong.
fn fresh_words(board: &Board) -> Option<String> {
    match board.waiting() {
        0 if board.is_untidy() => Some("Tidy up".into()),
        0 => None,
        n => Some(format!("{n} new")),
    }
}

/// How it's drawn.
impl ActivityPage {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .justify_between()
            .gap(Theme::space(2))
            .child(
                div()
                    .id("activity-title")
                    .role(Role::Heading)
                    .aria_label(FOR_YOU)
                    .font_weight(FontWeight::MEDIUM)
                    .child(FOR_YOU),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .children(fresh_words(&self.board).map(|words| {
                        button::secondary_button("activity-fresh", words.clone(), &t)
                            .aria_label(match self.board.waiting() {
                                0 => SharedString::from("Tidy up: put every row where it belongs"),
                                _ => format!("Show what's new, {words}").into(),
                            })
                            .debug_selector(|| "activity-fresh".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.focus(&this.rows, cx);
                                this.bring_in(cx)
                            }))
                    }))
                    .child(
                        button::ghost_button("activity-catch-up", "Catch up", &t)
                            .tip(Tooltip::builder(
                                "What's unread, one conversation at a time",
                                t,
                            ))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ActivityEvent::CatchUp))),
                    ),
            )
    }

    fn render_line(&mut self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match self.board.lines().get(ix).copied() {
            Some(Line::Heading(group)) => self.render_heading(group, cx).into_any_element(),
            Some(Line::Row(key)) => div()
                .w_full()
                .px(Theme::space(2))
                .child(self.render_row(ix, key, window, cx))
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn render_heading(&self, group: Group, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        div()
            .w_full()
            .h(px(HEADING_HEIGHT))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id(group.title())
                    .role(Role::Heading)
                    .aria_label(group.title())
                    .child(section_label(group.title(), &t)),
            )
            .when(group == Group::Seen && self.board.any_seen(), |d| {
                d.child(
                    button::ghost_button("activity-finish-seen", "Done with all seen", &t)
                        .debug_selector(|| "activity-finish-seen".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.focus(&this.rows, cx);
                            this.finish_seen(cx)
                        })),
                )
            })
    }

    fn render_row(
        &mut self,
        ix: usize,
        key: InboxKey,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let chosen = self.chosen(window) == Some(key);
        let beside = self.beside == Some(key);
        let row = div()
            .id(("activity-row", ix))
            .debug_selector(move || format!("activity-row-{ix}"))
            .role(Role::ListItem)
            .when(beside, |d| d.bg(c.hover))
            .when(chosen, |d| {
                d.aria_selected(true)
                    .aria_active_descendant()
                    .bg(c.selected)
            })
            .w_full()
            .h(px(self.row_height(key)))
            .px(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(match chosen && window.last_input_was_keyboard() {
                true => c.focus_ring,
                false => gpui::transparent_black(),
            })
            .flex()
            .items_center()
            .gap(Theme::space(3));
        // One moment for all it says, and for when that changes: were it on by the time that's
        // asked, "Coming up" would stay until it's over.
        let clock = OffsetDateTime::now_utc();
        self.board.drawn(key, clock);
        let Some(listed) = self.board.shown(key) else {
            return row
                .aria_label(GONE)
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(div().flex_none().size(px(DOT)))
                .child(div().flex_none().size(px(AvatarSize::Message.px())))
                .child(GONE)
                .into_any_element();
        };
        let (now, at) = (now_ms(), listed.row.at.map(ms));
        let later = listed.later();
        let spoken = at.map(|at| match later {
            true => format!("at {}", time_label(at, &self.tz)),
            false => ago_spoken(at, now, &self.tz),
        });
        let new = listed.new_to_you();
        let from = asker(&listed.row).cloned();
        let answers =
            (from.as_ref()).filter(|_| self.takes_answers() && self.board.row(key).is_some());
        let mut words = listed.words.clone();
        if let Some(from) = answers {
            words.text = self.under_the_asker(from);
        }
        let said = words.spoken(new, spoken.as_deref());
        let row = row
            .aria_label(SharedString::from(match beside {
                true => format!("Open: {said}"),
                false => said,
            }))
            .hover(|s| s.bg(c.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.rows, cx);
                this.open(key, cx)
            }))
            .when_some(from.clone(), |d, from| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |_, press: &MouseDownEvent, window, cx| {
                        // The keys stay where they were: the menu gives them back there.
                        if window.focused(cx).is_some() {
                            window.prevent_default();
                        }
                        cx.emit(ActivityEvent::PersonMenu(from.clone(), press.position))
                    }),
                )
            })
            .when(chosen && from.is_some(), |d| {
                d.relative().child(self.row_with_keys.watch())
            });
        let when = at.map(|at| match later {
            true => time_label(at, &self.tz),
            false => since(at, now, &self.tz),
        });
        let failed = answers.is_some_and(|from| self.answer_failed(from));
        let mut answers = answers.map(|from| self.render_answers(ix, key, from, cx));
        let shown = Shown {
            words: &words,
            new,
            when,
            narrow: self.narrow,
            failed,
            two_lines: from.is_some() && answers.is_none(),
            // Beside the words there's no room for a name.
            under: answers.take_if(|_| self.narrow),
        };
        let words = render_words(ix, shown, &t);
        let done =
            (self.board.row(key)).filter(|listed| !listed.later() && finishable(&listed.row.about));
        let done = done.map(|listed| {
            let name = format!("Done: {}", listed.words.title);
            IconButton::new(("activity-done", ix), Icon::Check, "Done")
                .shortcut(keys::DONE.shown())
                .build(&t)
                // The list's own E does it: Tab needn't pass every row.
                .tab_stop(false)
                .aria_label(SharedString::from(name))
                .debug_selector(move || format!("activity-done-{ix}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Not also a click on the row.
                    cx.stop_propagation();
                    window.focus(&this.rows, cx);
                    this.finish(key, cx)
                }))
        });
        if let InboxAbout::Event { event, .. } = &listed.row.about {
            let at = (clock, &self.tz);
            (self.next_look).after(event, at, |_: &mut Self, cx| cx.notify(), cx);
        }
        let dot = div()
            .flex_none()
            .size(px(DOT))
            .rounded_full()
            .when(new, |d| d.bg(c.accent));
        let join = self.way_in(&listed.row, clock).map(|way| {
            let name = format!("{}: {}", way.word, listed.words.title);
            let button = button::secondary_button(("activity-join", ix), way.word, &t)
                .flex_none()
                // The list's own J does it.
                .tab_stop(false)
                .aria_label(SharedString::from(name))
                .debug_selector(move || format!("activity-join-{ix}"));
            let page = cx.entity().downgrade();
            let id = SharedString::from(format!("activity-join-{key:?}"));
            steady_button(id, button, move |window, cx| {
                let _ = page.update(cx, |this, cx| {
                    window.focus(&this.rows, cx);
                    this.join(key, cx)
                });
            })
        });
        let face = listed.words.face.clone();
        row.child(dot)
            .child(self.render_face(&face, cx))
            .child(words)
            .children(join)
            .children(answers)
            .children(done)
            .into_any_element()
    }

    fn render_face(&mut self, face: &Face, cx: &mut Context<Self>) -> AnyElement {
        let size = AvatarSize::Message.px();
        match face {
            Face::Person(user) => {
                let picture = user.avatar.and_then(|id| {
                    (self.images).picture(id, size, &self.client, &self.rt, cx, |p| &mut p.images)
                });
                div()
                    .flex_none()
                    .child(avatar::avatar(user, picture, size))
                    .into_any_element()
            }
            Face::Icon(glyph) => div()
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(
                    *glyph,
                    self.theme.layout.icon,
                    self.theme.colors.muted,
                ))
                .into_any_element(),
        }
    }

    /// What's there instead of rows.
    fn render_nothing(&self) -> AnyElement {
        let t = self.theme;
        let offline = self.client.connection() != ConnectionState::Online;
        if !self.ready {
            let middle = div().size_full().flex().items_center().justify_center();
            return middle.child(loading("Loading…", &t)).into_any_element();
        }
        let (title, hint) = match offline {
            false => ("Nothing needs you.", None),
            true => (
                "Nothing needs you.",
                Some("That's as of when you were last connected."),
            ),
        };
        div()
            .id("activity-nothing")
            .role(Role::Status)
            .aria_label(match hint {
                Some(hint) => format!("{title} {hint}").into(),
                None => SharedString::from(title),
            })
            .size_full()
            .flex()
            .child(drawn_empty_state(
                Icon::Check,
                title,
                hint.map(Into::into),
                &t,
            ))
            .into_any_element()
    }
}

/// What a row shows beside its face.
struct Shown<'a> {
    words: &'a Words,
    new: bool,
    when: Option<String>,
    narrow: bool,
    /// Its words say why your answer didn't go through.
    failed: bool,
    /// In a narrow list its words may take two lines.
    two_lines: bool,
    /// What's under the words.
    under: Option<AnyElement>,
}

/// Who, what and where, with the time at the end; under it, the first words.
fn render_words(ix: usize, shown: Shown<'_>, t: &Theme) -> impl IntoElement + use<> {
    let c = t.colors;
    let Shown {
        words,
        new,
        when,
        narrow,
        ..
    } = shown;
    let place = |place: SharedString| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(place)
    };
    let (beside, under) = match narrow {
        true => {
            let under = words.place_alone().map(place);
            (
                None,
                under.map(|d| d.debug_selector(move || format!("activity-place-{ix}"))),
            )
        }
        false => (words.place.clone().map(place), None),
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(
                    div()
                        .map(|d| match narrow || words.place.is_none() {
                            true => d.flex_1().min_w_0(),
                            false => d.flex_none().max_w(gpui::relative(0.6)),
                        })
                        .truncate()
                        .text_color(if new { c.text } else { c.soft })
                        .font_weight(match new {
                            true => FontWeight::SEMIBOLD,
                            false => FontWeight::MEDIUM,
                        })
                        .child(words.title.clone()),
                )
                .when(!narrow && words.place.is_some(), |d| {
                    d.child(div().flex_1().min_w_0().children(beside))
                })
                .children(when.map(|when| {
                    div()
                        .flex_none()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(when)
                })),
        )
        .children(under)
        .child(
            match shown.failed {
                true => problem(words.text.clone(), t)
                    .tip(Tooltip::builder(words.text.clone(), *t))
                    .debug_selector(move || format!("activity-why-{ix}")),
                false => div()
                    .id(("activity-words", ix))
                    .text_color(c.muted)
                    .child(words.text.clone()),
            }
            .min_w_0()
            .text_size(px(t.size.small))
            .map(|d| match narrow && shown.two_lines {
                true => d.line_clamp(2),
                false => d.truncate(),
            }),
        )
        .children(
            shown
                .under
                .map(|under| div().mt(px(2.0)).flex().child(under)),
        )
}

/// `at` in milliseconds since the epoch, as the time words want it.
fn ms(at: time::OffsetDateTime) -> i64 {
    (at.unix_timestamp_nanos() / 1_000_000) as i64
}

impl Focusable for ActivityPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.rows.clone()
    }
}

impl ActivityPage {
    /// Your call's picture is beside what's under the header from now on, or isn't
    /// (`call_in_view.rs`).
    pub(crate) fn make_room_for_call(&mut self, gives: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.beside_call, gives) != gives {
            redraw_after_this(cx);
        }
    }
}

impl Render for ActivityPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.images.set_scale(window.scale_factor());
        let header = self.render_header(cx);
        let body = match self.board.is_empty() {
            true => self.render_nothing(),
            false => list(
                self.list.clone(),
                cx.processor(|this, ix, window, cx| this.render_line(ix, window, cx)),
            )
            .size_full()
            .scrollbar("activity-bar", &self.list, &self.theme)
            .into_any_element(),
        };
        div()
            .id("activity-page")
            .track_focus(&self.scope)
            .flex_1()
            .min_h_0()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(beside_call(
                self.beside_call,
                // Always here, so the keys have somewhere to be when the last row goes.
                div()
                    .id("activity-list")
                    .debug_selector(|| "activity-list".into())
                    .role(Role::List)
                    .aria_label("What needs you")
                    .aria_description(KEYS)
                    .key_context(LIST_CONTEXT)
                    .track_focus(&self.rows)
                    .on_hover(cx.listener(|this, over: &bool, _, _| this.pointed_at = *over))
                    .on_action(cx.listener(|this, _: &NextRow, window, cx| {
                        window.focus(&this.rows, cx);
                        this.step(1, cx)
                    }))
                    .on_action(cx.listener(|this, _: &PreviousRow, window, cx| {
                        window.focus(&this.rows, cx);
                        this.step(-1, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &TopRow, _, cx| this.go_to(this.board.first(), cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &BottomRow, _, cx| this.go_to(this.board.last(), cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &ShowMenu, window, cx| this.show_menu(window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &OpenRow, window, cx| {
                        match this.chosen(window) {
                            Some(key) => this.open(key, cx),
                            // A button inside has the keys: Enter presses it.
                            None => cx.propagate(),
                        }
                    }))
                    // Not an action: those don't tell a key held down from one pressed.
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        let key = &ev.keystroke;
                        let does = match key.key.as_str() {
                            _ if key.modifiers.modified() => return,
                            k if keys::DONE.is(k) => Self::finish,
                            k if keys::JOIN_EVENT.is(k) => Self::join,
                            _ => return,
                        };
                        cx.stop_propagation();
                        if let Some(key) = this.chosen(window).filter(|_| !ev.is_held) {
                            does(this, key, cx)
                        }
                    }))
                    .flex_1()
                    .min_h_0()
                    .child(body),
            ))
    }
}
