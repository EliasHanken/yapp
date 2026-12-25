//! How a voice message looks in the composer: the bar that takes the text box's place
//! while you record, and then the recording itself above the text box, whose text is its
//! caption.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::CallQuiet;
use yapp_protocol::voice_messages::{LONGEST, Waveform};

use super::listening::bars_played;
use super::{LEVELS, NOTHING_HEARD, NOTHING_HEARD_AFTER, Stage};
use crate::command_chip::key_hint;
use crate::composer::{ComposeTarget, frame};
use crate::icons::Icon;
use crate::mic_test::level;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::primary_button;
use crate::ui::fitting::fitting;
use crate::ui::icon_button::{IconButton, danger_icon_button};
use crate::ui::look::Look;

pub(super) const BAR_HEIGHT: f32 = 24.0;
pub(super) const CALL_CANT_HEAR: &str = "The call can't hear you while you listen.";
/// The line while it records, between its frame's hairlines.
const RECORDING_LINE: f32 = 44.0;
/// The narrowest the meter gets: enough to see that you're heard.
const METER: f32 = 36.0;
/// From here on it says how much time is left.
const ENDING_SOON: Duration = Duration::from_secs(30);

/// `length` as `m:ss`.
pub(crate) fn clock(length: Duration) -> String {
    let seconds = length.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How long a recording is, as `m:ss`: whatever can be sent is a second at least.
pub(crate) fn total(length: Duration) -> String {
    clock(length.max(Duration::from_secs(1)))
}

/// `length` in words, for a screen reader.
pub(crate) fn in_words(length: Duration) -> String {
    let count = |n: u64, one: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    };
    let seconds = length.as_secs().max(1);
    match (seconds / 60, seconds % 60) {
        (0, s) => count(s, "second"),
        (m, 0) => count(m, "minute"),
        (m, s) => format!("{} {}", count(m, "minute"), count(s, "second")),
    }
}

/// Bars side by side, each from 0 to 1 high, in its colour.
fn bars(levels: impl Iterator<Item = (f32, Hsla)>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .h(px(BAR_HEIGHT))
        .overflow_hidden()
        .children(levels.map(|(level, colour)| bar(level, colour)))
}

pub(super) fn bar(level: f32, colour: Hsla) -> gpui::Div {
    div()
        .flex_none()
        .w(px(2.0))
        .h(px((level * BAR_HEIGHT).max(2.0)))
        .rounded(px(1.0))
        .bg(colour)
}

/// Beside a waveform: how far in it is while it plays or was stopped, else how long it is.
pub(super) fn place_or_total(position: Option<Duration>, length: Duration) -> String {
    position.map_or_else(|| total(length), clock)
}

pub(super) fn time(says: String, t: &Theme) -> gpui::Div {
    let selector = format!("time {says}");
    div()
        .debug_selector(|| selector)
        .flex_none()
        .w(px(34.0))
        .text_size(px(t.size.body))
        .font_weight(FontWeight::MEDIUM)
        .child(says)
}

