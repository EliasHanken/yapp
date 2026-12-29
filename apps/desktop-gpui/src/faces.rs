//! The people you talk with, at the bottom of the rail
//! (docs/plans/2026-12-29-faces-in-the-rail.md): at most four faces, over your call when
//! that's there. Who has which spot is `spots.rs`'s. A press opens the conversation, and a
//! right-click has the menu of that person or group, with Keep here.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::YourCamera;
use yapp_client_core::waves::Wave;
use yapp_domain::{ChannelId, Status, UserId};

use crate::ahead;
use crate::channel_menu::opening::Place;
use crate::people::conversation_name;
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

/// How high a face is, with what's around it.
fn height() -> f32 {
    AvatarSize::Message.px() + 2.0 * AROUND
}

/// How many faces there's room for in a window this `high`, over a `call` this high.
fn room(high: f32, call: f32) -> usize {
    let left = high - call - WORKSPACES - HEAD;
    (left.max(0.0) / height()) as usize
}

#[derive(Default)]
pub(crate) struct Faces {
    /// Your conversations, who talked last first.
    lately: Vec<ChannelId>,
    /// Those in sight, from the bottom up.
    shown: Vec<ChannelId>,
    /// How many there was room for.
    room: usize,
    keys: HashMap<ChannelId, FocusHandle>,
    /// The pointer is on the rail.
    pointed_at: bool,
}

impl Faces {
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
            Ok(lately) => self.faces.lately = lately,
            Err(e) => log::warn!("reading who you talked with last: {e}"),
        }
    }

    /// Those who may have a face, who talked last first.
    fn may_have_a_face(&self) -> Vec<ChannelId> {
        let mut may: Vec<_> = (self.directs.iter())
            .filter(|direct| match direct.others.as_slice() {
                [] => false,
                [one] => !self.client.is_blocked(one.id),
                _ => true,
            })
            .map(|direct| direct.id)
            .collect();
        let lately = |c: &ChannelId| self.faces.lately.iter().position(|one| one == c);
        may.sort_by_key(|c| lately(c).unwrap_or(usize::MAX));
        may
    }

    /// A hand is on the rail: nothing on it moves or changes places.
    fn rail_in_use(&self, window: &Window) -> bool {
        let menu = self.workspace_menu.target().map(|menu| menu.from) == Some(Hangs::Rail);
        let person = self.person_menu.target().map(|target| target.place);
        let group = self.channel_menu.target().map(|target| target.place);
        self.faces.pointed_at
            || self.rail.has_keys(window)
            || self.faces.has_keys(window)
            || menu
            || matches!(person, Some(MenuPlace::Face(_)))
            || group == Some(Place::Rail)
    }

    /// The pointer is on the rail, or has left it.
    pub(crate) fn points_at_rail(&mut self, on: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.faces.pointed_at, on) && !on {
            // Who waited for it has a face now.
            cx.notify();
        }
    }

    /// Before each draw: who has a face, and which of them there's room for.
    pub(crate) fn settle_faces(&mut self, window: &Window, cx: &mut Context<Self>) {
        let may = self.may_have_a_face();
        let call = match self.sidebar_is() == Sits::Away && self.client.my_voice_channel().is_some()
        {
            true if self.client.camera() == YourCamera::Off => CALL,
            true => CALL + CAMERA,
            false => 0.0,
        };
        let room = room(self.window_is.height, call);
        let first = self.left_at.faces.is_empty();
        let in_use = self.rail_in_use(window) && !first;
        // Without any conversation they aren't known yet, and what's kept isn't to be lost.
        if !in_use && !may.is_empty() && spots::settle(&mut self.left_at.faces, &may) {
            self.keep_left_at();
        }
        if !in_use || room != self.faces.room {
            let new = |c| self.has_news(c);
            self.faces.shown = spots::fit(&self.left_at.faces, &may, room, new);
            self.faces.room = room;
        }
        let shown = &self.faces.shown;
        self.faces.keys.retain(|c, _| shown.contains(c));
        for channel in shown {
            let keys = || cx.focus_handle().tab_stop(true);
            self.faces.keys.entry(*channel).or_insert_with(keys);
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

    /// The faces, under the workspaces.
    pub(crate) fn render_people_in_rail(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let may = self.may_have_a_face();
        // From the top down.
        let shown: Vec<_> = self.faces.shown.iter().rev().copied().collect();
        if !shown.iter().any(|channel| may.contains(channel)) {
            return None;
        }
        let faces = shown.into_iter().map(|channel| {
            let direct = self.directs.iter().find(|d| d.id == channel).cloned();
            match direct.filter(|_| may.contains(&channel)) {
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
                this.row_clicked(channel, press, window, cx)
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
