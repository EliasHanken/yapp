//! What you see as the pointer rests on a workspace's icon: its name and shortcut, and what
//! goes on there: who's online, who's in voice and what's unread (#972).
//!
//! It's the icon's tooltip, so it opens and goes as every other does and never has the keys,
//! but it stands beside the rail, not over the icons below. Nearly all of it is here already:
//! everyone's status, every voice room you can see and what's unread come by themselves. Only
//! who is in the workspace is asked for, as the pointer rests there, and remembered for
//! [`KEPT`]. What isn't known is left out, never shown as none.
//!
//! By keyboard a key on the icon opens the same card (`by_keys.rs`).

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyView, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, anchored,
    div, point, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::{ChannelSummary, WorkspaceView};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, Status, UserId, WorkspaceId};
use yapp_protocol::http::{MemberDto, UserDto};

use crate::ahead::RESTS;
use crate::calls::person_name;
use crate::friends::is_online;
use crate::icons::{Icon, icon};
use crate::room_row::all_of;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::shortcut;
use crate::unread::{badge, row_badge};

mod by_keys;
#[cfg(test)]
mod tests;

pub(crate) use by_keys::{ICON_CONTEXT, WhatsThere};

/// How long who is in a workspace is good for. We're told when that changes
/// ([`Shell::who_is_there_changed`]), but may miss it.
const KEPT: Duration = Duration::from_secs(30);
/// How long an open card still shows who was there, after we're told that this changed.
const UNSURE_AFTER: Duration = Duration::from_secs(1);
/// The card, across.
const WIDTH: f32 = 272.0;
/// The room to the window's edges.
const MARGIN: f32 = 8.0;
/// The most faces, rooms and names in a room, the count of the rest among them.
const FACES: usize = 4;
const ROOMS: usize = 3;
const NAMES: usize = 3;
/// The line of faces, their rings included, so it's as high without any.
const FACES_HIGH: f32 = AvatarSize::Row.px() + 4.0;

/// Which icon the pointer is on, and who is in the workspaces it rested on lately.
#[derive(Default)]
pub(crate) struct Pointed {
    /// The icon under the pointer.
    over: Option<WorkspaceId>,
    /// The pointer went from there out of the window. GPUI takes it to be where it last was
    /// with the next draw, so this holds until it moves on an icon.
    outside: bool,
    /// Until the pointer has rested there.
    rests: Option<Task<()>>,
    /// What's asked. One at a time, however fast the pointer goes.
    asking: Option<Asking>,
    came: HashMap<WorkspaceId, Came>,
    /// Somebody may have been removed, and the answer takes long: an open card doesn't show
    /// who was there any more. The task is until then.
    unsure: bool,
    doubts: Option<Task<()>>,
    card: Option<WeakEntity<Card>>,
    /// The one a key opened. Then `over` is its icon, and the pointer's isn't shown.
    keyed: Option<by_keys::Keyed>,
}

struct Asking {
    workspace: WorkspaceId,
    /// People changed since: its answer may be from before.
    old: bool,
}

struct Came {
    at: Instant,
    /// `None`: it couldn't be had.
    people: Option<Rc<[UserDto]>>,
}

impl Pointed {
    fn lately(&self, workspace: WorkspaceId, now: Instant) -> Option<&Came> {
        let came = self.came.get(&workspace)?;
        (now.duration_since(came.at) < KEPT).then_some(came)
    }

    /// Signed out: nothing is asked for, and nobody is remembered.
    pub(crate) fn forget(&mut self) {
        *self = Pointed::default();
    }
}

