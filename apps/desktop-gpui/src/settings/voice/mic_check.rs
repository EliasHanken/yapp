//! The input meter and "Check my mic", under the microphone dropdown. Its own view, so
//! the meter's redraws (about 30 a second while the page is open) don't redraw the
//! rest of the settings.
//!
//! With a manual input sensitivity, the meter is also its slider: the line on it is the
//! threshold, dragged with the pointer or moved with the arrow keys.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, DragMoveEvent, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px, relative,
};
use yapp_client_core::call::CallState;
use yapp_client_core::{ClientHandle, InputSensitivity, THRESHOLD_MAX_DB, THRESHOLD_MIN_DB};

use crate::form;
use crate::mic_test::level::{self, FLOOR_DB};
use crate::mic_test::{CHECK_LENGTH, MicTest, Status};
use crate::theme::Theme;

/// How often the meter is redrawn.
const FRAME: Duration = Duration::from_millis(33);

/// A threshold dragged or keyed is saved once it has stayed put this long.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// What's being dragged: the threshold line.
struct ThresholdDrag;

/// Nothing follows the pointer while dragging the threshold: the line itself moves.
struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(in crate::settings) struct MicCheck {
    theme: Theme,
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    test: MicTest,
    /// What the meter shows, in dBFS, and when it was last drawn.
    shown_db: f32,
    drawn_at: Instant,
    opened_at: Instant,
    sensitivity: InputSensitivity,
    slider_focus: FocusHandle,
    _frames: Task<()>,
    _save: Option<Task<()>>,
}

impl MicCheck {
    /// Opens the microphone `input` (by name; `None`: the system default), to play
    /// checks on `output`. It stays open until this is dropped.
    pub(in crate::settings) fn new(
        input: Option<String>,
        output: Option<String>,
        client: ClientHandle,
        rt: tokio::runtime::Handle,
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
        let now = Instant::now();
        MicCheck {
            theme,
            sensitivity: client.input_sensitivity(),
            client,
            rt,
            test: MicTest::start(input, output),
            shown_db: FLOOR_DB,
            drawn_at: now,
            opened_at: now,
            slider_focus: cx.focus_handle().tab_stop(true),
            _frames: frames,
            _save: None,
        }
    }

    /// The sensitivity changed elsewhere on the page (automatic or manual).
    pub(in crate::settings) fn set_sensitivity(
        &mut self,
        sensitivity: InputSensitivity,
        cx: &mut Context<Self>,
    ) {
        self.sensitivity = sensitivity;
        cx.notify();
    }

    fn frame(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let heard = self.test.take_peak_db();
        self.shown_db = level::falling(self.shown_db, heard, now - self.drawn_at);
        self.drawn_at = now;
        cx.notify();
    }

    /// Move the threshold to `db`, and save it once it stays there.
    fn set_threshold(&mut self, db: i8, cx: &mut Context<Self>) {
        if db == self.sensitivity.threshold_db {
            return;
        }
        self.sensitivity = self.sensitivity.with_threshold(db);
        let (client, sensitivity) = (self.client.clone(), self.sensitivity);
        let rt = self.rt.clone();
        self._save = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let saved = rt
                .spawn(async move { client.set_input_sensitivity(sensitivity).await })
                .await;
            if let Ok(Err(e)) = saved {
                log::warn!("couldn't save the input sensitivity: {e}");
            }
        }));
        cx.notify();
    }

    fn in_call(&self) -> bool {
        self.client.call_state() != CallState::Idle
    }

    fn render_meter(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let manual = !self.sensitivity.automatic;
        let threshold = self.sensitivity.threshold_db;
        let level = level::fraction(self.shown_db);
        let mark = level::fraction(f32::from(threshold));
        let loud_enough = !manual || self.shown_db >= f32::from(threshold);
        let bar = div()
            .relative()
            .w_full()
            .h(px(8.0))
            .rounded_full()
            .bg(c.line)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(relative(level))
                    .rounded_full()
                    .bg(if loud_enough { c.accent } else { c.ink_muted }),
            );
        // A band taller than the bar, so the line is easy to catch.
        let meter = div()
            .id("mic-meter")
            .relative()
            .w_full()
            .h(px(20.0))
            .flex()
            .items_center()
            .child(bar);
        if !manual {
            return meter
                .role(Role::Meter)
                .aria_label("Input level")
                .into_any_element();
        }
        meter
            .role(Role::Slider)
            .aria_label("Input sensitivity")
            .aria_value(SharedString::from(format!("{threshold} dB")))
            .aria_numeric_value(f64::from(threshold))
            .aria_min_numeric_value(f64::from(THRESHOLD_MIN_DB))
            .aria_max_numeric_value(f64::from(THRESHOLD_MAX_DB))
            .track_focus(&self.slider_focus)
            .cursor_pointer()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let to = keyed_threshold(this.sensitivity.threshold_db, &ev.keystroke.key);
                if let Some(db) = to {
                    cx.stop_propagation();
                    this.set_threshold(db, cx);
                }
            }))
            .on_drag(ThresholdDrag, |_, _, _, cx: &mut App| cx.new(|_| NoPreview))
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<ThresholdDrag>, _, cx| {
                    let width = f32::from(e.bounds.size.width).max(1.0);
                    let x = f32::from(e.event.position.x - e.bounds.left());
                    this.set_threshold(level::threshold_at(x / width), cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(mark))
                    .ml(px(-1.0))
                    .w(px(2.0))
                    .h_full()
                    .rounded_full()
                    .bg(if self.slider_focus.is_focused(window) {
                        c.focus_ring
                    } else {
                        c.ink
                    }),
            )
            .into_any_element()
    }
}

