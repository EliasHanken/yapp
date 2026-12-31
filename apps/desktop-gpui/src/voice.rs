//! Voice channels in the app (M2a slice 1, no audio yet). Under each voice channel in
//! the sidebar, who is in it and whether they muted or deafened themselves. An open
//! voice channel's header offers Join. While you're in voice, the top of your bar shows
//! where, with leave, mute, deafen, your camera and your screen.

use std::collections::HashMap;
use std::future::Future;

use gpui::{
    Anchor, AnyElement, AppContext as _, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::call::{CallQuality, CallState, MicrophoneState, YourCamera};
use yapp_client_core::{ClientError, VoiceChoice, VoiceInput};
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::share::ShareKind;

use crate::form;
use crate::icons::{Icon, icon};
use crate::lit_faces::Face;
use crate::person_menu::MenuPlace;
use crate::popover;
use crate::room_row;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::{ShowMenu, UnderButton};
use crate::ui::tooltip::Tooltip;
use crate::voice_host::{self, Carried, PersonDrag};

const ROSTER_AVATAR: f32 = 18.0;

/// How far the speaking glow reaches past the ring, quiet to loud, in pixels.
const GLOW_MIN: f32 = 2.0;
const GLOW_MAX: f32 = 8.0;

/// How loud everyone looks with reduced motion.
const STEADY: f32 = 0.5;

/// How far the speaking glow reaches at `level` (0 silent to 1 loudest).
fn glow(level: f32) -> f32 {
    let level = if level.is_nan() {
        0.0
    } else {
        level.clamp(0.0, 1.0)
    };
    GLOW_MIN + (GLOW_MAX - GLOW_MIN) * level
}

/// How far outside the picture the speaking ring sits.
const RING_GAP: f32 = 3.0;

/// The speaking ring's corner radius around an avatar `size` across: parallel to the
/// picture's own corners, so the ring keeps the avatar's shape.
fn ring_corner(size: f32) -> f32 {
    crate::avatar::corner(size) + RING_GAP
}

/// The glow around a face while its person speaks, reaching further the louder they are
/// (`level`, from 0 to 1).
pub(crate) fn speaking_glow(level: f32, colour: gpui::Hsla) -> gpui::BoxShadow {
    gpui::BoxShadow {
        color: colour.opacity(0.5),
        offset: gpui::point(px(0.0), px(0.0)),
        blur_radius: px(glow(level)),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// The colour a face's speaking ring and glow light in: their own colour (`paint`), or
/// the accent when they chose none.
pub(crate) fn ring_colour(paint: Option<crate::avatar::Paint>, t: &Theme) -> gpui::Hsla {
    paint.map_or(t.colors.accent, |p| p.ring(t))
}

/// `picture` (an avatar `size` across), ringed in `colour` ([`ring_colour`]) with a glow
/// that follows the voice while its person speaks (`level`, from 0 to 1). The ring sits
/// outside the picture, so nothing moves when it lights: one look wherever a face is
/// shown in voice. The glow is drawn behind the picture, so the face keeps its colours.
pub(crate) fn speaking_ring(
    picture: AnyElement,
    size: f32,
    level: Option<f32>,
    colour: gpui::Hsla,
) -> AnyElement {
    let outline = || {
        div()
            .absolute()
            .top(px(-RING_GAP))
            .left(px(-RING_GAP))
            .size(px(size + 2.0 * RING_GAP))
            .rounded(px(ring_corner(size)))
    };
    let glow = level.map(|level| outline().shadow(vec![speaking_glow(level, colour)]));
    let ring = level.map(|_| outline().border_2().border_color(colour));
    div()
        .flex_none()
        .relative()
        .size(px(size))
        .children(glow)
        .child(picture)
        .children(ring)
        .into_any_element()
}

/// How someone in voice is read out: their name, muted or deafened, their camera, and
/// what they share.
pub(crate) fn describe(name: &str, state: &VoiceStateDto) -> String {
    let mut heard = match (state.self_deaf, state.self_mute) {
        (true, _) => format!("{name}, deafened"),
        (false, _) if state.muted_by_staff => name.to_owned(),
        (false, true) => format!("{name}, muted"),
        (false, false) => name.to_owned(),
    };
    if state.muted_by_staff {
        heard.push_str(", muted by a moderator");
    }
    if state.camera {
        heard.push_str(", camera on");
    }
    if state.terminal.is_some() {
        heard.push_str(", sharing a terminal");
    }
    if let (Some(first), Some(second)) = (state.sharing, state.second_share) {
        return match [first.kind, second.kind] {
            [Some(ShareKind::Window), Some(ShareKind::Window)] => {
                format!("{heard}, sharing two windows")
            }
            _ => format!("{heard}, sharing two screens"),
        };
    }
    let Some(share) = state.sharing.or(state.second_share) else {
        return heard;
    };
    match share.kind {
        Some(ShareKind::Window) => format!("{heard}, sharing a window"),
        Some(ShareKind::Screen) => format!("{heard}, sharing their screen"),
        Some(ShareKind::Other) | None => format!("{heard}, sharing"),
    }
}

/// Someone in voice this device doesn't know yet; they're being looked up.
fn stranger(id: UserId) -> UserDto {
    UserDto {
        id,
        username: String::new(),
        display_name: "…".into(),
        avatar: None,
        bot: false,
    }
}

/// The mark beside someone in voice who can't hear or isn't heard: deafened, else muted.
pub(crate) fn mute_mark(state: &VoiceStateDto) -> Option<Icon> {
    match (state.self_deaf, state.self_mute || state.muted_by_staff) {
        (true, _) => Some(Icon::Deafen),
        (false, true) => Some(Icon::Muted),
        (false, false) => None,
    }
}

/// The connection as the voice bar shows it: bars out of three, and in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Signal {
    pub bars: u8,
    pub label: &'static str,
    pub tone: Tone,
}

pub(crate) fn signal(quality: CallQuality) -> Signal {
    let (bars, label, tone) = match quality {
        CallQuality::Good => (3, "Connection good", Tone::Good),
        CallQuality::Fair => (2, "Connection fair", Tone::Warn),
        CallQuality::Poor => (1, "Connection poor", Tone::Bad),
    };
    Signal { bars, label, tone }
}

/// A signal's three bars, the last of them `high`, those that are out in `out`: for a row
/// with its children at the end.
pub(crate) fn signal_bars(
    s: Signal,
    high: f32,
    out: gpui::Hsla,
    c: &crate::theme::ThemeColors,
) -> impl Iterator<Item = Div> {
    let on = tone_color(s.tone, c);
    (1..=3u8).map(move |n| {
        div()
            .w(px((high * 3.0 / 13.0).max(2.0)))
            .h(px(high * (4.0 + 3.0 * f32::from(n)) / 13.0))
            .rounded(px(1.0))
            .bg(if n <= s.bars { on } else { out })
    })
}

/// What the voice bar says when the server never heard your mute or deafen.
fn out_of_step_line(choice: VoiceChoice) -> &'static str {
    match choice.self_deaf {
        true => "Couldn't tell others you deafened: they may see you as listening",
        false => "Couldn't tell others you muted: they may see you unmuted",
    }
}

/// What to say when a change of your mute or deafen didn't reach the server, if one
/// didn't: going quieter (`out_of_step`, others may see you louder than `choice`) or
/// louder (`louder`, the choice not told: you're still quieter).
fn not_told_line(
    out_of_step: bool,
    choice: VoiceChoice,
    louder: Option<VoiceChoice>,
) -> Option<&'static str> {
    if out_of_step {
        return Some(out_of_step_line(choice));
    }
    let wanted = louder?;
    Some(match choice.self_deaf && !wanted.self_deaf {
        true => "Couldn't undeafen: you're still deafened",
        false => "Couldn't unmute: you're still muted",
    })
}

