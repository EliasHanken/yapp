//! The people you talk with, at the bottom of the rail
//! (docs/plans/2026-12-29-faces-in-the-rail.md): at most four faces, over your call when
//! that's there. Who has which spot is `spots.rs`'s. A press opens the conversation, and a
//! right-click has the menu of that person or group, with Keep here.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, ParentElement as _, Pixels, Point,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::YourCamera;
use yapp_client_core::waves::Wave;
use yapp_domain::{ChannelId, Status, UserId};

use crate::ahead;
use crate::channel_menu::opening::Place;
use crate::double_click::On;
use crate::people::{conversation_name, is_deleted};
use crate::person_menu::MenuPlace;
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::status;
use crate::theme::Theme;
use crate::ui::avatar::{self, AvatarSize};
use crate::ui::focus::reachable;
use crate::ui::menu::ShowMenu;
use crate::ui::tooltip::Tooltip;
use crate::workspace_icon::corner;
use crate::workspace_menu::Hangs;

mod spots;
#[cfg(test)]
mod tests;

/// Around a face: a gap, then the ring while its conversation is open.
const AROUND: f32 = 4.0;
/// Each of a group's two pictures.
const OF_A_GROUP: f32 = 16.0;
/// The line over the faces and the room around them.
const HEAD: f32 = 13.0;
/// What the workspaces keep: three of them, and a little.
const WORKSPACES: f32 = 140.0;
/// The call at the bottom, and what a camera adds to it (`Shell::render_call_in_rail`).
const CALL: f32 = 116.0;
const CAMERA: f32 = 32.0;
/// How long after coming online they wait for the messages this device missed, before they
/// come in the order known by then.
const WAITS: Duration = Duration::from_secs(10);

/// How high a face is, with what's around it.
fn height() -> f32 {
    AvatarSize::Message.px() + 2.0 * AROUND
}

/// How many faces there's room for in a window this `high`, over a `call` this high.
fn room(high: f32, call: f32) -> usize {
    let left = high - call - WORKSPACES - HEAD;
    (left.max(0.0) / height()) as usize
}

/// How high your call's place is, in the rail.
#[derive(Clone, Copy, Default, PartialEq)]
struct CallsPlace {
    call: f32,
    /// Under the faces, where the call is unless that would push them away under a hand.
    under: f32,
    /// Over them. Only while a hand is on the rail.
    over: f32,
}

impl CallsPlace {
    /// The call is this high now. With a hand on the rail (`held`) nothing goes to where
    /// something else was: a place only gets larger, and empty.
    fn settle(&mut self, call: f32, held: bool) {
        self.call = call;
        if !held {
            (self.under, self.over) = (call, 0.0);
        } else if call > self.under {
            self.over = self.over.max(call);
        }
    }

    /// Whether the call is over the faces.
    fn is_over(&self) -> bool {
        self.call > self.under
    }
}

pub(crate) struct Faces {
    /// The place of each conversation by who talked last, from the last one on.
    lately: HashMap<ChannelId, usize>,
    /// Those who may have a face, who talked last first.
    may: Vec<ChannelId>,
    /// This device has the messages it missed, so it knows who talked last. Until then
    /// nobody comes or goes.
    caught_up: bool,
    /// Since it's online, it won't wait for them much longer.
    waits: Option<Task<()>>,
    /// Those in sight, from the bottom up.
    shown: Vec<ChannelId>,
    /// How high the window was then.
    high: f32,
    call: CallsPlace,
    keys: HashMap<ChannelId, FocusHandle>,
    /// Holds everything in the rail.
    pub(crate) around: FocusHandle,
    /// The pointer is on the rail, or on what lies over it.
    pointed_at: bool,
}

impl Faces {
    pub(crate) fn new(cx: &App) -> Self {
        Faces {
            lately: HashMap::new(),
            may: Vec::new(),
            caught_up: false,
            waits: None,
            shown: Vec::new(),
            high: 0.0,
            call: CallsPlace::default(),
            keys: HashMap::new(),
            around: cx.focus_handle(),
            pointed_at: false,
        }
    }

