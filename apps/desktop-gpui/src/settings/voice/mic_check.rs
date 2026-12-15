//! "Check my mic" and the input meter, under the microphone dropdown: the meter
//! ([`MicMeter`]), the button, and what to say about them. It holds the microphone open
//! (through [`MicTest`]) for as long as it lives.
//!
//! It looks at the microphone about 30 times a second, but redraws only when what it
//! shows changes: the meter by a visible step, the button and notes when their words do.

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::CallState;

use super::meter::{METER_HEIGHT, MicMeter};
use super::sensitivity::Sensitivity;
use crate::form;
use crate::mic_test::level::{self, FLOOR_DB};
use crate::mic_test::{CHECK_LENGTH, MicTest, Status};
use crate::theme::Theme;

/// How often the microphone's level is looked at.
const FRAME: Duration = Duration::from_millis(33);

/// Everything the button and notes show: redrawn only when it changes.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    label: String,
    can_check: bool,
    in_call: bool,
    note: Option<String>,
    manual: bool,
}

pub(in crate::settings) struct MicCheck {
    theme: Theme,
    client: ClientHandle,
    test: MicTest,
    meter: Entity<MicMeter>,
    sensitivity: Entity<Sensitivity>,
    /// The level the meter is falling from, in dBFS, and when it was last looked at.
    level_db: f32,
    looked_at: Instant,
    opened_at: Instant,
    shown: Shown,
    _frames: Task<()>,
    _observe: Subscription,
}

impl MicCheck {
    /// Opens the microphone `input` (by name; `None`: the system default), to play
    /// checks on `output`. It stays open until this is dropped.
    pub(in crate::settings) fn new(
        input: Option<String>,
        output: Option<String>,
        client: ClientHandle,
        sensitivity: Entity<Sensitivity>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let frames = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                if this.update(cx, |m, cx| m.frame(cx)).is_err() {
                    return;
                }
            }
        });
        let observe = cx.observe(&sensitivity, |this, _, cx| this.refresh(cx));
        let meter = cx.new(|cx| MicMeter::new(sensitivity.clone(), theme, cx));
        let now = Instant::now();
        let mut check = MicCheck {
            theme,
            client,
            test: MicTest::start(input, output),
            meter,
            sensitivity,
            level_db: FLOOR_DB,
            looked_at: now,
            opened_at: now,
            shown: Shown {
                label: String::new(),
                can_check: false,
                in_call: false,
                note: None,
                manual: false,
            },
            _frames: frames,
            _observe: observe,
        };
        check.shown = check.to_show(cx);
        check
    }

    fn frame(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let heard = self.test.take_peak_db();
        self.level_db = level::falling(self.level_db, heard, now - self.looked_at);
        self.looked_at = now;
        let db = self.level_db;
        self.meter.update(cx, |m, cx| m.show(db, cx));
        let in_call = self.client.call_state() != CallState::Idle;
        if cancel_for_call(&self.test.status(), in_call) {
            self.test.cancel();
        }
        self.refresh(cx);
    }

    /// Redraw the button and notes if what they say changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let shown = self.to_show(cx);
        if shown != self.shown {
            self.shown = shown;
            cx.notify();
        }
    }

    fn to_show(&self, cx: &Context<Self>) -> Shown {
        let status = self.test.status();
        let in_call = self.client.call_state() != CallState::Idle;
        Shown {
            label: check_label(&status),
            can_check: !in_call && matches!(status, Status::Listening | Status::CheckFailed(_)),
            in_call,
            note: meter_note(
                &status,
                self.test.heard_anything(),
                self.opened_at.elapsed(),
                self.test.is_as_asked(),
            ),
            manual: !self.sensitivity.read(cx).value().automatic,
        }
    }
}

impl Render for MicCheck {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let shown = &self.shown;
        let caption = |text: SharedString| {
            div()
                .text_size(px(t.size.caption))
                .text_color(c.ink_muted)
                .child(text)
        };
        let mut meter_style = StyleRefinement::default();
        meter_style = meter_style.w_full().h(METER_HEIGHT);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(self.meter.clone().cached(meter_style))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(
                        form::secondary_button("mic-check", shown.label.clone(), &t)
                            .flex_none()
                            .py(px(5.0))
                            .when(!shown.can_check, |b| b.opacity(0.6).cursor_default())
                            .when(shown.can_check, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.test.check();
                                    this.refresh(cx);
                                }))
                            }),
                    )
                    .child(caption(
                        if shown.in_call {
                            IN_CALL_NOTE
                        } else {
                            RAW_NOTE
                        }
                        .into(),
                    )),
            )
            .children(shown.note.clone().map(|n| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.warning)
                    .child(n)
            }))
            .when(shown.manual, |d| {
                d.child(caption(
                    "The line is your input sensitivity: below it, others would hear silence \
                     (calls don't apply it yet)."
                        .into(),
                ))
            })
    }
}

