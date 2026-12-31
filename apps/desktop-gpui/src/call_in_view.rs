//! Your call while you look at something else (issue #1026): the screen you watch, or else the
//! camera of whoever talks (`whose_camera.rs`), is in the top right corner of the page. A press goes back to the call, X puts the picture away for
//! this call, and a setting for good.
//!
//! In a channel it lies over the messages alone, so never on the message box, a thread or the
//! details, and moves nothing. Docs, For you, Events, Friends and message requests have buttons
//! where it would lie, so what's under their header gives it room at its right ([`Place`]).
//! Nothing is ever under it, and no row moves up or down when it comes: where one would, the
//! call's box has the picture.
//!
//! It costs a picture, at most fifteen times a second: that draws the video again, and not
//! the sections beside it (`sections.rs`). None is taken while nobody could see it. A share
//! is received anyway; a camera is received for this alone, one at a time and as small as it's
//! drawn, and not while nobody could see it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, EntityId, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseDownEvent, ParentElement as _, Pixels,
    Render, Role, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    Task, Window, div, prelude::FluentBuilder as _, px, size,
};
use yapp_client_core::call::{ShareFrame, ShareId, TileSize};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::ShareSlot;

use crate::activity::PLACE_BESIDE_FROM;
use crate::friends::top::TWO;
use crate::icons::{Icon, icon};
use crate::live_call::rounded_off;
use crate::one_sign::YappSeen;
use crate::pop_out::rules::asked_size;
use crate::sections::place;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::ui::focus::keeps_focus;
use crate::ui::icon_button::IconButton;
use crate::voice::stranger;

use whose_camera::{Look, Others, WhoseCamera};

mod whose_camera;

#[cfg(test)]
mod camera_tests;
#[cfg(test)]
pub(crate) mod tests;

/// How large it is, and how far from the messages' edges.
const WIDE: f32 = 320.0;
const HIGH: f32 = 180.0;
const FROM_EDGE: f32 = 16.0;
/// Between it and the text it lies on, with a line around: a white page shared over light
/// messages would look like one of them.
const RIM: f32 = 4.0;
/// How much lower it is while the bar with what's new lies along the top: that has buttons.
const UNDER_BAR: f32 = 46.0;
/// The smallest page it lies on: the messages and what's under them.
const LEAST_PAGE: (f32, f32) = (640.0, 420.0);
/// And the lowest the messages may be, with much written in the box.
const LEAST_MESSAGES: f32 = HIGH + 4.0 * FROM_EDGE + UNDER_BAR;
/// How often it's a new picture: fifteen a second at most. With a screen reader on all of the
/// window is drawn for each, and with less motion asked for it's a still.
const EVERY: Duration = Duration::from_millis(67);
const EVERY_READ_ALOUD: Duration = Duration::from_millis(500);
const EVERY_STILL: Duration = Duration::from_secs(5);
/// How wide the room is that a page gives it: the page has its own edge on the other side. A
/// window as large as YAPP first opens has this beside For you, Events and the list of docs.
pub(crate) const ROOM_WIDE: f32 = WIDE + FROM_EDGE + 8.0;
/// How wide the room is over comments or a chat, and how high.
pub(crate) const ROOM_ABOVE: f32 = WIDE + 2.0 * FROM_EDGE;
pub(crate) const ROOM_HIGH: f32 = HIGH + 2.0 * FROM_EDGE;
/// And what's under it in the room: comments, or a chat.
const LEAST_UNDER: f32 = 300.0;
/// How long a press goes to what's under it, after it came by itself.
const NOT_YET: Duration = Duration::from_millis(500);
/// How long the last camera's picture stays while the next one's first is on its way. After
/// that there's a face.
const PICTURE_BY: Duration = Duration::from_secs(3);
/// How large that face is.
const FACE: f32 = 72.0;
/// What shows with the pointer on it.
const GROUP: &str = "call-in-view";

/// Where it is, and what makes room for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// On a channel's messages.
    OverMessages,
    /// Over the narrow chat beside For you: it would hide most of that, so the chat is lower.
    AboveChat,
    /// Beside a page, which is narrower meanwhile.
    BesidePage,
    /// In Docs with comments beside the text: over them, and they're lower.
    AboveComments,
}