impl Shell {
    /// The pointer came over the icon of `workspace`, or left it.
    pub(super) fn points_at_icon(
        &mut self,
        workspace: WorkspaceId,
        over: bool,
        cx: &mut Context<Self>,
    ) {
        if over && self.pointed.outside {
            return;
        }
        // The card a key opened stays, unless this is another icon.
        if self.pointed.keyed.is_some() && (!over || self.pointed.over == Some(workspace)) {
            return;
        }
        if over {
            if self.pointed.drop_keyed().is_some() {
                cx.notify();
            }
            self.pointed.over = Some(workspace);
            self.pointed.rests = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RESTS).await;
                let _ = this.update(cx, |this, cx| {
                    this.pointed.rests = None;
                    this.ask_who_is_there(cx);
                });
            }));
        } else if self.pointed.over == Some(workspace) {
            (self.pointed.over, self.pointed.rests) = (None, None);
        }
        self.tell_card(cx);
    }

    /// The pointer went out of the window from an icon.
    pub(super) fn left_window_from_icon(&mut self) {
        self.pointed.outside = true;
    }

    /// The pointer moved on the icon of `workspace`.
    pub(super) fn moved_on_icon(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pointed.outside) {
            self.points_at_icon(workspace, true, cx);
        }
    }

    /// Whether who is in `workspace` is on its way, or about to be asked for.
    fn is_awaited(&self, workspace: WorkspaceId, now: Instant) -> bool {
        let Pointed {
            over,
            rests,
            asking,
            ..
        } = &self.pointed;
        let asked = asking.as_ref().is_some_and(|a| a.workspace == workspace);
        let is_next = *over == Some(workspace) && (rests.is_some() || asking.is_some());
        !self.fixture
            && self.client.presence_known()
            && (asked || is_next)
            && self.pointed.lately(workspace, now).is_none()
    }

    /// Who is in a workspace may have changed: what's remembered isn't sure any more.
    pub(crate) fn who_is_there_changed(&mut self, cx: &mut Context<Self>) {
        self.pointed.came.clear();
        if let Some(asking) = &mut self.pointed.asking {
            asking.old = true;
        }
        self.ask_who_is_there(cx);
        if self.pointed.asking.is_some() && self.pointed.doubts.is_none() {
            self.pointed.doubts = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNSURE_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    this.pointed.unsure = true;
                    this.tell_card(cx);
                    this.unsay_whats_there(cx);
                });
            }));
        }
    }

    /// Ask who is where the pointer rests, unless that's known or can't be said yet: then it's
    /// called again.
    pub(crate) fn ask_who_is_there(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(workspace) = self.pointed.over else {
            return;
        };
        if self.fixture
            || self.pointed.rests.is_some()
            || self.pointed.asking.is_some()
            || !self.client.presence_known()
            || self.pointed.lately(workspace, now).is_some()
        {
            return;
        }
        self.pointed.asking = Some(Asking {
            workspace,
            old: false,
        });
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.members(workspace).await });
        cx.spawn(async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update(cx, |this, cx| this.who_is_there_came(workspace, answer, cx));
        })
        .detach();
    }

    fn who_is_there_came(
        &mut self,
        workspace: WorkspaceId,
        answer: Result<Vec<MemberDto>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let asked = self.pointed.asking.take();
        // Signed out meanwhile.
        let Some(asked) = asked.filter(|asked| asked.workspace == workspace) else {
            return;
        };
        let at = cx.background_executor().now();
        let people = match answer {
            Ok(members) => {
                let people = members.into_iter().map(|m| m.user);
                Some(people.filter(|user| !user.bot).collect())
            }
            Err(e) => {
                log::info!("asking who is in a workspace pointed at: {e}");
                None
            }
        };
        let came = &mut self.pointed.came;
        came.retain(|_, came| at.duration_since(came.at) < KEPT);
        if !asked.old {
            came.insert(workspace, Came { at, people });
        }
        // The pointer may be on another by now.
        self.ask_who_is_there(cx);
        if !asked.old || self.pointed.asking.is_none() {
            (self.pointed.unsure, self.pointed.doubts) = (false, None);
        }
        self.tell_card(cx);
        self.unsay_whats_there(cx);
    }

    /// The card alone is drawn again, not all of the shell.
    pub(crate) fn tell_card(&mut self, cx: &mut Context<Self>) {
        let pointers = self.pointed.card.as_ref().and_then(WeakEntity::upgrade);
        let keyed = self.pointed.keyed.as_ref().map(|keyed| keyed.card.clone());
        for card in pointers.into_iter().chain(keyed) {
            card.update(cx, |card, cx| {
                card.look(self, cx);
                cx.notify();
            });
        }
        self.say_whats_there(cx);
    }

    /// Who's online of `people`, of a workspace you're in. As in Details, you count as others
    /// see you, and whoever blocked you or you them is offline.
    fn online_of(&self, people: &[UserDto]) -> Option<Online> {
        if !self.client.presence_known() {
            return None;
        }
        let me = self.client.user_id();
        let here =
            |u: &&UserDto| is_online(self.client.status_of(u.id)) && !self.client.is_blocked(u.id);
        let (you, mut faces): (Vec<UserDto>, Vec<UserDto>) =
            (people.iter().filter(here).cloned()).partition(|u| u.id == me);
        let away = |u: &UserDto| self.client.status_of(u.id) != Status::Online;
        faces.sort_by_cached_key(|u| (away(u), u.display_name.to_lowercase()));
        let others = faces.len();
        faces.extend(you.iter().cloned());
        Some(Online {
            faces,
            others,
            you: !you.is_empty(),
        })
    }

    /// The voice rooms of `workspace` with people in them, as the sidebar has them; none
    /// while that isn't known.
    fn voice_there(&self, workspace: &WorkspaceView) -> Vec<Room> {
        let heard = (self.client.voice_known()).then(|| self.client.voice_heard());
        let Some(heard) = heard.flatten() else {
            return Vec::new();
        };
        let me = self.client.user_id();
        let room = |channel: &ChannelSummary| {
            let mut seats: Vec<_> = (heard
                .seats
                .iter()
                .map(|seat| (seat.user_id, seat.channel_id)))
            .filter(|(_, at)| *at == channel.id)
            .map(|(user, _)| user)
            .collect();
            seats.sort_by_key(|user| (*user != me, *user));
            let name = |user: &UserId| match *user == me {
                true => Some("You".to_owned()),
                // Counted, not named.
                false if self.client.is_blocked(*user) => None,
                false => (self.client.known_user(*user)).map(|known| person_name(Some(&known))),
            };
            (!seats.is_empty()).then(|| Room {
                name: channel.name.clone(),
                people: seats.len(),
                named: seats.iter().filter_map(name).take(NAMES).collect(),
            })
        };
        workspace.channels.iter().filter_map(room).collect()
    }

    /// How many are in each voice room, for the icons to say.
    pub(super) fn how_many_in_rooms(&self) -> HashMap<ChannelId, usize> {
        let heard = (self.client.voice_known()).then(|| self.client.voice_heard());
        let mut rooms = HashMap::new();
        for seat in heard.flatten().iter().flat_map(|heard| &heard.seats) {
            *rooms.entry(seat.channel_id).or_default() += 1;
        }
        rooms
    }

    /// What's unread in `workspace`; nothing while we're offline, as it may have been read
    /// elsewhere since.
    fn unread_there(&self, workspace: &WorkspaceView) -> Unread {
        if self.client.connection() != ConnectionState::Online {
            return Unread::default();
        }
        let behind = match self.client.still_catching_up() {
            Ok(behind) => behind,
            Err(e) => {
                log::warn!("reading what's still on its way: {e}");
                return Unread::default();
            }
        };
        // Without the list of what's for you, that's counted in the messages this device has.
        let listed = self.activity.has_list();
        let has_all = |c: &ChannelSummary| {
            listed
                || badge(c.unread).is_none_or(|n| !n.ends_with('+'))
                    && self.client.holds_unread(c.id).unwrap_or(false)
        };
        Unread::of(&workspace.channels, |c| behind.contains(&c.id), has_all)
    }
}