impl Shell {
    /// The microphone button beside Send, where a recording can start: hold it and talk,
    /// or press it.
    pub(crate) fn render_record_button(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.may_record_in(target) || self.voice_message_ready(self.timeline_of(target)?) {
            return None;
        }
        Some(
            IconButton::new(
                "composer-voice",
                Icon::Mic,
                "Voice message: hold and talk, or press",
            )
            .shortcut(crate::keys::RECORD.shown())
            .build(&self.theme)
            .debug_selector(|| "composer-voice".into())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.record_voice_message(target, Some(Instant::now()), window, cx)
                }),
            )
            // The mouse started it on the way down.
            .on_click(
                cx.listener(move |this, click: &gpui::ClickEvent, window, cx| {
                    if click.is_keyboard() {
                        this.record_voice_message(target, None, window, cx)
                    }
                }),
            )
            .into_any_element(),
        )
    }

    /// The bar in place of `target`'s text box while it records.
    pub(crate) fn render_recording_bar(
        &self,
        target: ComposeTarget,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let timeline = self.timeline_of(target)?;
        let label = match self.voice_messages.stage_in(timeline)? {
            Stage::Asking(_) => "Waiting for the microphone",
            Stage::Recording(_) => "Recording a voice message",
            _ => return None,
        };
        let stop = &self.voice_messages.main_button;
        let line = cx.processor(move |this, with_hint, _, cx| {
            (this.recording_line(target, with_hint, cx)).unwrap_or_else(|| div().into_any_element())
        });
        Some(
            frame(&self.theme, stop.is_focused(window))
                .id("voice-recording")
                .role(Role::Group)
                .aria_label(label)
                .child(fitting(&[true, false], RECORDING_LINE, line))
                .into_any_element(),
        )
    }

    /// What's in that bar; with what Esc does if there's room to say so.
    fn recording_line(
        &self,
        target: ComposeTarget,
        with_hint: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let timeline = self.timeline_of(target)?;
        let t = self.theme;
        let c = t.colors;
        let (goes_on, shows) = match self.voice_messages.stage_in(timeline)? {
            Stage::Asking(asking) => (
                !asking.is_over,
                vec![
                    // The hint goes before any of this is cut off.
                    div()
                        .flex_grow(1.0)
                        .min_w_0()
                        .truncate()
                        .text_color(c.muted)
                        .child("Waiting for your answer…"),
                ],
            ),
            Stage::Recording(under_way) => {
                let length = under_way.recording.length();
                let quiet = LEVELS - under_way.levels.len();
                // Even in decibels, as the meter in Settings is.
                let levels = std::iter::repeat_n(0.0, quiet).chain(
                    (under_way.levels.iter()).map(|level| level::fraction(level::db(*level))),
                );
                (
                    under_way.ending.is_none(),
                    vec![
                        div().flex_none().size(px(8.0)).rounded_full().bg(c.danger),
                        time(clock(length), &t),
                        bars(levels.map(|level| (level, c.text)))
                            .debug_selector(|| "voice-meter".into())
                            .flex_grow(1.0)
                            .w(px(METER))
                            .justify_end(),
                    ],
                )
            }
            _ => return None,
        };
        let stop = &self.voice_messages.main_button;
        Some(
            div()
                .w_full()
                .h(px(RECORDING_LINE))
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .pl(px(14.0))
                .pr(px(8.0))
                .children(shows)
                .when(with_hint, |d| {
                    d.child(key_hint(crate::keys::CLOSE.shown(), "stop", &t).flex_none())
                })
                .child(
                    danger_icon_button("voice-delete", Icon::Delete, "Delete the recording", &t)
                        .debug_selector(|| "voice-delete".into())
                        .on_click(
                            cx.listener(|this, _, window, cx| {
                                this.delete_voice_message(window, cx)
                            }),
                        ),
                )
                .child(
                    primary_button("voice-stop", "Stop", goes_on, &t)
                        .debug_selector(|| "voice-stop".into())
                        .track_focus(stop)
                        .on_click(cx.listener(|this, _, _, cx| this.stop_voice_message(cx))),
                )
                .into_any_element(),
        )
    }

    /// The recording in `target`'s composer, above its caption: listen to it or delete
    /// it; Send sends it.
    pub(crate) fn render_voice_message_draft(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let timeline = self.timeline_of(target)?;
        let Stage::Ready { recorded, silent } = self.voice_messages.stage_in(timeline)? else {
            return None;
        };
        let t = self.theme;
        let c = t.colors;
        let position = self.voice_messages.listener.draft_at();
        let played = position.map_or(0, |at| bars_played(at, recorded.length));
        let levels = recorded.waveform.levels().iter().enumerate();
        let levels = levels.map(|(i, level)| {
            let height = f32::from(*level) / f32::from(Waveform::LOUDEST);
            (height, if i < played { c.accent } else { c.soft })
        });
        let (glyph, label) = match position {
            Some(_) => (Icon::Stop, "Stop playing"),
            None => (Icon::Play, "Play"),
        };
        Some(
            div()
                .id("voice-draft")
                .role(Role::Group)
                .aria_label(format!(
                    "Voice message, {}, not sent",
                    in_words(recorded.length)
                ))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .mx(Theme::space(3))
                .mt(px(10.0))
                .px(Theme::space(2))
                .py(px(4.0))
                .rounded(px(t.radius.md))
                .bg(c.hover)
                .child(
                    IconButton::new("voice-play", glyph, label)
                        .build(&t)
                        .track_focus(&self.voice_messages.main_button)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.play_voice_message(window, cx)),
                        ),
                )
                .child(time(place_or_total(position, recorded.length), &t))
                .child(bars(levels).flex_1().min_w_0())
                .when(*silent, |d| {
                    d.child(
                        IconButton::new("voice-silent", Icon::BellOff, "Send silently")
                            .look(Look::Open)
                            .build(&t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.send_voice_message_silently(false, cx)
                            })),
                    )
                })
                .child(
                    danger_icon_button(
                        "voice-delete",
                        Icon::Delete,
                        "Delete the voice message",
                        &t,
                    )
                    .debug_selector(|| "voice-delete".into())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.delete_voice_message(window, cx)),
                    ),
                )
                .into_any_element(),
        )
    }

    /// The line under `target`'s composer about its voice message, if there's something
    /// to say. Read out as it changes.
    pub(crate) fn render_voice_message_status(&self, target: ComposeTarget) -> Option<AnyElement> {
        let says = match self.voice_messages.stage_in(self.timeline_of(target)?)? {
            Stage::Asking(_) => Says {
                calm: Some("Allow the microphone to record."),
                ..Says::default()
            },
            Stage::Recording(under_way) => {
                let recording = &under_way.recording;
                recording_says(recording.length(), recording.heard_anything())
            }
            Stage::Ready { .. } => Says::default(),
            Stage::Going(going) => Says {
                calm: going
                    .is_uploading()
                    .then_some("Sending your voice message…"),
                ..Says::default()
            },
        };
        let call = self.call_quiet_for(target).map(|quiet| match quiet {
            CallQuiet::Everything => "The call can't hear you, and is silent, while you record.",
            CallQuiet::Microphone => CALL_CANT_HEAR,
        });
        let read_out = [says.warning_aloud, call, says.calm];
        let read_out: Vec<&str> = read_out.into_iter().flatten().collect();
        if read_out.is_empty() {
            return None;
        }
        let c = self.theme.colors;
        // Each wraps inside the column, however narrow that is.
        let line = |selector: &'static str| div().min_w_0().debug_selector(move || selector.into());
        let warning = says.warning.map(|warning| {
            line("voice-warning")
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.warning)
                .child(warning)
        });
        Some(
            div()
                .id("voice-status")
                .role(Role::Status)
                .aria_label(read_out.join(" "))
                .debug_selector(|| "voice-status".into())
                .flex()
                .flex_wrap()
                .gap_x(Theme::space(1))
                .text_color(c.muted)
                .children(warning)
                .children(call.map(|call| line("voice-call").child(call)))
                .children(says.calm.map(|calm| line("voice-calm").child(calm)))
                .into_any_element(),
        )
    }
}

