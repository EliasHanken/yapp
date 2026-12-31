//! Your call while you read something else (issue #1026): the screen you watch lies in the
//! top right corner of the messages. A press goes back to the call, X puts the picture away
//! for this call, and a setting for good. It lies over the messages alone, so never on the
//! message box, a thread or the details, and moves nothing.
//!
//! It costs a picture, at most fifteen times a second: that draws the video again, and not
//! the sections beside it (`sections.rs`). None is taken while nobody could see it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Entity, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::{ShareFrame, ShareId};
use yapp_domain::ChannelId;
use yapp_protocol::share::ShareSlot;

use crate::icons::{Icon, icon};
use crate::live_call::rounded_off;
use crate::one_sign::YappSeen;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::ui::focus::keeps_focus;
use crate::ui::icon_button::IconButton;

#[cfg(test)]
mod tests;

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
/// How long a press goes to what's under it, after it came by itself.
const NOT_YET: Duration = Duration::from_millis(500);
/// What shows with the pointer on it.
const GROUP: &str = "call-in-view";

/// The picture's place, and what you did with it.
pub(crate) struct CallInView {
    /// Whether the setting is on, as of the last draw.
    on: bool,
    /// Where the messages were last drawn.
    messages: Rc<Cell<Bounds<Pixels>>>,
    /// Whether the page they're on had room, as of the last draw.
    room: Rc<Cell<bool>>,
    /// Since when it's there.
    since: Option<Instant>,
    _wakes: Option<Task<()>>,
    /// When it last took a picture, and when it looks for the next.
    pictured: Option<Instant>,
    next: Option<Task<()>>,
    /// The call you put it away for.
    away_for: Option<ChannelId>,
    /// Of several shares: the one you had large, or went to here.
    chosen: Option<ShareId>,
    was_large: Option<ShareId>,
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
            since: None,
            _wakes: None,
            pictured: None,
            next: None,
            away_for: None,
            chosen: None,
            was_large: None,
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

/// Who talks, on the picture. It changes often, so it's drawn by itself.
#[derive(Default)]
struct Talker {
    name: Option<SharedString>,
    dot: Hsla,
}

impl Render for Talker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let talks = self.name.clone().map(|name| {
            div()
                .debug_selector(|| "call-in-view-talker".into())
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().flex_none().child("·"))
                .child(
                    (div().flex_none().size(px(7.0)))
                        .rounded_full()
                        .bg(self.dot),
                )
                .child(div().min_w_0().truncate().child(name))
        });
        div().min_w_0().children(talks)
    }
}

impl Shell {
    /// The share in the corner now, and as which of how many.
    fn share_in_corner(&self) -> Option<(ShareId, usize, usize)> {
        let view = &self.call_in_view;
        (view.away_for.is_none()).then(|| self.share_for_corner())?
    }

    /// The same, wherever you put it away.
    fn share_for_corner(&self) -> Option<(ShareId, usize, usize)> {
        // Most of the time you're in no call, or looking at it.
        self.call_elsewhere()?;
        let view = &self.call_in_view;
        if !view.on || !view.room.get() || self.any_popped_out() || self.others_see_yapp() {
            return None;
        }
        // Over a channel's messages alone, for now. A dialog lies over it.
        if self.load_error.is_some()
            || self.gone.is_some()
            || self.channel.is_none()
            || self.chat_put_away()
            || !self.chat_in_sight()
        {
            return None;
        }
        let shares = self.shares_you_watch();
        let (share, at) = shown_of(&shares, view.chosen)?;
        Some((share, at, shares.len()))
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
        if shown != share || !self.call_in_view.in_sight || self.window_covered() {
            return Ok(None);
        }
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
                        this.share_frame_came(share, cx);
                    });
                }));
            }
            return Ok(None);
        }
        let frame = self.client.share_frame(share);
        if frame.is_some() {
            self.call_in_view.pictured = Some(now);
        }
        Ok(frame)
    }

    /// Before each draw: what the corner goes by.
    pub(crate) fn settle_call_in_view(&mut self, window: &Window) {
        let view = &mut self.call_in_view;
        // In no call there's nothing to know, and nothing is read.
        let Some(call) = self.client.voice_here() else {
            view.away_for = None;
            view.chosen = None;
            return;
        };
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
    }

    /// Someone began or stopped talking: the picture says who.
    pub(crate) fn talker_changed(&self, cx: &mut Context<Self>) {
        if self.call_in_view.since.is_none() {
            return;
        }
        let name = self.who_talks();
        self.call_in_view.talker.update(cx, |talker, cx| {
            if talker.name != name {
                talker.name = name;
                cx.notify();
            }
        });
    }

    /// The first of the others who talks.
    fn who_talks(&self) -> Option<SharedString> {
        let me = self.client.user_id();
        let speakers = self.client.speakers().into_iter();
        let mut others = speakers.filter(|s| s.user != me && !self.client.is_blocked(s.user));
        others.next().map(|s| self.name_in_call(s.user).into())
    }

    /// Put it away for this call.
    fn put_call_away(&mut self, cx: &mut Context<Self>) {
        self.call_in_view.away_for = self.client.voice_here();
        cx.notify();
    }

    /// Whether you put it away, and it would be there otherwise.
    pub(crate) fn call_picture_is_away(&self) -> bool {
        self.call_in_view.away_for.is_some() && self.share_for_corner().is_some()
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
        let picture = self.render_call_in_view(window, cx);
        let view = &self.call_in_view;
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

    fn render_call_in_view(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = (self.share_in_corner())
            .and_then(|shown| Some((shown, self.share_videos.draw(shown.0, Fit::Whole, cx)?)));
        let Some(((share, at, many), video)) = shown else {
            self.call_in_view.since = None;
            self.call_in_view._wakes = None;
            return None;
        };
        let now = cx.background_executor().now();
        let since = *self.call_in_view.since.get_or_insert(now);
        let awake = now.saturating_duration_since(since) >= NOT_YET;
        if !awake && self.call_in_view._wakes.is_none() {
            self.call_in_view._wakes = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOT_YET).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        let t = self.theme;
        let c = t.colors;
        let who = self.who_talks();
        self.call_in_view.talker.update(cx, |talker, _| {
            talker.name = who;
            talker.dot = c.success;
        });
        let whose = self.whose_share(share);
        let room = self.call_name(self.client.voice_here()?);
        let said = format!("The call in {room}, {whose}. Back to the call");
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
            .child(icon(Icon::Share, 13.0, c.muted))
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
            .child(video)
            .children(rounded_off(t.radius.lg, c.bg, &t))
            .child(label)
            .children(other);
        let lower = match self.new_bar_shows() {
            true => UNDER_BAR,
            false => 0.0,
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
                        this.focus_composer(window, cx);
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