impl Place {
    /// Whether a page has it, and not a chat.
    fn is_on_page(self) -> bool {
        matches!(self, Place::BesidePage | Place::AboveComments)
    }
}

/// What it's a picture of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    /// A share, and as which of how many.
    Share(ShareId, usize, usize),
    Camera(UserId),
    /// Someone whose camera went off just now, or sent nothing yet.
    Face(UserId),
}

/// The picture's place, and what you did with it.
pub(crate) struct CallInView {
    /// Whether the setting is on, as of the last draw.
    on: bool,
    /// Where the messages were last drawn.
    messages: Rc<Cell<Bounds<Pixels>>>,
    /// Whether the page they're on had room, as of the last draw.
    room: Rc<Cell<bool>>,
    /// Where it goes, as of the last draw.
    place: Option<Place>,
    /// Since when it's there, and where.
    since: Option<(Place, Instant)>,
    /// The page last drawn, and whether it gave the picture room.
    given: Option<(EntityId, bool)>,
    /// When what's on that page moved aside, or back, by itself.
    shifted: Option<Instant>,
    _wakes: Option<Task<()>>,
    /// When it last took a picture, and when it looks for the next.
    pictured: Option<Instant>,
    next: Option<Task<()>>,
    /// The call you put it away for.
    away_for: Option<ChannelId>,
    /// Of several shares: the one you had large, or went to here.
    chosen: Option<ShareId>,
    was_large: Option<ShareId>,
    /// Whose camera it has while there's no share, and whose picture was last there.
    whose: WhoseCamera,
    look: Option<Look>,
    last_drawn: Option<UserId>,
    /// When it looks for the next camera by itself.
    looks: Option<(Instant, Task<()>)>,
    /// Pixels a point.
    scale: f32,
    /// The window can be seen, and is read aloud.
    in_sight: bool,
    read_aloud: bool,
    keys: FocusHandle,
    talker: Entity<Talker>,
}

impl CallInView {
    pub(crate) fn new(cx: &mut Context<Shell>) -> Self {
        CallInView {
            on: true,
            messages: Rc::default(),
            room: Rc::default(),
            place: None,
            since: None,
            given: None,
            shifted: None,
            _wakes: None,
            pictured: None,
            next: None,
            away_for: None,
            chosen: None,
            was_large: None,
            whose: WhoseCamera::default(),
            look: None,
            last_drawn: None,
            looks: None,
            scale: 1.0,
            in_sight: true,
            read_aloud: false,
            keys: cx.focus_handle(),
            talker: cx.new(|_| Talker::default()),
        }
    }

    /// The window can be seen, or can't: hidden, or all of it behind another app's.
    pub(crate) fn sight_is(&mut self, in_sight: bool) {
        self.in_sight = in_sight;
    }
}

/// Whether a page of `width`, with messages `high` and `under_header` left from their top to
/// the window's end, has room for the picture.
fn has_room(width: f32, high: f32, under_header: f32) -> bool {
    width >= LEAST_PAGE.0 && under_header >= LEAST_PAGE.1 && high >= LEAST_MESSAGES
}

/// How long until the next picture may be taken: none once it may.
fn wait(last: Option<Instant>, every: Duration, now: Instant) -> Option<Duration> {
    let left = (last? + every).saturating_duration_since(now);
    (!left.is_zero()).then_some(left)
}

/// Which of `shares` shows, and as which of them: the `chosen` one, else the first.
fn shown_of(shares: &[ShareId], chosen: Option<ShareId>) -> Option<(ShareId, usize)> {
    let at = shares.iter().position(|share| Some(*share) == chosen);
    let at = at.unwrap_or(0);
    Some((*shares.get(at)?, at))
}

/// Who talks, beside the picture's name.
#[derive(Clone, PartialEq, Eq)]
enum Talks {
    /// The one it's a picture of.
    Itself,
    Other(SharedString),
}

/// Who talks, on the picture. It changes often, so it's drawn by itself.
#[derive(Default)]
struct Talker {
    says: Option<Talks>,
    dot: Hsla,
}

