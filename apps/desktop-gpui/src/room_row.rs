//! A voice room in the sidebar, before you join it: who of the people there is listed
//! under it, Join on its row, and the card that says who's there and what they share, which
//! opens beside the sidebar (`beside.rs`).
//!
//! Join opens your microphone and turns up under the pointer, so a press on it by mouse
//! counts only when it was meant ([`Steady`]).

use gpui::{
    AccessibleAction, AnyElement, App, ClickEvent, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareKind;

use crate::double_click::{Joins, On};
use crate::escape::Layer;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{button_over, primary_button, secondary_button};
use crate::ui::focus::reachable;
use crate::ui::press::ROUND;
use crate::ui::steady::Steady;

mod beside;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use beside::CardBeside;

/// How many people are listed under a room; more are counted.
const LISTED: usize = 8;
/// How many the card names.
const NAMED: usize = 3;

/// Under a room: who's listed, and how many aren't. While some aren't, those who share
/// come first, so the sign isn't missed; else everyone keeps their place.
pub(crate) fn listed(mut people: Vec<VoiceStateDto>) -> (Vec<VoiceStateDto>, usize) {
    if people.len() <= LISTED {
        return (people, 0);
    }
    people.sort_by_key(|p| !p.shares_a_screen() && p.terminal.is_none());
    // The last line is the count's.
    let left_out = people.split_off(LISTED - 1).len();
    (people, left_out)
}

/// `names` as said in a sentence: "Jonas, Ida, Ola and 2 others".
pub(crate) fn all_of(names: &[String]) -> String {
    let named = match names.len() {
        n if n <= NAMED + 1 => n,
        _ => NAMED,
    };
    let (named, others) = names.split_at(named);
    let mut parts: Vec<String> = named.to_vec();
    if !others.is_empty() {
        parts.push(format!("{} others", others.len()));
    }
    match parts.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, first)) => format!("{} and {last}", first.join(", ")),
        None => String::new(),
    }
}

/// Who's in the room.
fn who(names: &[String]) -> String {
    match names.len() {
        1 => format!("{} is in here.", all_of(names)),
        _ => format!("{} are in here.", all_of(names)),
    }
}

/// Who shares what there; nothing while nobody does.
fn sharing(sharers: &[(String, Option<ShareKind>)]) -> Option<String> {
    match sharers {
        [] => None,
        [(name, kind)] => Some(match kind {
            Some(ShareKind::Window) => format!("{name} is sharing a window."),
            Some(ShareKind::Screen) => format!("{name} is sharing their screen."),
            Some(ShareKind::Other) | None => format!("{name} is sharing."),
        }),
        many => {
            let names: Vec<String> = many.iter().map(|(name, _)| name.clone()).collect();
            Some(format!("{} are sharing.", all_of(&names)))
        }
    }
}

/// What Join on the row says: short, as it's the room's own row. `mine` is the call
/// you're in.
pub(crate) fn join_word(room: ChannelId, mine: Option<ChannelId>) -> &'static str {
    match mine {
        Some(seat) if seat == room => "Join here",
        Some(_) => "Switch",
        None => "Join",
    }
}

/// Said where Join would be in a room you see and may not join.
pub(crate) const ONLY_SOME_JOIN: &str = "Only some roles may join here";

impl Shell {
    /// Whether `room` has people in it and you aren't one of them here.
    pub(crate) fn goes_on_without_you(&self, room: ChannelId) -> bool {
        !self.fixture
            && self.client.voice_here() != Some(room)
            && !self.client.voice_in(room).is_empty()
    }

    /// Whether `room` has people you could join from here: not one you're in already, nor
    /// one only others may join.
    pub(crate) fn joinable(&self, room: ChannelId) -> bool {
        self.goes_on_without_you(room) && self.client.may_use(room, ChannelUse::Join)
    }

    pub(crate) fn name_in_call(&self, user: UserId) -> String {
        crate::calls::person_name(self.client.known_user(user).as_ref())
    }