/// Who's online in a workspace.
#[derive(Clone, Debug, Default, PartialEq)]
struct Online {
    /// Those who aren't idle or busy first, and you last.
    faces: Vec<UserDto>,
    others: usize,
    you: bool,
}

impl Online {
    fn says(&self) -> String {
        match (self.others, self.you) {
            (0, true) => "Only you online".into(),
            (0, false) => "Nobody else online".into(),
            _ => format!("{} online", self.faces.len()),
        }
    }
}

/// A voice room with people in it.
#[derive(Clone, Debug, PartialEq)]
struct Room {
    name: String,
    people: usize,
    /// Those of them to name, you first.
    named: Vec<String>,
}

impl Room {
    /// "Ida and Lise", "You, Ida and 3 others", or how many if there's nobody to name.
    fn who(&self) -> String {
        let few = few(self.people, NAMES).0;
        let mut parts: Vec<String> = self.named.iter().take(few).cloned().collect();
        let first = parts.is_empty();
        match (self.people - parts.len(), first) {
            (0, _) => {}
            (1, true) => parts.push("1 person".into()),
            (n, true) => parts.push(format!("{n} people")),
            (1, false) => parts.push("1 other".into()),
            (n, false) => parts.push(format!("{n} others")),
        }
        all_of(&parts)
    }