impl Render for Talker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let talks = self.says.clone().map(|says| {
            let name = match says {
                Talks::Itself => None,
                Talks::Other(name) => Some(name),
            };
            div()
                .debug_selector(|| "call-in-view-talker".into())
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .children(name.is_some().then(|| div().flex_none().child("·")))
                .child(
                    (div().flex_none().size(px(7.0)))
                        .rounded_full()
                        .bg(self.dot),
                )
                .children(name.map(|name| div().min_w_0().truncate().child(name)))
        });
        div().min_w_0().children(talks)
    }
}

/// What's under a page's header, `body`, beside your call's picture while it `gives` it room.
pub(crate) fn beside_call(gives: bool, body: impl IntoElement) -> Div {
    let body = div()
        .debug_selector(|| "beside-call".into())
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(body);
    let room = gives.then(|| div().flex_none().w(px(ROOM_WIDE)));
    (div().flex_1().min_h_0().w_full().flex())
        .child(body)
        .children(room)
}

/// Draws a page anew after this draw, in which it changed.
pub(crate) fn redraw_after_this<T: 'static>(cx: &mut Context<T>) {
    let page = cx.entity().downgrade();
    cx.defer(move |cx| {
        let _ = page.update(cx, |_, cx| cx.notify());
    });
}

impl Shell {
    /// The share in the corner now, and as which of how many.
    fn share_in_corner(&self) -> Option<(ShareId, usize, usize)> {
        let view = &self.call_in_view;
        (view.away_for.is_none()).then(|| self.share_for_corner())?
    }

    /// The same, wherever you put it away.
    fn share_for_corner(&self) -> Option<(ShareId, usize, usize)> {
        if !self.corner_is_free() {
            return None;
        }
        let view = &self.call_in_view;
        let shares = self.shares_you_watch();
        let (share, at) = shown_of(&shares, view.chosen)?;
        Some((share, at, shares.len()))
    }

    /// Whether the corner may have a picture of your call, if there's one.
    fn corner_is_free(&self) -> bool {
        let view = &self.call_in_view;
        // Most of the time you're in no call, or looking at it.
        if self.call_elsewhere().is_none() || !view.on {
            return false;
        }
        let has_room = match view.place {
            None => false,
            Some(Place::OverMessages) => view.room.get(),
            Some(_) => true,
        };
        has_room && !self.any_popped_out() && !self.others_see_yapp()
    }

    /// The others in your call, without those you blocked.
    fn who_may_show(&self) -> Others {
        let me = self.client.user_id();
        let seats = (self.client.voice_here()).map(|room| self.client.voice_in(room));
        let mut others = Others::default();
        for seat in seats.into_iter().flatten() {
            let user = seat.user_id;
            if user == me || self.client.is_blocked(user) {
                continue;
            }
            others.there.push(user);
            if seat.camera {
                others.on.push(user);
            }
        }
        others
    }