    /// `lately`: your conversations, who talked last first.
    fn talked(&mut self, lately: Vec<ChannelId>) {
        self.lately = lately.into_iter().zip(0..).collect();
    }

    /// From now on this device misses messages, until it has caught up again.
    pub(crate) fn miss_messages(&mut self) {
        self.caught_up = false;
        self.waits = None;
    }

    /// Whether `channel` has a face that's drawn, not only the empty place of one.
    fn is_drawn(&self, channel: ChannelId) -> bool {
        self.shows(channel) && self.may.contains(&channel)
    }

    /// Whether one of them has the keys.
    pub(crate) fn has_keys(&self, window: &Window) -> bool {
        self.keys.values().any(|keys| keys.is_focused(window))
    }

    pub(crate) fn shows(&self, channel: ChannelId) -> bool {
        self.shown.contains(&channel)
    }
}

/// What a screen reader hears of a face: "Maya, online, new messages".
fn spoken(name: &str, status: Option<Status>, more: &[&str]) -> SharedString {
    let status = status.filter(|status| *status != Status::Unknown);
    let status = status.map(|status| status::label(status).to_lowercase());
    let mut said = vec![name.to_owned()];
    said.extend(status);
    said.extend(more.iter().map(|one| (*one).to_owned()));
    said.join(", ").into()
}

impl Shell {
    /// Who talked with you last may be another now.
    pub(crate) fn read_who_talked_lately(&mut self) {
        match self.client.directs_lately() {
            Ok(lately) => self.faces.talked(lately),
            Err(e) => log::warn!("reading who you talked with last: {e}"),
        }
        self.look_who_may_have_a_face();
        // Only once it's online does it know what there is to catch up on.
        let online = self.client.connection() == ConnectionState::Online;
        if !self.faces.caught_up && online && !self.directs.is_empty() {
            self.faces.caught_up = self.client.holds_directs().unwrap_or_else(|e| {
                log::warn!("reading whether your conversations are here: {e}");
                true
            });
        }
    }

    /// Your conversations, who talked last in them or whom you blocked changed. Not with each
    /// draw: a video draws the window with every picture.
    pub(crate) fn look_who_may_have_a_face(&mut self) {
        self.faces.may = self.may_have_a_face();
    }

    /// Those who may have a face, who talked last first.
    fn may_have_a_face(&self) -> Vec<ChannelId> {
        let mut may: Vec<_> = (self.directs.iter())
            .filter(|direct| match direct.others.as_slice() {
                // Also with nobody left in it.
                others if others.iter().all(is_deleted) => false,
                [one] => !self.client.is_blocked(one.id),
                _ => true,
            })
            .map(|direct| direct.id)
            .collect();
        let lately = &self.faces.lately;
        may.sort_by_key(|c| lately.get(c).copied().unwrap_or(usize::MAX));
        may
    }

    /// A hand is on the rail: nothing on it moves or changes places.
    fn rail_in_use(&self, window: &Window, cx: &App) -> bool {
        let menu = self.workspace_menu.target().map(|menu| menu.from) == Some(Hangs::Rail);
        let person = self.person_menu.target().map(|target| target.place);
        let group = self.channel_menu.target().map(|target| target.place);
        self.faces.pointed_at
            || self.faces.around.contains_focused(window, cx)
            || menu
            || matches!(person, Some(MenuPlace::Face(_)))
            || group == Some(Place::Rail)
    }