    fn place(&self) -> String {
        format!("in {}", self.name)
    }
}

/// What's unread in a workspace, as its channels' rows in the sidebar count it: muted ones
/// only if something there is for you. `for_you` is the red number on the icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Unread {
    channels: usize,
    for_you: u32,
    /// There may be more of either than those.
    more_channels: bool,
    more_for_you: bool,
}

impl Unread {
    /// `is_behind`: messages there are still on their way. `has_all`: of a channel's unread
    /// ones that aren't, this device knows all that are for you.
    fn of(
        channels: &[ChannelSummary],
        is_behind: impl Fn(&ChannelSummary) -> bool,
        has_all: impl Fn(&ChannelSummary) -> bool,
    ) -> Self {
        let waits = |c: &&ChannelSummary| row_badge(c.unread, c.mentions, c.muted).is_some();
        Unread {
            channels: channels.iter().filter(waits).count(),
            for_you: channels.iter().map(|c| c.mentions).sum(),
            more_channels: channels.iter().any(|c| !waits(&c) && is_behind(c)),
            more_for_you: (channels.iter()).any(|c| is_behind(c) || c.unread > 0 && !has_all(c)),
        }
    }

    fn says(self) -> Option<String> {
        let channels = match (self.channels, self.more_channels) {
            (0, _) => return None,
            (1, false) => "1 channel".to_owned(),
            (n, false) => format!("{n} channels"),
            (n, true) => format!("{n}+ channels"),
        };
        let Some(count) = badge(self.for_you) else {
            return Some(format!("Unread in {channels}"));
        };
        let count = match self.more_for_you {
            true => format!("{}+", count.trim_end_matches('+')),
            false => count,
        };
        Some(format!("{count} for you, unread in {channels}"))
    }
}

/// Of `all`, how many to show in `room` places, and how many are only counted: the count
/// takes a place, so it's never of one alone.
fn few(all: usize, room: usize) -> (usize, usize) {
    match all <= room {
        true => (all, 0),
        false => (room - 1, all - (room - 1)),
    }
}

/// What the icon of `workspace` shows as the pointer rests on it, in place of a tooltip with
/// its name. `keys` is its shortcut, as GPUI writes one.
pub(super) fn card(
    shell: WeakEntity<Shell>,
    workspace: WorkspaceId,
    keys: Option<&str>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let keys = shown_keys(keys);
    move |_, cx| {
        let Some(shell) = shell.upgrade() else {
            return cx.new(|_| gpui::Empty).into();
        };
        let card = cx.new(|cx| Card::new(&shell, workspace, keys.clone(), false, cx));
        shell.update(cx, |shell, cx| {
            shell.pointed.card = Some(card.downgrade());
            card.update(cx, |card, cx| card.open(shell, cx));
        });
        card.into()
    }
}