    /// Look at whose camera the corner has. Returns whether that's another one now.
    fn look_at_cameras(&mut self, cx: &mut Context<Self>) -> bool {
        let before = self.call_in_view.look;
        let share = self.share_in_corner();
        // A share goes before a camera, once there's a picture of it.
        let has_share = share.is_some_and(|(share, ..)| self.share_videos.has(share))
            || (share.is_some() && before.is_none());
        let free = self.call_in_view.away_for.is_none() && self.corner_is_free();
        let now = cx.background_executor().now();
        if has_share || !free {
            let view = &mut self.call_in_view;
            view.whose.rest();
            (view.look, view.last_drawn, view.looks) = (None, None, None);
            return before.is_some();
        }
        let others = self.who_may_show();
        let still = !self.corner_in_sight();
        let view = &mut self.call_in_view;
        view.look = view.whose.look(&others, still, now);
        if view.look != before {
            // The new one's first picture is taken at once.
            view.pictured = None;
        }
        // Until its first picture is there.
        let waits = matches!(view.look, Some(Look::Camera(user)) if !self.camera_videos.has(user));
        let since = view.whose.since().filter(|_| waits);
        let first = since.map(|since| since + PICTURE_BY);
        let first = first.filter(|by| *by > now);
        let next = (!still).then(|| view.whose.next(&others)).flatten();
        let next = first.into_iter().chain(next).min();
        if view.looks.as_ref().map(|(at, _)| *at) != next {
            view.looks = next.map(|at| {
                let left = at.saturating_duration_since(now);
                let looks = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(left).await;
                    let _ = this.update(cx, |this, cx| {
                        this.call_in_view.looks = None;
                        cx.notify();
                    });
                });
                (at, looks)
            });
        }
        view.look != before
    }

    /// Whether anybody can see the corner.
    fn corner_in_sight(&self) -> bool {
        self.call_in_view.in_sight && !self.window_covered()
    }

    /// The camera to receive for the corner, and at what size in pixels: the one it shows,
    /// while it can be seen.
    pub(crate) fn camera_for_corner(&self) -> Option<(UserId, TileSize)> {
        let Some(Look::Camera(user)) = self.call_in_view.look else {
            return None;
        };
        let size = size(px(WIDE), px(HIGH));
        self.corner_in_sight()
            .then(|| (user, asked_size(size, self.call_in_view.scale)))
    }

    /// The cameras whose videos the corner still draws.
    pub(crate) fn cameras_in_corner(&self) -> impl Iterator<Item = UserId> {
        let shown = match self.call_in_view.look {
            Some(Look::Camera(user)) => Some(user),
            _ => None,
        };
        let last = self.call_in_view.last_drawn.filter(|_| shown.is_some());
        shown.into_iter().chain(last)
    }

    /// What the corner has now.
    fn in_corner(&self, now: Instant) -> Option<Of> {
        if let Some((share, at, many)) = self.share_in_corner()
            && self.share_videos.has(share)
        {
            return Some(Of::Share(share, at, many));
        }
        let view = &self.call_in_view;
        let user = match view.look? {
            Look::Face(user) => return Some(Of::Face(user)),
            Look::Camera(user) if self.camera_videos.has(user) => return Some(Of::Camera(user)),
            Look::Camera(user) => user,
        };
        // Its first picture is on its way: the last one stays meanwhile, if it may.
        let soon = (view.whose.since()).is_some_and(|since| now < since + PICTURE_BY);
        let last = view.last_drawn.filter(|last| {
            soon && self.camera_videos.has(*last) && self.who_may_show().on.contains(last)
        });
        match last {
            Some(last) => Some(Of::Camera(last)),
            // It comes with a picture, and not with a face.
            None => view.since.map(|_| Of::Face(user)),
        }
    }

    /// The waiting picture of `user`'s camera, if the corner has it and may show a new one.
    pub(crate) fn camera_picture_for_corner(
        &mut self,
        user: UserId,
        cx: &mut Context<Self>,
    ) -> Option<ShareFrame> {
        let (wanted, _) = self.camera_for_corner()?;
        if wanted != user
            || !self.corner_may_take(cx, move |this, cx| this.camera_frame_came(user, cx))
        {
            return None;
        }
        let frame = self.client.camera_frame(user)?;
        self.call_in_view.pictured = Some(cx.background_executor().now());
        Some(frame)
    }

    /// Where it goes on what's open now, if there's room. A dialog lies over it.
    fn place_for_call(&self, window: &Window, cx: &App) -> Option<Place> {
        if self.load_error.is_some() {
            return None;
        }
        let under_header = self.window_is.height - self.theme.layout.header_height;
        let wide = self.room_of_the_page();
        if let Some(docs) = self.docs_page() {
            let docs = docs.read(cx);
            if !docs.has_room_for_call(wide, window) {
                return None;
            }
            if docs.comments_beside(window, cx) {
                return (under_header >= ROOM_HIGH + LEAST_UNDER).then_some(Place::AboveComments);
            }
            return (under_header >= LEAST_PAGE.1).then_some(Place::BesidePage);
        }
        // With less than these their rows are laid out anew, some lower than they were.
        let least = if self.caught_up() {
            None
        } else if self.activity_open() || self.events_open() {
            Some(PLACE_BESIDE_FROM)
        } else if self.friends_open() || self.requests_open() {
            Some(TWO)
        } else {
            None
        };
        if let Some(least) = least {
            let room = wide >= ROOM_WIDE + least && under_header >= LEAST_PAGE.1;
            return room.then_some(Place::BesidePage);
        }
        if self.page_open() {
            return None;
        }
        if self.gone.is_some()
            || self.channel.is_none()
            || self.chat_put_away()
            || !self.chat_in_sight()
        {
            return None;
        }
        match self.beside_for_you(wide) {
            // Its messages keep as much as a small page has.
            Some(chat) => {
                let room = chat >= ROOM_ABOVE && under_header >= ROOM_HIGH + LEAST_PAGE.1;
                room.then_some(Place::AboveChat)
            }
            None => Some(Place::OverMessages),
        }
    }

    /// The open page (`Shell::kept_page`), with your call beside it.
    pub(crate) fn place_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let style = StyleRefinement::default().flex_1().size_full().min_h_0();
        let page = place(&self.sections.page, style, window);
        let page = self.with_way_to_sidebar(page, cx);
        let place = self.call_in_view.place.filter(|place| place.is_on_page());
        let picture = place.and_then(|_| self.render_call_in_view(window, cx));
        let place = place.filter(|_| picture.is_some());
        self.give_room(place, cx);
        let shifted = self.call_in_view.shifted;
        div()
            .debug_selector(|| "the-page".into())
            .relative()
            .flex_1()
            .w_full()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(shifted, |d, shifted| {
                let header = px(self.theme.layout.header_height);
                let top = Rc::new(Cell::new(Pixels::ZERO));
                let measured = top.clone();
                d.on_children_prepainted(move |parts, _, _| {
                    measured.set(parts.first().map_or(Pixels::ZERO, |page| page.top()));
                })
                .capture_any_mouse_down(cx.listener(
                    move |_, press: &MouseDownEvent, window, cx| {
                        let now = cx.background_executor().now();
                        let soon = now.saturating_duration_since(shifted) < NOT_YET;
                        if soon && press.position.y >= top.get() + header {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    },
                ))
            })
            .child(page)
            .children(picture)
            .into_any_element()
    }

    /// What's under the open page's header gives your call's picture its room, or has it back.
    fn give_room(&mut self, place: Option<Place>, cx: &mut Context<Self>) {
        let beside = place == Some(Place::BesidePage);
        let page = if let Some(page) = self.events_page().cloned() {
            page.update(cx, |page, cx| page.make_room_for_call(beside, cx));
            page.entity_id()
        } else if let Some(page) = self.docs_page().cloned() {
            let room = self.room_beside_the_button();
            page.update(cx, |page, cx| {
                page.make_room_for_call(place, cx);
                page.is_as_wide(room, cx);
            });
            page.entity_id()
        } else if let Some(page) = self.requests.as_ref().map(|open| open.page.clone()) {
            page.update(cx, |page, cx| page.make_room_for_call(beside, cx));
            page.entity_id()
        } else if let Some(page) = self.friends.as_ref().map(|open| open.page.clone()) {
            page.update(cx, |page, cx| page.make_room_for_call(beside, cx));
            page.entity_id()
        } else if let Some(page) = self.activity_list().cloned() {
            page.update(cx, |page, cx| page.make_room_for_call(beside, cx));
            page.entity_id()
        } else {
            return;
        };
        let view = &mut self.call_in_view;
        let was = view.given.replace((page, place.is_some()));
        // The same page, and a share began or ended.
        view.shifted = match was {
            Some((same, had)) if same == page && had == place.is_some() => view.shifted,
            Some((same, _)) if same == page => Some(cx.background_executor().now()),
            _ => None,
        };
    }

    /// Whether the corner has a picture of your call: its box has none then.
    pub(crate) fn call_is_in_corner(&self) -> bool {
        (self.share_in_corner()).is_some_and(|(share, ..)| self.share_videos.has(share))
    }

    /// Whether others can see YAPP in what you share, or may: they'd see the call's picture.
    fn others_see_yapp(&self) -> bool {
        let seen = |slot| self.yapp_seen_in(slot).is_some_and(YappSeen::warns);
        ShareSlot::BOTH.into_iter().any(seen)
    }

    /// The waiting picture of `share`, if the corner has it and may show a new one; one that
    /// came too soon is taken once it may. `Err`: the corner isn't there.
    pub(crate) fn picture_for_corner(
        &mut self,
        share: ShareId,
        cx: &mut Context<Self>,
    ) -> Result<Option<ShareFrame>, ()> {
        let (shown, ..) = self.share_in_corner().ok_or(())?;
        // Nobody would see it: it waits for the next draw.
        if shown != share || !self.corner_in_sight() {
            return Ok(None);
        }
        if !self.corner_may_take(cx, move |this, cx| this.share_frame_came(share, cx)) {
            return Ok(None);
        }
        let frame = self.client.share_frame(share);
        if frame.is_some() {
            self.call_in_view.pictured = Some(cx.background_executor().now());
        }
        Ok(frame)
    }

    /// Whether it's time for a new picture. If not, it's asked for `again` once it is.
    fn corner_may_take(
        &mut self,
        cx: &mut Context<Self>,
        again: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) -> bool {
        let every = match (cx.reduce_motion(), self.call_in_view.read_aloud) {
            (true, _) => EVERY_STILL,
            (false, true) => EVERY_READ_ALOUD,
            (false, false) => EVERY,
        };
        let now = cx.background_executor().now();
        if let Some(left) = wait(self.call_in_view.pictured, every, now) {
            if self.call_in_view.next.is_none() {
                self.call_in_view.next = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(left).await;
                    let _ = this.update(cx, |this, cx| {
                        this.call_in_view.next = None;
                        again(this, cx);
                    });
                }));
            }
            return false;
        }
        true
    }

    /// Before each draw: what the corner goes by.
    pub(crate) fn settle_call_in_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        let place = (self.client.voice_here()).and_then(|_| self.place_for_call(window, cx));
        let view = &mut self.call_in_view;
        view.place = place;
        // In no call there's nothing to know, and nothing is read.
        let Some(call) = self.client.voice_here() else {
            view.away_for = None;
            view.chosen = None;
            view.whose.forget();
            (view.look, view.last_drawn, view.looks) = (None, None, None);
            return;
        };
        view.scale = window.scale_factor();
        view.on = self.client.keeps_call_in_view();
        view.read_aloud = window.is_a11y_active();
        let large = self.enlarged_share;
        if view.was_large != large {
            view.was_large = large;
            view.chosen = large.or(view.chosen);
        }
        // Put away for that call only.
        if view.away_for != Some(call) {
            view.away_for = None;
        }
        self.look_at_cameras(cx);
    }

    /// Someone began or stopped talking: the picture says who.
    /// Whose camera is there may change with it, also for when you leave the call's page.
    pub(crate) fn talker_changed(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let speakers = self.client.speakers().into_iter();
        let speaking: Vec<UserId> = speakers.map(|speaker| speaker.user).collect();
        self.call_in_view.whose.hear(&speaking, now);
        if self.call_in_view.look.is_some() && self.look_at_cameras(cx) {
            cx.notify();
        }
        if self.call_in_view.since.is_none() {
            return;
        }
        let says = self.who_talks(self.in_corner(now));
        self.call_in_view.talker.update(cx, |talker, cx| {
            if talker.says != says {
                talker.says = says;
                cx.notify();
            }
        });
    }

    /// Who talks beside what's shown: the one it's `of`, else the first of the others.
    fn who_talks(&self, of: Option<Of>) -> Option<Talks> {
        if let Some(Of::Camera(user) | Of::Face(user)) = of
            && self.client.speakers().iter().any(|s| s.user == user)
        {
            return Some(Talks::Itself);
        }
        let me = self.client.user_id();
        let speakers = self.client.speakers().into_iter();
        let mut others = speakers.filter(|s| s.user != me && !self.client.is_blocked(s.user));
        let other = others.next()?;
        Some(Talks::Other(self.name_in_call(other.user).into()))
    }

    /// Put it away for this call.
    fn put_call_away(&mut self, cx: &mut Context<Self>) {
        self.call_in_view.away_for = self.client.voice_here();
        cx.notify();
    }

    /// Whether you put it away, and it would be there otherwise.
    pub(crate) fn call_picture_is_away(&self) -> bool {
        self.call_in_view.away_for.is_some()
            && self.corner_is_free()
            && (self.share_for_corner().is_some() || !self.who_may_show().on.is_empty())
    }

    /// "Show the call's picture": back after X.
    pub(crate) fn show_call_picture(&mut self, cx: &mut Context<Self>) {
        self.call_in_view.away_for = None;
        cx.notify();
    }

    /// The other of two shares, or the next or the last of more.
    fn step_in_corner(&mut self, forward: bool, cx: &mut Context<Self>) {
        let shares = self.shares_you_watch();
        let Some((_, at)) = shown_of(&shares, self.call_in_view.chosen) else {
            return;
        };
        let step = if forward { 1 } else { shares.len() - 1 };
        self.call_in_view.chosen = shares.get((at + step) % shares.len()).copied();
        // At once, whenever the last picture was.
        self.call_in_view.pictured = None;
        cx.notify();
    }

    /// `messages`, with your call in their corner.
    pub(crate) fn with_call_in_view(
        &mut self,
        messages: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = match self.call_in_view.place {
            // The page over the messages has it.
            Some(place) if place.is_on_page() => None,
            _ => self.render_call_in_view(window, cx),
        };
        let view = &self.call_in_view;
        if view.place == Some(Place::AboveChat) {
            let room = picture.map(|picture| {
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(ROOM_HIGH))
                    .border_b_1()
                    .border_color(self.theme.colors.line)
                    .child(picture)
            });
            return div()
                .flex_1()
                .w_full()
                .min_h_0()
                .flex()
                .flex_col()
                .children(room)
                .child(messages)
                .into_any_element();
        }
        let (place, room) = (view.messages.clone(), view.room.clone());
        let this = cx.entity().downgrade();
        let window_high = window.viewport_size().height;
        div()
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .on_children_prepainted(move |parts, window, cx| {
                let Some(at) = parts.first().copied() else {
                    return;
                };
                place.set(at);
                let under_header = f32::from(window_high - at.top());
                let (wide, high) = (f32::from(at.size.width), f32::from(at.size.height));
                let has = has_room(wide, high, under_header);
                if room.replace(has) == has {
                    return;
                }
                // Afterwards: it is being drawn now.
                let this = this.clone();
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                });
            })
            .child(messages)
            .children(picture)
            .into_any_element()
    }

    /// The picture itself.
    fn render_of(&mut self, of: Of, cx: &mut Context<Self>) -> Option<AnyElement> {
        let user = match of {
            Of::Share(share, ..) => {
                let video = self.share_videos.draw(share, Fit::Whole, cx)?;
                return Some(video.into_any_element());
            }
            Of::Camera(user) => {
                self.call_in_view.last_drawn = Some(user);
                let video = self.camera_videos.draw(user, Fit::Filled, cx)?;
                return Some(video.into_any_element());
            }
            Of::Face(user) => user,
        };
        let person = self.client.known_user(user);
        let person = person.unwrap_or_else(|| stranger(user));
        let face = div()
            .debug_selector(|| "call-in-view-face".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(self.render_avatar(&person, FACE, cx));
        Some(face.into_any_element())
    }

    fn render_call_in_view(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = cx.background_executor().now();
        let Some(of) = self.in_corner(now) else {
            self.call_in_view.since = None;
            self.call_in_view._wakes = None;
            return None;
        };
        let picture = self.render_of(of, cx)?;
        let place = self.call_in_view.place?;
        // Somewhere else it came anew.
        let since = match self.call_in_view.since {
            Some((there, since)) if there == place => since,
            _ => {
                self.call_in_view._wakes = None;
                self.call_in_view.since = Some((place, now));
                now
            }
        };
        let awake = now.saturating_duration_since(since) >= NOT_YET;
        if !awake && self.call_in_view._wakes.is_none() {
            self.call_in_view._wakes = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOT_YET).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        let t = self.theme;
        let c = t.colors;
        let says = self.who_talks(Some(of));
        self.call_in_view.talker.update(cx, |talker, _| {
            talker.says = says;
            talker.dot = c.success;
        });
        // What it says on it, and what a screen reader says.
        let (whose, spoken) = match of {
            Of::Share(share, ..) => (self.whose_share(share), self.whose_share(share)),
            Of::Camera(user) => {
                let name = self.name_in_call(user);
                (name.clone(), format!("{name}'s camera"))
            }
            Of::Face(user) => (self.name_in_call(user), self.name_in_call(user)),
        };
        let (at, many) = match of {
            Of::Share(_, at, many) => (at, many),
            Of::Camera(_) | Of::Face(_) => (0, 1),
        };
        let sign = match of {
            Of::Share(..) => Some(Icon::Share),
            Of::Camera(_) => Some(Icon::Camera),
            Of::Face(_) => None,
        };
        let room = self.call_name(self.client.voice_here()?);
        let said = format!("The call in {room}, {spoken}. Back to the call");
        let keys = match many {
            0 | 1 => "H puts it away for this call.",
            _ => "H puts it away for this call. Left and Right show another share.",
        };
        let on_picture = || {
            div()
                .absolute()
                .rounded(px(t.radius.sm))
                .bg(c.panel.opacity(0.9))
                .text_size(px(t.size.caption))
                .text_color(c.text)
        };
        let label = on_picture()
            .debug_selector(|| "call-in-view-label".into())
            .left(px(6.0))
            .bottom(px(6.0))
            // Clear of "1 of 2".
            .max_w(px(WIDE - if many > 1 { 72.0 } else { 12.0 }))
            .px(px(7.0))
            .py(px(2.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .children(sign.map(|sign| icon(sign, 13.0, c.muted)))
            .child(div().min_w_0().truncate().child(whose.clone()))
            .child(self.call_in_view.talker.clone());
        let keys_on_it = self.call_in_view.keys.clone();
        let has_keys = keys_on_it.is_focused(window);
        let close = IconButton::new("call-in-view-close", Icon::Close, "Put it away")
            .hint("Put it away for this call")
            .build(&t)
            .debug_selector(|| "call-in-view-close".into())
            .tab_stop(false)
            .size(px(26.0))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.put_call_away(cx);
            }));
        let close = on_picture()
            .top(px(6.0))
            .right(px(6.0))
            .when(!has_keys, |d| {
                d.invisible().group_hover(GROUP, |s| s.visible())
            })
            .child(close);
        let other = (many > 1).then(|| {
            let which = format!("{} of {many}", at + 1);
            let says = format!("{whose}, {which}. Show another");
            on_picture()
                .id("call-in-view-other")
                .debug_selector(|| "call-in-view-other".into())
                .role(Role::Button)
                .aria_label(SharedString::from(says))
                .right(px(6.0))
                .bottom(px(6.0))
                .px(px(7.0))
                .py(px(2.0))
                .child(which)
                .when(awake, |d| {
                    keeps_focus(d)
                        .cursor_pointer()
                        .hover(|s| s.bg(c.panel))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.step_in_corner(true, cx);
                        }))
                })
        });
        let picture = div()
            .id("call-in-view")
            .debug_selector(|| "call-in-view".into())
            .role(Role::Button)
            .aria_label(SharedString::from(said))
            .aria_description(keys)
            .relative()
            .w(px(WIDE))
            .h(px(HIGH))
            .rounded(px(t.radius.lg))
            .overflow_hidden()
            .bg(c.rail)
            .child(picture)
            .children(rounded_off(t.radius.lg, c.bg, &t))
            .child(label)
            .children(other);
        let lower = match place {
            Place::OverMessages if self.new_bar_shows() => UNDER_BAR,
            Place::BesidePage | Place::AboveComments => t.layout.header_height,
            Place::OverMessages | Place::AboveChat => 0.0,
        };
        let rim = div()
            .absolute()
            .top(px(FROM_EDGE - RIM + lower))
            .right(px(FROM_EDGE - RIM))
            .p(px(RIM - 1.0))
            .border_1()
            .border_color(c.edge)
            .rounded(px(t.radius.lg + RIM))
            .bg(c.bg)
            .shadow_lg();
        // It came by itself just now: a press meant for the page goes there.
        if !awake {
            return Some(rim.child(picture).into_any_element());
        }
        let picture = keeps_focus(picture.track_focus(&keys_on_it.tab_stop(true)))
            .group(GROUP)
            .cursor_pointer()
            .block_mouse_except_scroll()
            .child(close)
            .on_key_down(cx.listener(move |this, key: &KeyDownEvent, window, cx| {
                if key.keystroke.modifiers.modified() {
                    return;
                }
                match key.keystroke.key.as_str() {
                    "h" => {
                        this.put_call_away(cx);
                        if !this.focus_page(window, cx) {
                            this.focus_composer(window, cx);
                        }
                    }
                    key @ ("left" | "right") if many > 1 => this.step_in_corner(key == "right", cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .focus_visible(|s| s.border_2().border_color(c.focus_ring))
            .on_click(cx.listener(|this, _, window, cx| this.back_to_call(window, cx)));
        Some(rim.child(picture).into_any_element())
    }
}