    /// Hears the pointer in all the window: on the rail it counts also when a menu or
    /// Settings lies over that, as it's still there once they've gone.
    pub(crate) fn watch_pointer_on_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let shell = cx.weak_entity();
        let wide = px(self.theme.layout.rail_width);
        let tell = move |at: Option<Point<Pixels>>, cx: &mut App| {
            let on = at.is_some_and(|at| at.x >= px(0.0) && at.x < wide);
            let _ = shell.update(cx, |shell, cx| shell.points_at_rail(on, cx));
        };
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let (moves, presses, leaves) = (tell.clone(), tell.clone(), tell);
                window.on_mouse_event(move |to: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        moves(Some(to.position), cx)
                    }
                });
                window.on_mouse_event(move |press: &MouseDownEvent, phase, _, cx| {
                    if phase.capture() {
                        presses(Some(press.position), cx)
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase.capture() {
                        leaves(None, cx)
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// The pointer is on the rail, or has left it.
    pub(crate) fn points_at_rail(&mut self, on: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.faces.pointed_at, on) && !on {
            // Who waited for it has a face now.
            cx.notify();
        }
    }

    /// Whether this device knows who talked last. Once online it gives up waiting for that in
    /// a while.
    fn knows_who_talked(&mut self, cx: &mut Context<Self>) -> bool {
        let online = self.client.connection() == ConnectionState::Online;
        if !self.faces.caught_up && online && self.faces.waits.is_none() {
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(WAITS).await;
                let _ = this.update(cx, |this, cx| {
                    this.faces.caught_up = true;
                    cx.notify();
                });
            });
            self.faces.waits = Some(wait);
        }
        self.faces.caught_up
    }

    /// Before each draw: who has a face, which of them there's room for, and where your call
    /// is.
    pub(crate) fn settle_faces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut keys = self.faces.keys.iter();
        let keyed = keys.find(|(_, keys)| keys.is_focused(window));
        let keyed = keyed.map(|(channel, _)| *channel);
        let before = self.faces.shown.clone();
        let call = match self.sidebar_is() == Sits::Away && self.client.my_voice_channel().is_some()
        {
            true if self.client.camera() == YourCamera::Off => CALL,
            true => CALL + CAMERA,
            false => 0.0,
        };
        let high = self.window_is.height;
        let in_use = self.rail_in_use(window, cx);
        // With the window's height all of them move anyway.
        let held = in_use && high == self.faces.high;
        self.faces.high = high;
        self.faces.call.settle(call, held);
        // Without any conversation they aren't known yet, and what's kept isn't to be lost.
        let known = !self.faces.may.is_empty() && self.knows_who_talked(cx);
        if known && (!in_use || self.left_at.faces.is_empty()) {
            let may = &self.faces.may;
            if spots::settle(&mut self.left_at.faces, may) {
                self.keep_left_at();
            }
        }
        if !held || self.faces.shown.is_empty() {
            let new = |c| self.has_news(c);
            let room = room(high, call);
            self.faces.shown = spots::fit(&self.left_at.faces, &self.faces.may, room, new);
        }
        let shown = &self.faces.shown;
        self.faces.keys.retain(|c, _| shown.contains(c));
        for channel in shown {
            let keys = || cx.focus_handle().tab_stop(true);
            self.faces.keys.entry(*channel).or_insert_with(keys);
        }
        if let Some(channel) = keyed
            && !self.faces.is_drawn(channel)
        {
            self.keys_leave_face(channel, &before, window, cx);
        }
    }

    /// `channel`'s face had the keys and went, as when you blocked them from its menu: the
    /// keys go to the next of those that were there `before`, or else to the message box.
    fn keys_leave_face(
        &self,
        channel: ChannelId,
        before: &[ChannelId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = before.iter().position(|one| *one == channel);
        // From the bottom up, and Tab goes down.
        let (below, above) = before.split_at(at.unwrap_or(0));
        let mut others = below.iter().rev().chain(above);
        let next = others.find(|one| self.faces.is_drawn(**one));
        if let Some(keys) = next.and_then(|one| self.faces.keys.get(one)) {
            return window.focus(keys, cx);
        }
        let other = self.one_to_one();
        match other.is_some_and(|other| self.client.is_blocked(other.id)) {
            // There's no message box with someone you've blocked.
            true => window.focus(&self.focus, cx),
            false => self.focus_where_you_were(window, cx),
        }
    }

    /// Whether the conversation `channel` has a dot: new messages, and it isn't muted.
    fn has_news(&self, channel: ChannelId) -> bool {
        let mut directs = self.directs.iter();
        directs.any(|d| d.id == channel && d.unread > 0 && !d.muted)
    }

    /// Whether `user` has a face in sight, which says that they wave.
    pub(crate) fn has_a_face(&self, user: UserId) -> bool {
        let with = |d: &&DirectView| matches!(d.others.as_slice(), [one] if one.id == user);
        let direct = self.directs.iter().find(with);
        direct.is_some_and(|direct| self.faces.shows(direct.id))
    }

    /// Whether `channel`'s face keeps its spot.
    pub(crate) fn keeps_face(&self, channel: ChannelId) -> bool {
        let mut faces = self.left_at.faces.iter();
        faces.any(|face| face.channel == channel && face.kept)
    }

    /// `channel`'s face keeps its spot from now on, or no longer.
    pub(crate) fn keep_face(&mut self, channel: ChannelId, keep: bool, cx: &mut Context<Self>) {
        let mut faces = self.left_at.faces.iter_mut();
        if let Some(face) = faces.find(|face| face.channel == channel) {
            face.kept = keep;
            self.keep_left_at();
            cx.notify();
        }
    }

    /// What's under the workspaces: the faces, and your call under them. The other way round,
    /// or with nothing in one of the places, while a hand is there.
    pub(crate) fn render_foot_of_rail(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let faces = self.render_people_in_rail(cx);
        let mut call = self.render_call_in_rail(cx);
        let CallsPlace { under, over, .. } = self.faces.call;
        let place = |high: f32, call: Option<AnyElement>| {
            (high > 0.0).then(|| {
                let place = div()
                    .flex_none()
                    .h(px(high))
                    .flex()
                    .flex_col()
                    .justify_end();
                place.children(call).into_any_element()
            })
        };
        let above = place(over, call.take_if(|_| self.faces.call.is_over()));
        let below = place(under, call);
        [above, faces, below].into_iter().flatten().collect()
    }

    /// The faces, under the workspaces.
    pub(crate) fn render_people_in_rail(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        // From the top down.
        let shown: Vec<_> = self.faces.shown.iter().rev().copied().collect();
        if !shown.iter().any(|channel| self.faces.may.contains(channel)) {
            return None;
        }
        let faces = shown.into_iter().map(|channel| {
            let direct = self.directs.iter().find(|d| d.id == channel).cloned();
            match direct.filter(|_| self.faces.may.contains(&channel)) {
                Some(direct) => self.render_face(&direct, cx),
                // It went under the hand: its place stays until that has left.
                None => div().flex_none().size(px(height())).into_any_element(),
            }
        });
        let faces: Vec<_> = faces.collect();
        Some(
            div()
                .flex_none()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .pb(Theme::space(1))
                .child(
                    div()
                        .flex_none()
                        .w(px(24.0))
                        .h(px(1.0))
                        .mb(Theme::space(2))
                        .bg(t.colors.line),
                )
                .child(
                    div()
                        .id("faces")
                        .debug_selector(|| "faces".into())
                        .role(Role::List)
                        .aria_label("People you talk with")
                        .flex()
                        .flex_col()
                        .items_center()
                        .children(faces),
                )
                .into_any_element(),
        )
    }

    /// A click on a face opens the conversation and no more: it doesn't say whether there's a
    /// call to join. A second press is for what the first was on, which may have gone.
    fn face_clicked(
        &mut self,
        channel: ChannelId,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = self.first_click.doubled_by(click, On::Face(channel), None);
        if click.is_keyboard() || click.click_count() < 2 || first.is_some() {
            self.go_and_write_unless_keyed(click, window, cx, move |this, cx| {
                this.select_channel(channel, cx)
            });
        }
    }

    fn render_face(&mut self, direct: &DirectView, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let channel = direct.id;
        let name = conversation_name(&direct.others);
        let size = AvatarSize::Message;
        let (picture, person) = match direct.others.as_slice() {
            [one] => {
                let picture = self.render_avatar(one, size.px(), cx);
                let shown = self.client.status_of(one.id);
                let picture = avatar::with_status(picture, size, shown, c.rail, &t);
                (picture, Some((one.clone(), shown)))
            }
            others => {
                let [behind, front] =
                    [0, 1].map(|at| self.render_avatar(&others[at], OF_A_GROUP, cx));
                let both = div()
                    .relative()
                    .size(px(size.px()))
                    .child(div().absolute().top_0().left_0().child(behind))
                    .child(
                        // Cut out of the one behind it.
                        div()
                            .absolute()
                            .right(px(-2.0))
                            .bottom(px(-2.0))
                            .rounded(px(corner(OF_A_GROUP) + 2.0))
                            .border_2()
                            .border_color(c.rail)
                            .bg(c.rail)
                            .child(front),
                    );
                (both.into_any_element(), None)
            }
        };
        let news = self.has_news(channel);
        let waves =
            (person.as_ref()).is_some_and(|(one, _)| self.client.wave_with(one.id) == Wave::Theirs);
        let open = self.channel == Some(channel) && !self.page_open();
        let more = [
            (person.is_none(), "group"),
            (open, "open"),
            (waves, "waves at you"),
            (news, "new messages"),
            (direct.muted, "muted"),
            (self.keeps_face(channel), "kept"),
        ];
        let more: Vec<_> = (more.into_iter())
            .filter_map(|(so, words)| so.then_some(words))
            .collect();
        let said = spoken(&name, person.as_ref().map(|(_, status)| *status), &more);
        let hint = match waves {
            true => format!("{name} waves at you"),
            false => name.clone(),
        };
        let selector = format!("face-{name}");
        let face = div()
            .id(SharedString::from(format!("face-{channel}")))
            .debug_selector(move || selector.clone())
            .role(Role::ListItem)
            .aria_label(said)
            .when_some(self.faces.keys.get(&channel), |d, keys| d.track_focus(keys))
            .map(reachable)
            .relative()
            .flex_none()
            .p(px(AROUND / 2.0))
            .border_2()
            .rounded(px(corner(size.px()) + AROUND))
            .border_color(match open {
                true => c.text,
                false => gpui::transparent_black(),
            })
            .focus_visible(|s| s.border_color(c.focus_ring))
            .cursor_pointer()
            .tooltip(Tooltip::builder(hint, t))
            .on_click(cx.listener(move |this, press, window, cx| {
                this.face_clicked(channel, press, window, cx)
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                this.points_at(ahead::Place::Channel(channel), *over, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.channel_ahead(channel, cx)),
            )
            .child(picture)
            .children(waves.then(|| {
                div()
                    .debug_selector(|| "face-waves".into())
                    .absolute()
                    .top(px(-3.0))
                    .left(px(-4.0))
                    .rounded_full()
                    .bg(c.rail)
                    .p(px(1.0))
                    .text_size(px(12.0))
                    .line_height(px(14.0))
                    .child("👋")
            }))
            .children(news.then(|| {
                div()
                    .debug_selector(|| "face-news".into())
                    .absolute()
                    .top(px(-1.0))
                    .right(px(-1.0))
                    .size(px(10.0))
                    .rounded_full()
                    .bg(c.text)
                    .border_2()
                    .border_color(c.rail)
            }));
        let Some((person, _)) = person else {
            return self
                .with_group_menu(face, channel, Place::Rail, cx)
                .into_any_element();
        };
        let (for_keys, place) = (person.clone(), MenuPlace::Face(channel));
        face.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, press, window, cx| {
                cx.stop_propagation();
                this.person_right_clicked(person.clone(), place, press, window, cx)
            }),
        )
        .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
            this.person_keyed(for_keys.clone(), place, window, cx)
        }))
        .children(self.render_person_menu(place, cx))
        .into_any_element()
    }
}