impl Render for MicCheck {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let status = self.test.status();
        let busy = matches!(status, Status::Recording(_) | Status::Playing(_));
        let in_call = self.in_call();
        let can_check =
            !busy && !in_call && matches!(status, Status::Listening | Status::CheckFailed(_));
        let note = meter_note(
            &status,
            self.test.heard_anything(),
            self.opened_at.elapsed(),
            self.test.is_as_asked(),
        );
        let caption = |text: SharedString| {
            div()
                .text_size(px(t.size.caption))
                .text_color(c.ink_muted)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(self.render_meter(window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    .child(
                        form::secondary_button("mic-check", check_label(&status), &t)
                            .flex_none()
                            .py(px(5.0))
                            .when(!can_check, |b| b.opacity(0.6).cursor_default())
                            .when(can_check, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.test.check();
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(caption(
                        if in_call { IN_CALL_NOTE } else { RAW_NOTE }.into(),
                    )),
            )
            .children(note.map(|n| {
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.warning)
                    .child(n)
            }))
            .when(!self.sensitivity.automatic, |d| {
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
        _ if !as_asked => {
            Some("Testing the system default: your microphone wasn't found for the test.".into())
        }
        _ => None,
    }
}

/// The threshold after pressing `key` on the slider at `db`; `None` for other keys.
pub(super) fn keyed_threshold(db: i8, key: &str) -> Option<i8> {
    let to = match key {
        "right" | "up" => db.saturating_add(1),
        "left" | "down" => db.saturating_sub(1),
        "pageup" => db.saturating_add(6),
        "pagedown" => db.saturating_sub(6),
        "home" => THRESHOLD_MIN_DB,
        "end" => THRESHOLD_MAX_DB,
        _ => return None,
    };
    Some(to.clamp(THRESHOLD_MIN_DB, THRESHOLD_MAX_DB))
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
    fn the_arrows_move_the_threshold_by_a_decibel_and_pages_by_six() {
        use yapp_client_core::{THRESHOLD_MAX_DB, THRESHOLD_MIN_DB};
        assert_eq!(keyed_threshold(-40, "right"), Some(-39));
        assert_eq!(keyed_threshold(-40, "up"), Some(-39));
        assert_eq!(keyed_threshold(-40, "left"), Some(-41));
        assert_eq!(keyed_threshold(-40, "down"), Some(-41));
        assert_eq!(keyed_threshold(-40, "pageup"), Some(-34));
        assert_eq!(keyed_threshold(-40, "pagedown"), Some(-46));
        assert_eq!(keyed_threshold(-40, "home"), Some(THRESHOLD_MIN_DB));
        assert_eq!(keyed_threshold(-40, "end"), Some(THRESHOLD_MAX_DB));
        assert_eq!(
            keyed_threshold(-1, "pageup"),
            Some(THRESHOLD_MAX_DB),
            "within range"
        );
        assert_eq!(
            keyed_threshold(THRESHOLD_MIN_DB, "left"),
            Some(THRESHOLD_MIN_DB)
        );
        assert_eq!(keyed_threshold(-40, "a"), None);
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
            Some("Testing the system default: your microphone wasn't found for the test.")
        );
    }
}