pub(crate) fn tone_color(tone: Tone, c: &crate::theme::ThemeColors) -> gpui::Hsla {
    match tone {
        Tone::Good => c.success,
        Tone::Quiet => c.muted,
        Tone::Warn => c.warning,
        Tone::Bad => c.danger,
    }
}

/// How the voice bar's heading is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Quiet,
    Warn,
    Bad,
}

/// What the bar says of your call: where it is, or what's wrong with it; and under that how
/// it's doing or what to do, when that's worth saying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallLine {
    pub heading: String,
    pub detail: Option<String>,
    pub tone: Tone,
}

impl CallLine {
    fn new(heading: &str, detail: &str, tone: Tone) -> Self {
        CallLine {
            heading: heading.into(),
            detail: Some(detail.into()),
            tone,
        }
    }

    /// All of it for a screen reader, for a call in `place`.
    pub(crate) fn said(&self, place: &str) -> String {
        let heading = Some(self.heading.as_str()).filter(|heading| *heading != place);
        let rest = heading.into_iter().chain(self.detail.as_deref());
        rest.fold(format!("In voice: {place}"), |said, more| {
            format!("{said}, {more}")
        })
    }
}

/// The voice bar for a seat in `channel`: on this device (`here`) it follows the call.
pub(crate) fn call_line(here: bool, state: CallState, channel: &str) -> CallLine {
    if !here {
        return CallLine::new(channel, "On another device", Tone::Good);
    }
    match state {
        CallState::Idle | CallState::Connected => CallLine {
            heading: channel.into(),
            detail: None,
            tone: Tone::Good,
        },
        CallState::Connecting => CallLine::new(channel, "Connecting…", Tone::Quiet),
        CallState::Reconnecting => CallLine::new(channel, "Reconnecting…", Tone::Warn),
        CallState::Unavailable => CallLine::new(
            "In voice, no audio",
            "This server has no voice service",
            Tone::Warn,
        ),
        CallState::NoDevices => CallLine::new(
            "Microphone unavailable",
            "Allow access or plug one in, then try again",
            Tone::Bad,
        ),
    }
}

/// What the voice bar says instead while your microphone isn't in this device's call: you
/// hear the others, and they don't hear you, whatever the mute button shows.
pub(crate) fn microphone_line(
    here: bool,
    call: CallState,
    microphone: MicrophoneState,
) -> Option<CallLine> {
    if !here || call != CallState::Connected {
        return None;
    }
    let (detail, tone) = match microphone {
        MicrophoneState::InTheCall => return None,
        MicrophoneState::GettingBack => ("Getting your microphone back into the call…", Tone::Warn),
        MicrophoneState::Lost => ("Your microphone dropped out of the call", Tone::Bad),
        MicrophoneState::NotAllowed => ("You can't speak here right now", Tone::Warn),
    };
    Some(CallLine::new("Others can't hear you", detail, tone))
}

