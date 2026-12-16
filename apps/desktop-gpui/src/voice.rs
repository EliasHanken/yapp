//! Voice channels in the app (M2a slice 1, no audio yet). Under each voice channel in
//! the sidebar, who is in it and whether they muted or deafened themselves. An open
//! voice channel's header offers Join. While you're in voice, a bar above your card
//! shows where, with mute, deafen and leave.

use std::collections::HashMap;
use std::future::Future;

use gpui::{
    Anchor, AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement as _,
    IntoElement as _, MouseDownEvent, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, anchored, deferred, div, point,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::call::{CallQuality, CallState};
use yapp_client_core::{ClientError, VoiceInput};
use yapp_domain::{ChannelId, ChannelMedium};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::share::ShareKind;

use crate::errors;
use crate::form;
use crate::icons::{Icon, Tooltip, icon, icon_button};
use crate::popover;
use crate::shell::Shell;
use crate::theme::Theme;

const ROSTER_AVATAR: f32 = 18.0;

/// How far the speaking glow reaches past the ring, quiet to loud, in pixels.
const GLOW_MIN: f32 = 2.0;
const GLOW_MAX: f32 = 8.0;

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

/// `picture` (an avatar `size` across), ringed in the accent colour with a glow that
/// follows the voice while its person speaks (`level`, from 0 to 1). The ring sits
/// outside the picture, so nothing moves when it lights: one look wherever a face is
/// shown in voice. The glow is drawn behind the picture, so the face keeps its colours.
pub(crate) fn speaking_ring(
    picture: AnyElement,
    size: f32,
    level: Option<f32>,
    t: &Theme,
) -> AnyElement {
    let accent = t.colors.accent;
    let outline = || {
        div()
            .absolute()
            .top(px(-RING_GAP))
            .left(px(-RING_GAP))
            .size(px(size + 2.0 * RING_GAP))
            .rounded(px(ring_corner(size)))
    };
    let glow = level.map(|level| {
        outline().shadow(vec![gpui::BoxShadow {
            color: accent.opacity(0.5),
            offset: gpui::point(px(0.0), px(0.0)),
            blur_radius: px(glow(level)),
            spread_radius: px(0.0),
            inset: false,
        }])
    });
    let ring = level.map(|_| outline().border_2().border_color(accent));
    div()
        .flex_none()
        .relative()
        .size(px(size))
        .children(glow)
        .child(picture)
        .children(ring)
        .into_any_element()
}

/// How someone in voice is read out: their name, muted or deafened, and what they
/// share.
pub(crate) fn describe(name: &str, state: &VoiceStateDto) -> String {
    let heard = match (state.self_deaf, state.self_mute) {
        (true, _) => format!("{name}, deafened"),
        (false, true) => format!("{name}, muted"),
        (false, false) => name.to_owned(),
    };
    let Some(share) = state.sharing else {
        return heard;
    };
    match share.kind {
        Some(ShareKind::Window) => format!("{heard}, sharing a window"),
        Some(ShareKind::Screen) => format!("{heard}, sharing their screen"),
        Some(ShareKind::Other) | None => format!("{heard}, sharing"),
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

fn tone_color(tone: Tone, c: &crate::theme::ThemeColors) -> gpui::Hsla {
    match tone {
        Tone::Good => c.accent,
        Tone::Quiet => c.ink_muted,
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

/// The voice bar's two lines: how the call is doing, and where or what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallLine {
    pub heading: String,
    pub detail: String,
    pub tone: Tone,
}

impl CallLine {
    fn new(heading: &str, detail: &str, tone: Tone) -> Self {
        CallLine {
            heading: heading.into(),
            detail: detail.into(),
            tone,
        }
    }
}

/// The voice bar for a seat in `channel`: on this device (`here`) it follows the call.
pub(crate) fn call_line(here: bool, state: CallState, channel: &str) -> CallLine {
    if !here {
        return CallLine::new("In voice on another device", channel, Tone::Good);
    }
    match state {
        CallState::Idle | CallState::Connected => CallLine::new("In voice", channel, Tone::Good),
        CallState::Connecting => CallLine::new("Connecting…", channel, Tone::Quiet),
        CallState::Reconnecting => CallLine::new("Reconnecting…", channel, Tone::Warn),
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

/// A channel named in running text: `#name` for a text channel, the bare name for a
/// voice channel, whose speaker icon stands in for the hash everywhere else.
pub(crate) fn prose_name(ch: &ChannelSummary) -> String {
    match ch.medium {
        ChannelMedium::Text => format!("#{}", ch.name),
        ChannelMedium::Voice => ch.name.clone(),
    }
}

/// The sidebar icon for a channel.
pub(crate) fn channel_icon(ch: &ChannelSummary) -> Icon {
    match (ch.medium, ch.kind) {
        (ChannelMedium::Voice, _) => Icon::Voice,
        (ChannelMedium::Text, yapp_domain::ChannelKind::Private) => Icon::PrivateChannel,
        (ChannelMedium::Text, yapp_domain::ChannelKind::Public) => Icon::Channel,
    }
}

impl Shell {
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
            let rows: Vec<AnyElement> = states
                .iter()
                .map(|state| self.render_voice_person(state, cx))
                .collect();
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
        let person = self.client.known_user(state.user_id).unwrap_or(UserDto {
            id: state.user_id,
            username: String::new(),
            display_name: "…".into(),
            avatar: None,
        });
        let level = self.speaking_level(state.user_id);
        let speaking = level.is_some();
        // Room for the ring outside the picture, so a lit ring keeps to its own row.
        let picture = div().m(px(3.0)).child(speaking_ring(
            self.render_avatar(&person, ROSTER_AVATAR, cx)
                .into_any_element(),
            ROSTER_AVATAR,
            level,
            &t,
        ));
        let label = match speaking {
            true => format!("{}, speaking", describe(&person.display_name, state)),
            false => describe(&person.display_name, state),
        };
        let marker = match (state.self_deaf, state.self_mute) {
            (true, _) => Some(Icon::Deafen),
            (false, true) => Some(Icon::Muted),
            (false, false) => None,
        };
        div()
            .id(SharedString::from(format!("in-voice-{}", state.user_id)))
            .role(Role::ListItem)
            .aria_label(SharedString::from(label))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .py(px(2.0))
            .text_size(px(t.size.small))
            .text_color(c.ink_muted)
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(person.display_name),
            )
            .children(marker.map(|m| icon(m, 13.0, c.ink_muted)))
            .into_any_element()
    }

    /// How loud `user` is speaking in your call now, if they are.
    pub(crate) fn speaking_level(&self, user: yapp_domain::UserId) -> Option<f32> {
        self.client
            .speakers()
            .into_iter()
            .find(|s| s.user == user)
            .map(|s| s.level)
    }

    /// Above your card while you're in voice: where, and mute, deafen and leave.
    /// How the connection is, once there are numbers: only for a call up on this device.
    /// The voice bar's connection bars, and the call details over them, show only then.
    pub(crate) fn connection_quality(&self) -> Option<CallQuality> {
        let channel = self.client.my_voice_channel()?;
        let up = self.client.voice_here() == Some(channel)
            && self.client.call_state() == CallState::Connected;
        up.then(|| self.client.call_stats())
            .flatten()
            .and_then(|s| s.quality())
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

    pub(crate) fn render_voice_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let channel = self.client.my_voice_channel()?;
        let t = self.theme;
        let c = t.colors;
        let name = self.call_name(channel);
        let choice = self.client.voice_choice();
        let here = self.client.voice_here() == Some(channel);
        let call = self.client.call_state();
        let CallLine {
            heading,
            mut detail,
            tone,
        } = call_line(here, call, &name);
        // In a working call with push-to-talk, the second line says how to talk instead.
        if tone == Tone::Good && here && self.client.voice_input() == VoiceInput::PushToTalk {
            detail = match self.client.push_to_talk_key() {
                _ if self.client.mic_open() => "Talking".to_owned(),
                Some(key) => format!("Hold {} to talk", crate::push_to_talk::key_label(&key)),
                None => "Set a push-to-talk key in Settings".to_owned(),
            };
        }
        let heading_color = tone_color(tone, &c);
        let quality = self.connection_quality();
        let no_devices = here && call == CallState::NoDevices;
        // A call that isn't going well says why in full: its lines wrap instead of being
        // cut short in the narrow sidebar.
        let explain = matches!(tone, Tone::Warn | Tone::Bad);
        let (mic, mic_label) = match choice.self_mute {
            true => (Icon::Muted, "Unmute"),
            false => (Icon::Mic, "Mute"),
        };
        let (ears, ears_label) = match choice.self_deaf {
            true => (Icon::Deafen, "Undeafen"),
            false => (Icon::Listening, "Deafen"),
        };
        Some(
            div()
                .id("voice-bar")
                .role(Role::Region)
                .aria_label(SharedString::from(format!("{heading}: {name}")))
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(3))
                .py(Theme::space(2))
                .border_t_1()
                .border_color(c.line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(t.size.small))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(heading_color)
                                .when(!explain, |d| d.truncate())
                                .child(heading),
                        )
                        .child(
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.ink_muted)
                                .when(!explain, |d| d.truncate())
                                .child(detail),
                        )
                        .when(no_devices, |d| d.child(self.render_no_devices_actions(cx))),
                )
                .children(quality.map(|q| self.render_signal(signal(q), cx)))
                .child(
                    icon_button("voice-mute", mic, mic_label, &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let client = this.client.clone();
                            let mute = !choice.self_mute;
                            this.voice_job(async move { client.set_self_mute(mute).await }, cx)
                        },
                    )),
                )
                .child(
                    icon_button("voice-deafen", ears, ears_label, &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let client = this.client.clone();
                            let deaf = !choice.self_deaf;
                            this.voice_job(async move { client.set_self_deaf(deaf).await }, cx)
                        },
                    )),
                )
                .child(
                    icon_button("voice-leave", Icon::LeaveVoice, "Leave voice", &t).on_click(
                        cx.listener(|this, _, _, cx| {
                            let client = this.client.clone();
                            this.voice_job(async move { client.leave_voice().await }, cx)
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    /// Bars for the connection; pressing them shows the call's details above the bar.
    fn render_signal(&self, s: Signal, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let on = tone_color(s.tone, &c);
        let bars = (1..=3u8).map(move |n| {
            div()
                .w(px(3.0))
                .h(px(4.0 + 3.0 * f32::from(n)))
                .rounded(px(1.0))
                .bg(if n <= s.bars { on } else { c.line })
        });
        let open = self.call_details.is_open();
        div()
            .relative()
            .child(
                div()
                    .id("voice-signal")
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{}, call details", s.label)))
                    .aria_expanded(open)
                    .tab_stop(true)
                    .tooltip(Tooltip::builder(s.label, t))
                    .flex()
                    .items_end()
                    .gap(px(2.0))
                    .h(px(28.0))
                    .px(Theme::space(1))
                    .pb(px(8.0))
                    .rounded(px(t.radius.sm))
                    .cursor_pointer()
                    .when(open, |d| d.bg(c.surface_hover))
                    .hover(|st| st.bg(c.surface_hover))
                    .focus_visible(|st| st.bg(c.surface_hover))
                    .on_click(cx.listener(|this, click, _, cx| {
                        this.call_details.clicked(popover::pressed_at(click));
                        this.call_report_copied = false;
                        cx.notify();
                    }))
                    .children(bars),
            )
            .when(open, |d| {
                d.child(
                    div().absolute().top_0().right_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::BottomRight)
                                .offset(point(px(0.0), px(-6.0)))
                                .snap_to_window_with_margin(px(8.0))
                                .child(self.render_call_details(cx)),
                        )
                        .with_priority(1),
                    ),
                )
            })
            .into_any_element()
    }

    /// The call's report, shown as it would be copied, and a way to copy it.
    fn render_call_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let report = self.client.call_report();
        let copy_label = if self.call_report_copied {
            "Copied"
        } else {
            "Copy report"
        };
        div()
            .id("call-details")
            .role(Role::Dialog)
            .aria_label("Call details")
            .w(px(300.0))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .bg(c.surface_base)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_md()
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, _, cx| {
                this.call_details.pressed_outside(press.position);
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Call details"),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_size(px(t.size.caption))
                    .text_color(c.ink_muted)
                    .children(report.lines().map(|l| div().child(l.to_owned()))),
            )
            .child(
                form::link("call-report-copy", copy_label, c.accent, &t).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(report.clone()));
                        this.call_report_copied = true;
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
    }

    /// Under "Microphone unavailable": try again, and on macOS, where to allow it.
    fn render_no_devices_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        div()
            .flex()
            .gap(Theme::space(3))
            .pt(px(2.0))
            .text_size(px(t.size.caption))
            .child(
                form::link("voice-retry", "Try again", c.accent, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.client.retry_call();
                        cx.notify();
                    },
                )),
            )
            .when(cfg!(target_os = "macos"), |d| {
                d.child(
                    form::link("voice-privacy", "Microphone settings", c.accent, &t).on_click(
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
        let client = self.client.clone();
        self.voice_job(async move { client.join_voice(channel).await }, cx);
    }

    /// Run a voice change on the client's runtime; a failure shows where the composer's
    /// errors do. The change itself arrives as [`yapp_client_core::ClientEvent::VoiceChanged`].
    pub(crate) fn voice_job(
        &mut self,
        job: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(job);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        this.composer_error = Some(errors::user_message(&e, "the server"))
                    }
                    Err(e) => this.composer_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;
    use yapp_protocol::share::ShareDto;

    use super::*;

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
            CallLine::new("In voice", "lounge", Tone::Good)
        );
        assert_eq!(
            line(true, CallState::Connecting),
            CallLine::new("Connecting…", "lounge", Tone::Quiet)
        );
        assert_eq!(
            line(true, CallState::Reconnecting),
            CallLine::new("Reconnecting…", "lounge", Tone::Warn)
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
            CallLine::new("In voice on another device", "lounge", Tone::Good)
        );
    }

    #[test]
    fn people_in_voice_are_read_out_with_mute_or_deafen() {
        let state = |mute, deaf| VoiceStateDto {
            user_id: UserId::new(),
            channel_id: ChannelId::new(),
            self_mute: mute,
            self_deaf: deaf,
            sharing: None,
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
    }
}