fn shown_keys(keys: Option<&str>) -> Option<SharedString> {
    keys.map(|k| shortcut::label(k).into())
}

/// See the [module's words](self).
struct Card {
    shell: WeakEntity<Shell>,
    workspace: WorkspaceId,
    keys: Option<SharedString>,
    /// A key opened it, not the pointer.
    by_keys: bool,
    /// Who is there. Kept while it's open, until there's a newer answer.
    people: Option<Rc<[UserDto]>>,
    /// It opened before that came: its line has a place, also if it never does.
    awaited: bool,
    coming: bool,
    /// Something else is open that it would lie over, the pointer left the window, or another
    /// window is in front: GPUI doesn't close a tooltip for any of them.
    hidden: bool,
    name: SharedString,
    online: Option<Online>,
    rooms: Vec<Room>,
    unread: Unread,
    _shell_changes: Subscription,
}

impl Card {
    fn new(
        shell: &Entity<Shell>,
        workspace: WorkspaceId,
        keys: Option<SharedString>,
        by_keys: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Card {
            shell: shell.downgrade(),
            workspace,
            keys,
            by_keys,
            people: None,
            awaited: false,
            coming: false,
            hidden: true,
            name: SharedString::default(),
            online: None,
            rooms: Vec::new(),
            unread: Unread::default(),
            _shell_changes: cx.observe(shell, |card, shell, cx| {
                card.look(shell.read(cx), cx);
                cx.notify();
            }),
        }
    }

    /// Its first look.
    fn open(&mut self, shell: &Shell, cx: &App) {
        self.look(shell, cx);
        self.awaited = self.coming;
    }

    /// Take what there is to say from `shell`; nothing while it's hidden.
    fn look(&mut self, shell: &Shell, cx: &App) {
        let now = cx.background_executor().now();
        let there = (shell.workspaces.iter()).find(|w| w.id == self.workspace);
        let there = there.filter(|_| {
            shell.pointed.over == Some(self.workspace)
                && shell.pointed.keyed.is_some() == self.by_keys
                && shell.window_active
                && !shell.card_would_cover(cx)
        });
        self.hidden = there.is_none();
        let Some(there) = there else {
            return;
        };
        match shell.pointed.lately(self.workspace, now) {
            Some(came) => self.people = came.people.clone(),
            None if shell.pointed.unsure => self.people = None,
            None => {}
        }
        self.coming = self.people.is_none() && shell.is_awaited(self.workspace, now);
        self.name = there.name.clone().into();
        self.online = (self.people.as_deref()).and_then(|people| shell.online_of(people));
        self.rooms = shell.voice_there(there);
        self.unread = shell.unread_there(there);
    }

    fn render_online(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let c = t.colors;
        let line = div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .h(px(FACES_HIGH));
        let Some(online) = &self.online else {
            let coming = || {
                div()
                    .debug_selector(|| "pointed-coming".into())
                    .w(px(96.0))
                    .h(px(10.0))
                    .rounded(px(t.radius.xs))
                    .bg(c.hover)
            };
            return (self.awaited || self.coming)
                .then(|| line.when(self.coming, |line| line.child(coming())));
        };
        let says = said(online.says(), t);
        if online.others == 0 {
            return Some(line.child(says.text_color(c.muted)));
        }
        let (shown, more) = few(online.faces.len(), FACES);
        let faces = online.faces.get(..shown).unwrap_or_default();
        let faces = (self.shell).update(cx, |shell, cx| shell.render_stacked(faces, c.panel, cx));
        let more = (more > 0).then(|| {
            div()
                .flex_none()
                .px(px(6.0))
                .rounded_full()
                .bg(c.selected)
                .text_size(px(t.size.caption))
                .text_color(c.soft)
                .child(format!("+{more}"))
        });
        let stack = div().flex().flex_none().items_center().gap(Theme::space(1));
        let stack = stack.children(faces.ok()).children(more);
        Some(line.child(stack).child(says))
    }