/// Why nobody hears you though you're in the call, whatever your mute, as a sentence for the
/// microphone's button. `None` while your microphone is there, and while you're still joining:
/// what you choose then shows on the button, and goes with the join.
pub(crate) fn no_microphone(call: CallState, microphone: MicrophoneState) -> Option<&'static str> {
    match (call, microphone) {
        (CallState::NoDevices, _) => Some("Your microphone is unavailable."),
        (CallState::Unavailable, _) => Some("This server has no voice service."),
        (CallState::Reconnecting, _) => Some("The call is reconnecting."),
        (CallState::Connected, MicrophoneState::GettingBack) => {
            Some("Your microphone is coming back.")
        }
        (CallState::Connected, MicrophoneState::Lost) => {
            Some("Your microphone dropped out of the call.")
        }
        (CallState::Connected, MicrophoneState::NotAllowed) => {
            Some("You can't speak here right now.")
        }
        (CallState::Connected, MicrophoneState::InTheCall)
        | (CallState::Idle | CallState::Connecting, _) => None,
    }
}

/// A channel named in running text: `#name` for a text channel, the bare name for a
/// voice channel, whose speaker icon stands in for the hash everywhere else.
pub(crate) fn prose_name(ch: &ChannelSummary) -> String {
    match ch.medium {
        ChannelMedium::Text | ChannelMedium::Forum | ChannelMedium::Unknown => {
            format!("#{}", ch.name)
        }
        ChannelMedium::Voice => ch.name.clone(),
    }
}

/// The sidebar icon for a channel.
pub(crate) fn channel_icon(ch: &ChannelSummary) -> Icon {
    match (ch.medium, ch.kind) {
        (ChannelMedium::Voice, _) => Icon::Voice,
        // One icon for a forum, public or private, until forums get their own (a later
        // slice); its details say which.
        (ChannelMedium::Forum, _) => Icon::Thread,
        (
            ChannelMedium::Text | ChannelMedium::Unknown,
            yapp_domain::ChannelKind::Private | yapp_domain::ChannelKind::Unknown,
        ) => Icon::PrivateChannel,
        (ChannelMedium::Text | ChannelMedium::Unknown, yapp_domain::ChannelKind::Public) => {
            Icon::Channel
        }
    }
}

/// Whether a channel is private and its icon doesn't show that, so a lock has to.
pub(crate) fn needs_lock(ch: &ChannelSummary) -> bool {
    ch.kind != yapp_domain::ChannelKind::Public && channel_icon(ch) != Icon::PrivateChannel
}

/// Where your call's box is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallBox {
    /// At the foot of the sidebar.
    Sidebar,
    /// At the foot of the settings' list, which covers that one (`settings_popup.rs`).
    Settings,
    /// There in a small window: where it is, what's wrong, and the buttons you need.
    SettingsInShort,
}

impl Shell {
    /// Whether the box at `place` is the one you use: with the settings open that's theirs, and
    /// the sidebar's is only seen beside them. What there is one of (the keys on a control, an
    /// open menu) is drawn in that one alone.
    pub(crate) fn uses_box(&self, place: CallBox) -> bool {
        (place == CallBox::Sidebar) == self.settings_popup().is_none()
    }

    /// For each voice channel in the open workspace that has people in it, the list shown
    /// under its row.
    pub(crate) fn voice_rosters(
        &mut self,
        cx: &mut Context<Self>,
    ) -> HashMap<ChannelId, AnyElement> {
        let voice_channels: Vec<ChannelId> = self
            .workspaces
            .get(self.ws_ix)
            .into_iter()
            .flat_map(|w| w.channels.iter())
            .filter(|ch| ch.medium == ChannelMedium::Voice)
            .map(|ch| ch.id)
            .collect();
        let mut rosters = HashMap::new();
        for channel in voice_channels {
            let states = self.client.voice_in(channel);
            if states.is_empty() {
                continue;
            }
            let (listed, more) = room_row::listed(states);
            let mut rows: Vec<AnyElement> = listed
                .iter()
                .map(|state| self.render_voice_person(state, cx))
                .collect();
            if more > 0 {
                rows.push(self.render_more_in_room(channel, more, cx));
            }
            let roster = div()
                .id(SharedString::from(format!("voice-roster-{channel}")))
                .role(Role::List)
                .aria_label("In voice")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .pl(Theme::space(6))
                .children(rows)
                .into_any_element();
            rosters.insert(channel, roster);
        }
        rosters
    }