    /// Join, at the end of the room's row while the pointer is on it or it has the keys.
    /// Nothing for an empty room, which stays quiet, or the one you're in.
    pub(crate) fn render_room_join(
        &self,
        room: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let steady = self.pointed_at(room);
        if !self.joinable(room) {
            // It comes back as something new.
            steady.inspect(|steady| steady.gone());
            return None;
        }
        let t = self.theme;
        let word = join_word(room, self.client.my_voice_channel());
        let name = self.call_name(room);
        let id = SharedString::from(format!("join-{room}"));
        let button = button_over(id, word, t.colors.panel, ROUND, &t)
            .debug_selector({
                let name = name.clone();
                move || format!("join-{name}")
            })
            .aria_label(SharedString::from(format!("{word}: {name}")))
            .px(Theme::space(2))
            .py(px(0.0))
            .text_size(px(t.size.small))
            .opacity(0.0)
            .group_hover(ROOM, |s| s.opacity(1.0))
            .focus_visible(|s| s.opacity(1.0).border_color(t.colors.focus_ring))
            .on_click(cx.listener(move |this, click, window, cx| {
                cx.stop_propagation();
                this.join_clicked(room, click, window, cx)
            }))
            // A screen reader presses the button it named, wherever the pointer is. GPUI
            // would make that a click before Join has shown, which only opens the room.
            .on_a11y_action(AccessibleAction::Click, {
                let shell = cx.weak_entity();
                move |_, _, cx| {
                    let _ = shell.update(cx, |this, cx| this.join_voice(room, cx));
                }
            });
        let button = match steady {
            Some(steady) => steady.watch(button),
            None => button,
        };
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(Theme::space(1))
                .flex()
                .items_center()
                .child(button)
                .into_any_element(),
        )
    }

    /// The pointer came over `room`, its row or its people, or left it.
    pub(crate) fn point_at_room(&mut self, room: ChannelId, over: bool) {
        if over {
            self.pointed_room = Some((room, Steady::default()));
        } else if self.pointed_at(room).is_some() {
            self.pointed_room = None;
            self.card_beside.left(room);
        }
    }

    /// How long Join has shown on `room`'s row, while the pointer is on it.
    fn pointed_at(&self, room: ChannelId) -> Option<&Steady> {
        let (at, steady) = self.pointed_room.as_ref()?;
        (*at == room).then_some(steady)
    }

    /// Join on `room`'s row was clicked. Pressed before it could be seen, the click was
    /// for the row, and opens the room as the rest of it does.
    fn join_clicked(
        &mut self,
        room: ChannelId,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let steady = self.pointed_at(room).cloned().unwrap_or_default();
        match steady.meant(click) {
            true => self.join_voice(room, cx),
            false => self.row_clicked(room, click, window, cx),
        }
    }

    /// A row in the side bar was clicked: it opens, and a double-click also joins its call,
    /// by the same rules as Join.
    pub(crate) fn row_clicked(
        &mut self,
        channel: ChannelId,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let joins = self.double_click_joins(channel);
        let first = (self.first_click).doubled_by(click, On::Row(channel), joins.clone());
        self.go_and_write_unless_keyed(click, window, cx, move |this, cx| {
            this.select_channel(channel, cx)
        });
        // It was there to be joined at the first click already, and is the same call.
        if let Some(then) = first.and_then(|first| first.joins)
            && joins.is_some_and(|now| then.is_still(&now))
        {
            self.join_voice(channel, cx);
        }
    }

    /// The second `press` of a double-click whose first was on a row of the sidebar over the
    /// page, which went away with that one: it joins as on the row itself.
    pub(crate) fn double_click_on_what_went(
        &mut self,
        press: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if press.click_count != 2 || press.button != MouseButton::Left {
            return;
        }
        let Some((channel, then)) = self.first_click.take_row() else {
            return;
        };
        let now = self.double_click_joins(channel);
        if now.is_some_and(|now| then.is_still(&now)) {
            self.join_voice(channel, cx);
        }
    }

    /// What a double-click on `channel`'s row would join: a voice room, or a call going on in
    /// a conversation. Not one you're in, on another device either, which isn't known while
    /// reconnecting. Nothing that would ring someone or answer a call that rings you: those
    /// have their buttons.
    fn double_click_joins(&self, channel: ChannelId) -> Option<Joins> {
        let mut channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let voice = channels.any(|c| c.id == channel && c.medium == ChannelMedium::Voice);
        let people = self.client.voice_in(channel);
        let rings = (self.client.incoming_calls().iter()).any(|call| call.channel == channel);
        let may = !self.fixture
            && !rings
            && self.client.voice_known()
            && self.client.voice_here() != Some(channel)
            && self.client.my_voice_channel() != Some(channel)
            && self.client.may_use(channel, ChannelUse::Join);
        match voice {
            _ if !may => None,
            true => Some(Joins::Room),
            false if people.is_empty() => None,
            false => Some(Joins::Call(people.iter().map(|p| p.user_id).collect())),
        }
    }

    /// Under a room's people: how many more there are, and the way to all of them.
    pub(crate) fn render_more_in_room(
        &self,
        room: ChannelId,
        more: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let name = self.call_name(room);
        div()
            .id(SharedString::from(format!("voice-more-{room}")))
            .debug_selector(|| "voice-more".to_owned())
            .role(Role::Button)
            .aria_label(format!("{more} more in {name}. Open the room"))
            .map(reachable)
            .px(px(3.0))
            .py(px(2.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .cursor_pointer()
            .hover(|s| s.bg(t.colors.hover))
            .focus_visible(|s| s.border_color(t.colors.focus_ring))
            .child(format!("{more} more"))
            .on_click(cx.listener(move |this, press, window, cx| {
                this.go_and_write_unless_keyed(press, window, cx, move |this, cx| {
                    this.select_channel(room, cx)
                })
            }))
            .into_any_element()
    }

    /// Whether resting on `room` shows its card.
    pub(crate) fn has_room_card(&self, room: ChannelId) -> bool {
        self.goes_on_without_you(room)
    }

    /// Whether something is open that a card would cover, as one is drawn over
    /// everything: a click meant for a menu could land on the card's Join.
    pub(crate) fn card_would_cover(&self, cx: &App) -> bool {
        const OPEN: [Layer; 12] = [
            Layer::Confirm,
            Layer::Panel,
            Layer::ImageViewer,
            Layer::Actions,
            Layer::ProfileCard,
            Layer::SendMenu,
            Layer::AddMenu,
            Layer::FormatMenu,
            Layer::CallDetails,
            Layer::Sounds,
            Layer::QuickReactions,
            Layer::Suggestions,
        ];
        OPEN.into_iter().any(|layer| self.is_open(layer, cx))
            || self.channel_menu.target().is_some()
            || self.person_menu.target().is_some()
            || self.workspace_menu.target().is_some()
            || self.status_menu.target().is_some()
            || self.channel_list.menu_open()
            || self.row_menu.target().is_some()
            || self.poll_menu.target().is_some()
            || self.event_menu_open()
            || self.play_menu_open()
            || self.header.menu_open()
            || self.call_bar.menu.open_for().is_some()
            || !self.client.incoming_calls().is_empty()
    }

    /// Join `room` with your microphone off.
    pub(crate) fn join_voice_muted(&mut self, room: ChannelId, cx: &mut Context<Self>) {
        // Muted in the new call only: the call you're leaving isn't muted on the way, and
        // a join that fails leaves no mute behind.
        #[cfg(test)]
        tests::asked_to_join(room, true, cx);
        let client = self.client.clone();
        self.voice_job(async move { client.join_voice_muted(room).await }, cx);
    }
}

/// What a room's row and the list under it are called together, for what shows while the
/// pointer is on either.
pub(crate) const ROOM: &str = "voice-room";

/// Who's in a room and what they share, with Join and Join muted if you may.
struct RoomCard {
    shell: WeakEntity<Shell>,
    room: ChannelId,
    /// Something opened over the sidebar, or there's nothing to say any more. It stays
    /// closed until the pointer comes back, not to jump up beside it.
    closed: bool,
    join: Steady,
    join_muted: Steady,
    _shell_changes: Subscription,
}

impl RoomCard {
    fn new(shell: &Entity<Shell>, room: ChannelId, cx: &mut Context<Self>) -> Self {
        RoomCard {
            shell: shell.downgrade(),
            room,
            closed: false,
            join: Steady::default(),
            join_muted: Steady::default(),
            _shell_changes: cx.observe(shell, |_, _, cx| cx.notify()),
        }
    }

    fn clicked(&self, muted: bool, click: &ClickEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let steady = if muted { &self.join_muted } else { &self.join };
        if !steady.meant(click) {
            return;
        }
        let room = self.room;
        let _ = self.shell.update(cx, |shell, cx| match muted {
            true => shell.join_voice_muted(room, cx),
            false => shell.join_voice(room, cx),
        });
    }
}

impl Render for RoomCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = self.room;
        let Some(shell) = self.shell.upgrade() else {
            return div().into_any_element();
        };
        let shell = shell.read(cx);
        // Or they left, or you joined, while it was open.
        self.closed |= shell.card_would_cover(cx) || !shell.goes_on_without_you(room);
        if self.closed {
            return div().into_any_element();
        }
        let people = shell.client.voice_in(room);
        let word = join_word(room, shell.client.my_voice_channel());
        let t = shell.theme;
        let names: Vec<String> = (people.iter())
            .map(|p| shell.name_in_call(p.user_id))
            .collect();
        let sharers: Vec<_> = (people.iter())
            .filter_map(|p| {
                Some((
                    shell.name_in_call(p.user_id),
                    p.sharing.or(p.second_share)?.kind,
                ))
            })
            .collect();
        let title = shell.call_name(room);
        let line = |text: String| div().text_size(px(t.size.small)).child(text);
        let may_join = shell.joinable(room);
        let join = primary_button("card-join", word, true, &t)
            .debug_selector(|| "card-join".to_owned())
            .on_click(cx.listener(|this, click, _, cx| this.clicked(false, click, cx)));
        let join_muted = secondary_button("card-join-muted", format!("{word} muted"), &t)
            .debug_selector(|| "card-join-muted".to_owned())
            .on_click(cx.listener(|this, click, _, cx| this.clicked(true, click, cx)));
        div()
            .id("room-card")
            .role(Role::Group)
            .aria_label(SharedString::from(title.clone()))
            .debug_selector(|| "room-card".to_owned())
            // Clicks and the pointer stop at the card, not at the rooms under it.
            .occlude()
            .w(px(240.0))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .p(Theme::space(3))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(t.colors.line)
            .bg(t.colors.panel)
            .shadow_md()
            .text_color(t.colors.text)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .child(line(who(&names)))
            .children(sharing(&sharers).map(line))
            .child(match may_join {
                true => div()
                    .flex()
                    .gap(Theme::space(2))
                    .child(self.join.watch(join))
                    .child(self.join_muted.watch(join_muted)),
                false => line(ONLY_SOME_JOIN.to_owned()).text_color(t.colors.muted),
            })
            .into_any_element()
    }
}