/// What's said under the bar, besides what a call hears.
#[derive(Debug, Default, PartialEq, Eq)]
struct Says {
    warning: Option<String>,
    /// The warning for a screen reader, which reads it again each time it changes: a
    /// clock would never let it finish.
    warning_aloud: Option<&'static str>,
    calm: Option<&'static str>,
}

/// What to say while recording, `length` in: what's wrong, else what's about to happen,
/// else what happens with your voice.
fn recording_says(length: Duration, heard: bool) -> Says {
    if !heard && length >= NOTHING_HEARD_AFTER {
        return Says {
            warning: Some(NOTHING_HEARD.into()),
            warning_aloud: Some(NOTHING_HEARD),
            calm: None,
        };
    }
    let left = LONGEST.saturating_sub(length);
    if left <= ENDING_SOON {
        return Says {
            warning: Some(format!("{} left.", clock(left))),
            warning_aloud: Some(match left.as_secs() {
                0..10 => "Less than 10 seconds left.",
                _ => "Less than 30 seconds left.",
            }),
            calm: None,
        };
    }
    Says {
        calm: Some("Nothing is sent until you press Send."),
        ..Says::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_reads_well_on_screen_and_aloud() {
        let s = Duration::from_secs;
        assert_eq!(clock(s(7)), "0:07");
        assert_eq!(clock(s(300)), "5:00");
        assert_eq!(total(Duration::from_millis(500)), "0:01");
        assert_eq!(total(s(300)), "5:00");
        assert_eq!(in_words(Duration::from_millis(300)), "1 second");
        assert_eq!(in_words(s(24)), "24 seconds");
        assert_eq!(in_words(s(60)), "1 minute");
        assert_eq!(in_words(s(121)), "2 minutes 1 second");
    }

    #[test]
    fn it_says_when_time_runs_out_and_reads_it_out_twice_not_every_second() {
        let says = |left: u64| recording_says(LONGEST - Duration::from_secs(left), true);
        assert_eq!(says(31).warning, None);
        assert_eq!(says(30).warning.as_deref(), Some("0:30 left."));
        assert_eq!(says(4).warning.as_deref(), Some("0:04 left."));
        let mut aloud: Vec<_> = (0..=30)
            .rev()
            .filter_map(|s| says(s).warning_aloud)
            .collect();
        aloud.dedup();
        assert_eq!(
            aloud,
            ["Less than 30 seconds left.", "Less than 10 seconds left."]
        );
    }
}