/// How long the microphone may give pure silence before the page suspects the system
/// keeps it from us.
const SILENT_FOR: Duration = Duration::from_secs(3);

/// What the check button says.
pub(super) fn check_label(status: &Status) -> String {
    match status {
        Status::Recording(done) => {
            let left = CHECK_LENGTH.as_secs_f32() * (1.0 - done.clamp(0.0, 1.0));
            format!("Speak now… {} s", left.ceil().max(1.0))
        }
        Status::Playing(_) => "Playing it back…".into(),
        _ => "Check my mic".into(),
    }
}

/// What to say under the meter, if anything: a problem, or why it shows nothing.
pub(super) fn meter_note(
    status: &Status,
    heard_anything: bool,
    listening_for: Duration,
    as_asked: bool,
) -> Option<String> {
    match status {
        Status::Failed(why) => Some(format!("Couldn't open the microphone: {why}.")),
        Status::CheckFailed(why) => Some(format!("Couldn't play it back: {why}.")),
        _ if !heard_anything && listening_for >= SILENT_FOR => Some(
            "Hearing nothing. Check that YAPP may use the microphone in your system's \
             privacy settings, and that it isn't muted."
                .into(),
        ),
        _ if !as_asked => Some(
            "Testing your system default microphone: the one you picked wasn't found under \
             its name."
                .into(),
        ),
        _ => None,
    }
}

/// Whether a check must stop because a call is on: its playback would go into it.
pub(super) fn cancel_for_call(status: &Status, in_call: bool) -> bool {
    in_call && matches!(status, Status::Recording(_) | Status::Playing(_))
}

/// What the check plays back, said plainly.
pub(super) const RAW_NOTE: &str = "You'll hear your raw microphone; calls add noise suppression.";

/// Why the check is off in a call.
pub(super) const IN_CALL_NOTE: &str =
    "Leave your call to check your mic: the playback would go into the call.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_counts_down_the_recording_then_plays() {
        assert_eq!(check_label(&Status::Listening), "Check my mic");
        assert_eq!(check_label(&Status::Starting), "Check my mic");
        assert_eq!(check_label(&Status::Recording(0.0)), "Speak now… 5 s");
        assert_eq!(check_label(&Status::Recording(0.5)), "Speak now… 3 s");
        assert_eq!(check_label(&Status::Recording(0.99)), "Speak now… 1 s");
        assert_eq!(check_label(&Status::Playing(0.2)), "Playing it back…");
    }

    #[test]
    fn the_test_says_what_you_hear_honestly() {
        assert_eq!(
            RAW_NOTE,
            "You'll hear your raw microphone; calls add noise suppression."
        );
        assert_eq!(
            IN_CALL_NOTE,
            "Leave your call to check your mic: the playback would go into the call."
        );
    }

    #[test]
    fn a_silent_microphone_points_at_the_permission_after_a_moment() {
        let note =
            |heard, secs| meter_note(&Status::Listening, heard, Duration::from_secs(secs), true);
        assert_eq!(note(false, 1), None, "give it a moment");
        assert_eq!(
            note(false, 3).as_deref(),
            Some(
                "Hearing nothing. Check that YAPP may use the microphone in your \
                 system's privacy settings, and that it isn't muted."
            )
        );
        assert_eq!(note(true, 30), None);
    }

    #[test]
    fn a_call_starting_stops_a_running_check() {
        assert!(cancel_for_call(&Status::Recording(0.4), true));
        assert!(cancel_for_call(&Status::Playing(0.1), true));
        assert!(
            !cancel_for_call(&Status::Listening, true),
            "nothing to stop"
        );
        assert!(!cancel_for_call(&Status::Recording(0.4), false), "no call");
    }

    #[test]
    fn problems_are_named() {
        assert_eq!(
            meter_note(
                &Status::Failed("no permission".into()),
                false,
                Duration::ZERO,
                true
            )
            .as_deref(),
            Some("Couldn't open the microphone: no permission.")
        );
        assert_eq!(
            meter_note(
                &Status::CheckFailed("device busy".into()),
                true,
                Duration::ZERO,
                true
            )
            .as_deref(),
            Some("Couldn't play it back: device busy.")
        );
        assert_eq!(
            meter_note(&Status::Listening, true, Duration::ZERO, false).as_deref(),
            Some(
                "Testing your system default microphone: the one you picked wasn't found \
                 under its name."
            )
        );
    }
}