    /// The rooms to show, and what's said of the rest.
    fn rooms_shown(&self) -> (&[Room], Option<String>) {
        let (shown, more) = few(self.rooms.len(), ROOMS);
        let more = (more > 0).then(|| format!("and {more} more voice rooms"));
        (self.rooms.get(..shown).unwrap_or_default(), more)
    }

    fn render_rooms(&self, t: &Theme) -> Vec<Div> {
        let c = t.colors;
        let (shown, more) = self.rooms_shown();
        let mut lines: Vec<Div> = (shown.iter())
            .map(|room| {
                // Both give way where there's no room: who's there, and where.
                marked(Icon::Voice, c.success, t)
                    .child(said(room.who(), t))
                    .child(said(room.place(), t).text_color(c.muted))
            })
            .collect();
        if let Some(more) = more {
            let words = said(more, t);
            lines.push(marked(Icon::Voice, c.success, t).child(words.text_color(c.muted)));
        }
        lines
    }
}

/// The shortcut, framed as on a tooltip, in the colours of a panel: a tooltip's are the other
/// way round, and couldn't be read here.
fn shortcut_hint(keys: SharedString, t: &Theme) -> Div {
    let shown = keys.clone();
    div()
        .debug_selector(move || format!("keys: {shown}"))
        .flex_none()
        .px(px(4.0))
        .rounded(px(t.radius.xs))
        .border_1()
        .border_color(t.colors.line)
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(keys)
}

/// `text`, on one line.
fn said(text: String, t: &Theme) -> Div {
    let selector = text.clone();
    div()
        .debug_selector(move || format!("pointed: {selector}"))
        .min_w_0()
        .truncate()
        .text_size(px(t.size.small))
        .child(text)
}

/// A line that starts with `sign`.
fn marked(sign: Icon, colour: Hsla, t: &Theme) -> Div {
    div().flex().items_center().gap(Theme::space(1)).child(
        icon(sign, t.layout.icon, colour)
            .flex_none()
            .mr(Theme::space(1)),
    )
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shell) = self.shell.upgrade().filter(|_| !self.hidden) else {
            return div().into_any_element();
        };
        let (t, beside) = {
            let shell = shell.read(cx);
            let icon = shell.workspaces.iter().position(|w| w.id == self.workspace);
            let beside = icon.and_then(|i| shell.rail.beside(i));
            // Not over the hint beside Home, which is to be read and pressed.
            let under = shell.hint_ends().map(|ends| ends + Theme::space(1));
            let level = |at: Point<Pixels>| point(at.x, under.map_or(at.y, |y| y.max(at.y)));
            (shell.theme, beside.map(level))
        };
        let Some(beside) = beside else {
            return div().into_any_element();
        };
        let c = t.colors;
        let online = self.render_online(&t, cx);
        let unread = self.unread.says().map(|words| {
            let colour = match self.unread.for_you {
                0 => c.soft,
                _ => c.danger,
            };
            marked(Icon::Bell, colour, &t).child(said(words, &t))
        });
        let name = div()
            .flex()
            .items_start()
            .gap(Theme::space(2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name.clone()),
            )
            .children(self.keys.clone().map(|keys| shortcut_hint(keys, &t)));
        let card = div()
            .debug_selector(|| "pointed-card".into())
            .id("pointed-card")
            // The pointer's isn't told: the icon under it has a name of its own.
            .when(self.by_keys, |d| {
                d.role(Role::Tooltip).aria_label(self.words())
            })
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .p(Theme::space(3))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow_md()
            .text_size(px(t.size.body))
            .text_color(c.text)
            .child(name)
            .children(online)
            .children(self.render_rooms(&t))
            .children(unread);
        // Beside the rail, level with the icon: a tooltip's own place is at the pointer, over
        // the icons below.
        anchored()
            .position(beside + point(Theme::space(2), px(0.0)))
            .snap_to_window_with_margin(px(MARGIN))
            .child(card)
            .into_any_element()
    }
}