    fn render_voice_person(&mut self, state: &VoiceStateDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let person = self.client.known_user(state.user_id);
        let person = person.unwrap_or_else(|| stranger(state.user_id));
        let speaking = self.speaking_level(state.user_id, cx).is_some();
        let face = self.render_avatar(&person, ROSTER_AVATAR, cx);
        let face = self.lit_faces.note(Face::InRoom(state.user_id), face);
        // Room for the ring outside the picture, so a lit ring keeps to its own row.
        let picture = div().m(px(3.0)).child(face);
        let plays = self.played_by(state.user_id);
        let label = self.describe_in_voice(&person.display_name, state, speaking);
        let label = match &plays {
            Some(plays) => format!("{label}, {plays}"),
            None => label,
        };
        let sounds = self.sound_in_words(state.user_id).is_some();
        let marker = mute_mark(state);
        let marker_color = match state.muted_by_staff {
            true => c.warning,
            false => c.muted,
        };
        let place = MenuPlace::VoiceList(person.id);
        let [for_click, for_press, for_keys] = [person.clone(), person.clone(), person.clone()];
        let drag = self.may_drag(person.id).then(|| PersonDrag {
            user: person.clone(),
            from: state.channel_id,
        });
        let shell = cx.weak_entity();
        let under = UnderButton::default();
        div()
            .id(SharedString::from(format!("in-voice-{}", state.user_id)))
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .debug_selector(|| format!("in-voice-{}", state.user_id))
            .map(reachable)
            .relative()
            .child(under.watch())
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.bg(c.hover))
            // Their menu, and for those you may move, a drag to another room.
            .on_click(cx.listener(move |this, click, window, cx| {
                match popover::pressed_at(click) {
                    pressed @ Some(_) => {
                        let (person, at) = (for_click.clone(), under.at());
                        this.person_clicked(person, place, at, pressed, window, cx)
                    }
                    None => this.person_keyed(for_click.clone(), place, window, cx),
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.person_right_clicked(for_press.clone(), place, press, window, cx)
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.person_keyed(for_keys.clone(), place, window, cx)
            }))
            .when_some(drag, |d, drag| {
                Self::notes_press(d, cx).on_drag(drag, move |who, _, _, cx| {
                    let who = who.clone();
                    let picked_up = shell.update(cx, |this, cx| this.pick_up(who, cx));
                    picked_up.unwrap_or_else(|_| cx.new(|_| Carried::nobody()))
                })
            })
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .py(px(2.0))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(person.display_name),
            )
            .children(self.aside_sign("list", state, 13.0))
            .when(state.shares_a_screen(), |d| {
                d.child(icon(Icon::Share, 13.0, c.accent_text))
            })
            .when(state.terminal.is_some(), |d| {
                d.child(icon(Icon::Terminal, 13.0, c.accent_text))
            })
            .when(sounds, |d| d.child(icon(Icon::Sounds, 13.0, c.accent_text)))
            .when(state.camera, |d| d.child(icon(Icon::Camera, 13.0, c.muted)))
            .children(plays.map(|_| crate::games::signs::sign(13.0, &t)))
            .children(self.played_sign("list", person.id))
            .children(self.volume_sign("list", person.id, 13.0))
            .children(marker.map(|m| icon(m, 13.0, marker_color)))
            .children(self.render_person_menu(place, cx))
            .into_any_element()
    }

    /// `face` as it's lit now, to draw over where the sidebar has it; `None` while its
    /// person isn't speaking.
    pub(crate) fn render_lit_face(
        &mut self,
        face: Face,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match face {
            Face::InRoom(user) => {
                let level = self.speaking_level(user, cx)?;
                let person = self.client.known_user(user);
                let person = person.unwrap_or_else(|| stranger(user));
                let picture = self.render_avatar(&person, ROSTER_AVATAR, cx);
                let ring = self.voice_ring(user);
                let lit = speaking_ring(picture, ROSTER_AVATAR, Some(level), ring);
                let lit = div().size_full().child(lit);
                Some(
                    lit.debug_selector(|| "lit-in-room".to_owned())
                        .into_any_element(),
                )
            }
            Face::InBox(user) => self.render_lit_call_face(user, cx),
            Face::You => self.render_lit_you(cx),
            Face::Lasted => self.render_lit_time(),
        }
    }

    /// Someone in your call began or stopped speaking, or got louder: many times a
    /// second, so only what shows it is drawn again. That's the faces over the sidebar,
    /// with the stage, and the people beside the messages.
    pub(crate) fn speaking_changed(&mut self, cx: &mut Context<Self>) {
        self.lit_faces.light.update(cx, |_, cx| cx.notify());
        self.make_place_for_speaker(cx);
        if self.left_at.details_open && self.thread.is_none() {
            self.sections.side.update(cx, |_, cx| cx.notify());
        }
    }

    /// The colour `user`'s face lights in while they speak.
    pub(crate) fn voice_ring(&self, user: UserId) -> gpui::Hsla {
        ring_colour(self.chosen_paint(user), &self.theme)
    }

    /// How loud `user` is speaking in your call now, if they are; always the same with
    /// reduced motion, so a ring lights and goes out but doesn't move with the voice.
    pub(crate) fn speaking_level(&self, user: UserId, cx: &gpui::App) -> Option<f32> {
        self.client
            .speakers()
            .into_iter()
            .find(|s| s.user == user)
            .map(|s| match cx.reduce_motion() {
                true => STEADY,
                false => s.level,
            })
    }

    /// How the connection is, once there are numbers: only for a call up on this device.
    /// The voice bar's connection bars, and the call details over them, show only then.
    pub(crate) fn connection_quality(&self) -> Option<CallQuality> {
        self.connected_here()
            .then(|| self.client.call_stats())
            .flatten()
            .and_then(|s| s.quality())
    }

    /// Whether a call is up on this device, and not reconnecting: only then do its numbers
    /// say how it is now.
    pub(crate) fn connected_here(&self) -> bool {
        let here = self.client.voice_here();
        here.is_some()
            && here == self.client.my_voice_channel()
            && self.client.call_state() == CallState::Connected
    }

    /// A call by the place it's in: its voice channel's name, or a conversation's people.
    pub(crate) fn call_name(&self, channel: ChannelId) -> String {
        self.workspaces
            .iter()
            .flat_map(|w| w.channels.iter())
            .find(|ch| ch.id == channel)
            .map(|ch| ch.name.clone())
            // A call in a direct or group conversation goes by its people.
            .or_else(|| self.direct_name(channel))
            .unwrap_or_default()
    }

    /// How your call in `channel` is, for the voice bar and for the rail (`sidebar.rs`), so that
    /// they never disagree.
    pub(crate) fn how_your_call_is(&self, channel: ChannelId) -> CallLine {
        let name = self.call_name(channel);
        let here = self.client.voice_here() == Some(channel);
        let call = self.client.call_state();
        let microphone = self.client.microphone_state();
        let mut line =
            microphone_line(here, call, microphone).unwrap_or_else(|| call_line(here, call, &name));
        // In no good colour yet, and in words once it lasts.
        if here && call == CallState::Connecting && !self.says_connecting() {
            line.detail = None;
        }
        // Someone else keeps you quiet: that says more than what it does to the call.
        let held = (here && call == CallState::Connected)
            .then(|| self.client.microphone_held_back())
            .flatten()
            .and_then(voice_host::held_back);
        if let Some((why, how_long)) = held {
            line = CallLine::new(why, &how_long, Tone::Warn);
        }
        // In a working call with push-to-talk, the second line says how to talk instead.
        let talks = line.tone == Tone::Good && here;
        if talks && self.client.voice_input() == VoiceInput::PushToTalk {
            line.detail = Some(match self.client.push_to_talk_key() {
                _ if self.client.mic_open() => "Talking".to_owned(),
                Some(key) => format!("Hold {} to talk", crate::push_to_talk::key_label(&key)),
                None => "Set a push-to-talk key in Settings".to_owned(),
            });
        }
        line
    }

    /// The top of your bar while you're in voice: where, how the connection is, and Leave;
    /// what's wrong, if something is; then the microphone, the headphones, the camera and
    /// your screen.
    ///
    /// `live` is who's in it, and what else there is of it while it isn't on screen
    /// (`live_call.rs`).
    pub(crate) fn render_voice_bar(
        &self,
        place: CallBox,
        live: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let channel = self.client.my_voice_channel()?;
        let t = self.theme;
        let c = t.colors;
        let name = self.call_name(channel);
        let here = self.client.voice_here() == Some(channel);
        let call = self.client.call_state();
        let microphone = self.client.microphone_state();
        let line = self.how_your_call_is(channel);
        let color = tone_color(line.tone, &c);
        // Its community is on the name for the pointer, and read out with it.
        let community = self.community_of_call(channel);
        let community = community.map(|ix| self.workspaces[ix].name.clone());
        let good = line.tone == Tone::Good;
        let short = place == CallBox::SettingsInShort;
        let detail = line.detail.clone();
        // Drawn over the sidebar as it goes on, so only there.
        let timed = good && here && place == CallBox::Sidebar;
        let lasted = timed.then(|| self.render_time_in_call()).flatten();
        let no_devices = here && call == CallState::NoDevices;
        let lost = here && call == CallState::Connected && microphone == MicrophoneState::Lost;
        // A call that isn't going well says why in full: its lines wrap instead of being
        // cut short.
        let explain = matches!(line.tone, Tone::Warn | Tone::Bad);
        let said = SharedString::from(line.said(&name));
        let unnamed = line.heading != name;
        let leave = self.render_leave_voice("voice-leave", cx);
        // From the settings it's closing them that leads back.
        let back = self
            .way_back_to_call()
            .filter(|_| place == CallBox::Sidebar);
        let no_name = unnamed && (back.is_some() || place != CallBox::Sidebar);
        let heading = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .pt(px(3.0))
            .pl(px(8.0))
            .pr(px(3.0))
            .child(icon(Icon::Voice, t.layout.icon, color))
            .child(
                div()
                    .id("live-call-back")
                    .flex_1()
                    .min_w_0()
                    .pl(px(3.0))
                    .rounded(px(t.radius.xs))
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .when(!explain, |d| d.truncate())
                    .when_some(community.clone(), |d, at| {
                        d.tooltip(Tooltip::builder(at, t))
                    })
                    .when_some(back, |d, back| {
                        d.role(Role::Button)
                            .aria_label(back)
                            .map(reachable)
                            .cursor_pointer()
                            .hover(|s| s.bg(c.hover))
                            .focus_visible(|s| s.bg(c.hover))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.back_to_call(window, cx)),
                            )
                    })
                    .child(line.heading),
            )
            .children(lasted)
            .when(!short, |d| {
                let quality = self.connection_quality();
                d.children(quality.map(|q| self.render_signal(signal(q), place, window, cx)))
            });
        let more = div()
            .debug_selector(|| "voice-bar-words".to_owned())
            .px(px(8.0))
            .flex()
            .flex_col()
            .text_size(px(t.size.caption))
            // The first line is about what's wrong, and the room isn't on screen to say it.
            .when(no_name, |d| {
                let which = div().debug_selector(|| "voice-bar-room".to_owned());
                d.child(which.truncate().child(name.clone()))
            })
            .children(detail.map(|detail| {
                div()
                    .text_color(c.muted)
                    .when(!explain, |d| d.truncate())
                    .child(detail)
            }))
            .when(no_devices, |d| d.child(self.render_no_devices_actions(cx)))
            .when(lost, |d| d.child(self.render_lost_microphone_action(cx)))
            .when_some(here.then(|| self.not_told()).flatten(), |d, line| {
                d.child(self.render_not_told(line, cx))
            })
            .children(
                here.then(|| self.render_call_rules_note(channel, cx))
                    .flatten(),
            );
        let leaving = here.then(|| self.render_leaving_alone(cx)).flatten();
        let more = leaving.unwrap_or(more);
        let sharers = (here && !short).then(|| self.render_sharers(place, cx));
        let sharers = sharers.flatten();
        let controls = [
            self.render_microphone("voice-bar", cx),
            self.render_headphones("voice-bar", cx),
        ]
        .into_iter()
        // In short they're there while the others get something from them.
        .chain(match short && self.client.camera() == YourCamera::Off {
            true => None,
            false => self.render_voice_bar_camera(cx),
        })
        .chain(match short && self.your_sign().is_none() {
            true => None,
            false => self.render_share("voice-bar-share", cx),
        });
        // Leave is beside the room's name, or in short the last of the buttons.
        let (heading, last) = match short {
            true => (heading, Some(leave)),
            false => (heading.child(leave), None),
        };
        let controls: Vec<_> = (controls.chain(last))
            .map(|button| button.w_auto().flex_1())
            .collect();
        Some(
            div()
                .id("voice-bar")
                .role(Role::Region)
                .aria_label(said)
                .when_some(community, |d, at| d.aria_description(at))
                .flex()
                .flex_col()
                .child(heading)
                .child(more)
                .children(live)
                .children(self.render_aside(place, cx))
                .children(sharers)
                .child(
                    div()
                        .debug_selector(|| "voice-bar-buttons".to_owned())
                        .flex()
                        // Room for the keyboard's ring, 4 px around a button.
                        .gap(px(5.0))
                        .px(px(5.0))
                        .py(px(4.0))
                        .children(controls),
                ),
        )
    }

    /// Leave, for the voice bar and the rail.
    pub(crate) fn render_leave_voice(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        IconButton::new(id, Icon::LeaveVoice, "Leave voice")
            .tint(self.theme.colors.danger)
            .build(&self.theme)
            .on_click(cx.listener(|this, _, _, cx| this.leave_call(cx)))
    }

    /// Bars for the connection; pressing them shows the call's details above the bar.
    fn render_signal(
        &self,
        s: Signal,
        place: CallBox,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let bars = signal_bars(s, 13.0, c.line, &c);
        let open = self.call_details.is_open();
        let used = self.uses_box(place);
        div()
            .relative()
            .child(
                div()
                    .id("voice-signal")
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{}, call details", s.label)))
                    .aria_expanded(open)
                    .map(reachable)
                    .when(used, |d| d.track_focus(&self.call_details.bars))
                    .debug_selector(|| "voice-signal".into())
                    .tooltip(Tooltip::builder(s.label, t))
                    .flex()
                    .items_end()
                    .gap(px(2.0))
                    .h(px(28.0))
                    .px(Theme::space(1))
                    .pb(px(8.0))
                    .rounded(px(t.radius.sm))
                    .cursor_pointer()
                    .map(|d| match open {
                        true => d.bg(c.accent_pill),
                        false => d.hover(|st| st.bg(c.hover)),
                    })
                    .focus_visible(|st| st.bg(c.hover))
                    .on_click(cx.listener(|this, click, window, cx| {
                        this.press_connection_bars(click, window, cx)
                    }))
                    .children(bars),
            )
            .when(open && used, |d| {
                d.child(
                    div().absolute().top_0().right_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::BottomRight)
                                .offset(point(px(0.0), px(-6.0)))
                                .snap_to_window_with_margin(px(8.0))
                                .child(self.render_call_details(window, cx)),
                        )
                        .with_priority(1),
                    ),
                )
            })
            .into_any_element()
    }

    /// Under "Microphone unavailable": try again, and on macOS, where to allow it.
    /// Your mute (or deafen) never reached the server: nothing is sent, but others may
    /// see you unmuted. Says so, with a way to tell them again.
    pub(crate) fn not_told(&self) -> Option<&'static str> {
        let client = &self.client;
        not_told_line(
            client.voice_out_of_step(),
            client.voice_choice(),
            client.voice_louder_not_told(),
        )
    }

    fn render_not_told(&self, line: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        div()
            .flex()
            .flex_wrap()
            .gap(Theme::space(2))
            .pt(px(2.0))
            .text_size(px(t.size.caption))
            .child(div().text_color(c.warning).child(line))
            .child(
                form::link("voice-retell", "Try again", c.accent_text, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        let client = this.client.clone();
                        this.voice_job(async move { client.retell_voice_choice().await }, cx);
                    },
                )),
            )
            .into_any_element()
    }

    /// Under "Others can't hear you": try to bring the microphone back once more.
    fn render_lost_microphone_action(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .pt(px(2.0))
            .text_size(px(t.size.caption))
            .child(
                form::link(
                    "voice-microphone-retry",
                    "Try again",
                    t.colors.accent_text,
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.client.bring_microphone_back();
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    fn render_no_devices_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        div()
            .flex()
            .gap(Theme::space(3))
            .pt(px(2.0))
            .text_size(px(t.size.caption))
            .child(
                form::link("voice-retry", "Try again", c.accent_text, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.client.retry_call();
                        cx.notify();
                    },
                )),
            )
            .when(cfg!(target_os = "macos"), |d| {
                d.child(
                    form::link("voice-privacy", "Microphone settings", c.accent_text, &t).on_click(
                        |_, _, cx| {
                            cx.open_url(
                                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
                            )
                        },
                    ),
                )
            })
            .into_any_element()
    }

    pub(crate) fn join_voice(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        #[cfg(test)]
        crate::room_row::tests::asked_to_join(channel, false, cx);
        let client = self.client.clone();
        self.voice_job(async move { client.join_voice(channel).await }, cx);
    }

    /// Run a voice change on the client's runtime; a failure shows where the composer's
    /// errors do, or in a toast while a page covers it. The change itself arrives as
    /// [`yapp_client_core::ClientEvent::VoiceChanged`].
    pub(crate) fn voice_job(
        &mut self,
        job: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let failed = |this: &mut Self, e: &ClientError, cx: &mut Context<Self>| {
            // Neither is in sight from the settings.
            if this.page_open() || this.settings_popup().is_some() {
                this.show_toast(crate::errors::user_message(e, "the server"), None, cx);
            } else {
                this.show_failure(None, e, cx);
            }
        };
        self.voice_job_or(job, failed, cx)
    }

    /// [`Self::voice_job`], where `failed` says it in its own words.
    pub(crate) fn voice_job_or(
        &mut self,
        job: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        failed: impl FnOnce(&mut Self, &ClientError, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(job);
        self.voice_jobs += 1;
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_jobs -= 1;
                this.restart_may_wait(cx);
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => failed(this, &e, cx),
                    Err(e) => this.show_problem(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::ProfileColour;
    use yapp_protocol::share::ShareDto;

    use super::*;
    use crate::avatar::Paint;

    #[test]
    fn a_speaking_ring_is_the_accent_without_a_colour_and_theirs_with_one() {
        for dark in [false, true] {
            let t = Theme::load(dark);
            assert_eq!(ring_colour(None, &t), t.colors.accent, "as today");
            let teal = Paint::chosen(Some(ProfileColour::Teal));
            assert_eq!(ring_colour(teal, &t), teal.expect("teal").ring(&t));
        }
    }

    #[test]
    fn someone_a_moderator_muted_is_read_out_as_that() {
        let seat = |self_deaf| VoiceStateDto {
            user_id: UserId::new(),
            channel_id: ChannelId::new(),
            self_mute: true,
            self_deaf,
            sharing: None,
            camera: false,
            muted_by_staff: true,
            terminal: None,
            aside: None,
            second_share: None,
        };
        assert_eq!(describe("Kim", &seat(false)), "Kim, muted by a moderator");
        assert_eq!(
            describe("Kim", &seat(true)),
            "Kim, deafened, muted by a moderator"
        );
    }

    #[test]
    fn a_mute_the_server_never_heard_says_what_others_may_see() {
        let muted = VoiceChoice {
            self_mute: true,
            self_deaf: false,
        };
        assert!(out_of_step_line(muted).contains("they may see you unmuted"));
        let deaf = VoiceChoice {
            self_mute: true,
            self_deaf: true,
        };
        assert!(out_of_step_line(deaf).starts_with("Couldn't tell others you deafened"));
    }

    #[test]
    fn an_unmute_the_server_never_heard_says_you_are_still_muted() {
        let open = VoiceChoice::default();
        let muted = VoiceChoice {
            self_mute: true,
            self_deaf: false,
        };
        let deaf = VoiceChoice {
            self_mute: true,
            self_deaf: true,
        };
        assert_eq!(not_told_line(false, muted, None), None, "all told");
        assert_eq!(
            not_told_line(false, muted, Some(open)),
            Some("Couldn't unmute: you're still muted")
        );
        assert_eq!(
            not_told_line(false, deaf, Some(muted)),
            Some("Couldn't undeafen: you're still deafened")
        );
        assert!(
            not_told_line(true, muted, None)
                .unwrap()
                .contains("may see you unmuted")
        );
    }

    fn channel(medium: ChannelMedium) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: yapp_domain::WorkspaceId::new(),
            name: "lounge".into(),
            kind: yapp_domain::ChannelKind::Public,
            medium,
            latest_seq: yapp_domain::Seq::ZERO,
            contiguous_seq: yapp_domain::Seq::ZERO,
            unread: 0,
            mentions: 0,
            topic: String::new(),
            muted: false,
            muted_until: None,
        }
    }

    #[test]
    fn a_text_channel_is_named_with_a_hash_and_a_voice_channel_without() {
        assert_eq!(prose_name(&channel(ChannelMedium::Text)), "#lounge");
        assert_eq!(prose_name(&channel(ChannelMedium::Voice)), "lounge");
    }

    #[test]
    fn the_ring_keeps_the_avatars_shape() {
        // Its corners run parallel to the picture's, RING_GAP out: a rounded square
        // around a rounded square, never a circle.
        assert_eq!(ring_corner(32.0), crate::avatar::corner(32.0) + RING_GAP);
        assert_eq!(ring_corner(20.0), crate::avatar::corner(20.0) + RING_GAP);
    }

    #[test]
    fn the_glow_follows_the_voice_level() {
        assert_eq!(glow(0.0), GLOW_MIN);
        assert_eq!(glow(1.0), GLOW_MAX);
        assert!(glow(0.2) < glow(0.6), "louder glows more");
        assert_eq!(glow(3.0), GLOW_MAX, "levels past full are full");
        assert_eq!(
            glow(f32::NAN),
            GLOW_MIN,
            "a level that isn't a number glows least"
        );
        assert_eq!(glow(-1.0), GLOW_MIN);
    }

    #[test]
    fn the_connection_shows_as_bars_and_says_how_it_is() {
        use yapp_client_core::call::CallQuality;
        let read = |q| {
            let s = signal(q);
            (s.bars, s.label, s.tone)
        };
        assert_eq!(read(CallQuality::Good), (3, "Connection good", Tone::Good));
        assert_eq!(read(CallQuality::Fair), (2, "Connection fair", Tone::Warn));
        assert_eq!(read(CallQuality::Poor), (1, "Connection poor", Tone::Bad));
    }

    #[test]
    fn the_voice_bar_says_how_the_call_is_doing() {
        use yapp_client_core::call::CallState;
        let line = |here, state| call_line(here, state, "lounge");
        assert_eq!(
            line(true, CallState::Connected),
            CallLine {
                heading: "lounge".into(),
                detail: None,
                tone: Tone::Good
            }
        );
        assert_eq!(
            line(true, CallState::Connecting),
            CallLine::new("lounge", "Connecting…", Tone::Quiet)
        );
        assert_eq!(
            line(true, CallState::Reconnecting),
            CallLine::new("lounge", "Reconnecting…", Tone::Warn)
        );
        assert_eq!(
            line(true, CallState::Unavailable),
            CallLine::new(
                "In voice, no audio",
                "This server has no voice service",
                Tone::Warn
            )
        );
        assert_eq!(
            line(true, CallState::NoDevices),
            CallLine::new(
                "Microphone unavailable",
                "Allow access or plug one in, then try again",
                Tone::Bad
            )
        );
        // On another device, this one's call doesn't matter.
        assert_eq!(
            line(false, CallState::Idle),
            CallLine::new("lounge", "On another device", Tone::Good)
        );
    }

    #[test]
    fn a_screen_reader_hears_the_place_and_whats_wrong() {
        let said = |line: CallLine| line.said("lounge");
        let call = |state| call_line(true, state, "lounge");
        assert_eq!(said(call(CallState::Connected)), "In voice: lounge");
        assert_eq!(
            said(call(CallState::Reconnecting)),
            "In voice: lounge, Reconnecting…"
        );
        assert_eq!(
            said(call(CallState::Unavailable)),
            "In voice: lounge, In voice, no audio, This server has no voice service"
        );
    }

    #[test]
    fn a_microphone_that_isnt_in_the_call_is_said_plainly() {
        let line = |microphone| microphone_line(true, CallState::Connected, microphone);
        assert_eq!(line(MicrophoneState::InTheCall), None);
        assert_eq!(
            line(MicrophoneState::GettingBack),
            Some(CallLine::new(
                "Others can't hear you",
                "Getting your microphone back into the call…",
                Tone::Warn
            ))
        );
        assert_eq!(
            line(MicrophoneState::Lost),
            Some(CallLine::new(
                "Others can't hear you",
                "Your microphone dropped out of the call",
                Tone::Bad
            ))
        );
        assert_eq!(
            line(MicrophoneState::NotAllowed),
            Some(CallLine::new(
                "Others can't hear you",
                "You can't speak here right now",
                Tone::Warn
            ))
        );
        // Another device's call, or one that is down, says its own.
        let lost = MicrophoneState::Lost;
        assert_eq!(microphone_line(false, CallState::Idle, lost), None);
        assert_eq!(microphone_line(true, CallState::Reconnecting, lost), None);
    }

    #[test]
    fn people_in_voice_are_read_out_with_mute_or_deafen() {
        let state = |mute, deaf| VoiceStateDto {
            user_id: UserId::new(),
            channel_id: ChannelId::new(),
            self_mute: mute,
            self_deaf: deaf,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
        };
        assert_eq!(describe("Ada", &state(false, false)), "Ada");
        assert_eq!(describe("Ada", &state(true, false)), "Ada, muted");
        assert_eq!(describe("Ada", &state(true, true)), "Ada, deafened");
        let sharing = |mute, kind| VoiceStateDto {
            sharing: Some(ShareDto {
                kind,
                since: time::OffsetDateTime::UNIX_EPOCH,
            }),
            ..state(mute, false)
        };
        assert_eq!(
            describe("Ada", &sharing(false, Some(ShareKind::Window))),
            "Ada, sharing a window"
        );
        assert_eq!(
            describe("Ada", &sharing(true, Some(ShareKind::Screen))),
            "Ada, muted, sharing their screen"
        );
        assert_eq!(describe("Ada", &sharing(false, None)), "Ada, sharing");
        let camera = |state: VoiceStateDto| VoiceStateDto {
            camera: true,
            ..state
        };
        assert_eq!(
            describe("Ada", &camera(state(true, false))),
            "Ada, muted, camera on"
        );
        assert_eq!(
            describe("Ada", &camera(sharing(false, Some(ShareKind::Screen)))),
            "Ada, camera on, sharing their screen"
        );
    }
}
