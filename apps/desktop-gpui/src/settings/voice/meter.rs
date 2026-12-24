//! The input meter: how loud others would hear you now (after the call's noise
//! suppression), with what the microphone itself hears faintly behind it; and with a
//! manual input sensitivity, its slider too: the line on it is the threshold, dragged with the
//! pointer or moved with the arrow keys.
//!
//! Its own view, drawn cached ([`METER_HEIGHT`] is its fixed height), and redrawn only
//! when the level moves by a step you'd see. GPUI still redraws the views around it
//! when it changes; they read nothing costly as they draw.

use gpui::{
    App, AppContext as _, Context, DragMoveEvent, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use yapp_client_core::{THRESHOLD_MAX_DB, THRESHOLD_MIN_DB};

use super::sensitivity::Sensitivity;
use crate::mic_test::Levels;
use crate::mic_test::level::{self, FLOOR_DB};
use crate::theme::Theme;
use crate::ui::slides::{Slide, slides};

/// The meter's height: a band taller than its bar, so the line is easy to catch.
pub(super) const METER_HEIGHT: Pixels = px(20.0);

/// How faint the microphone's own level is, behind what others would hear.
const RAW_OPACITY: f32 = 0.3;

/// What's being dragged: the threshold line.
struct ThresholdDrag;

/// Nothing follows the pointer while dragging the threshold: the line itself moves.
struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) struct MicMeter {
    theme: Theme,
    /// The levels drawn.
    shown: Levels,
    sensitivity: Entity<Sensitivity>,
    focus: FocusHandle,
    _observe: Subscription,
}

impl MicMeter {
    pub(super) fn new(
        sensitivity: Entity<Sensitivity>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&sensitivity, |_, _, cx| cx.notify());
        MicMeter {
            theme,
            shown: Levels {
                heard: FLOOR_DB,
                raw: FLOOR_DB,
            },
            sensitivity,
            focus: cx.focus_handle().tab_stop(true),
            _observe: observe,
        }
    }

    /// Show `levels`; redrawn only if that looks different.
    pub(super) fn show(&mut self, levels: Levels, cx: &mut Context<Self>) {
        let shown = self.shown;
        if level::visibly_changed(shown.heard, levels.heard)
            || level::visibly_changed(shown.raw, levels.raw)
        {
            self.shown = levels;
            cx.notify();
        }
    }

    fn set_threshold(&mut self, db: i8, cx: &mut Context<Self>) {
        self.sensitivity.update(cx, |s, cx| s.set_threshold(db, cx));
    }
}

impl Render for MicMeter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let sensitivity = self.sensitivity.read(cx).value();
        let manual = !sensitivity.automatic;
        let threshold = sensitivity.threshold_db;
        let loud_enough = !manual || self.shown.heard >= f32::from(threshold);
        let color = if loud_enough { c.accent } else { c.muted };
        let fill = |db: f32, color| {
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(relative(level::fraction(db)))
                .rounded_full()
                .bg(color)
        };
        let bar = div()
            .relative()
            .w_full()
            .h(px(8.0))
            .rounded_full()
            .bg(c.line)
            .child(fill(self.shown.raw, color.opacity(RAW_OPACITY)))
            .child(fill(self.shown.heard, color));
        let meter = div()
            .id("mic-meter")
            .relative()
            .w_full()
            .h(METER_HEIGHT)
            .flex()
            .items_center()
            .child(bar);
        if !manual {
            return meter
                .role(Role::Meter)
                .aria_label("Input level")
                .into_any_element();
        }
        let line = if self.focus.is_focused(window) {
            c.focus_ring
        } else {
            c.text
        };
        let go = |this: &mut Self, to, _: &mut Window, cx: &mut Context<Self>| {
            let db = this.sensitivity.read(cx).value().threshold_db;
            this.set_threshold(asked_threshold(db, to), cx);
        };
        slides(meter, go, cx)
            .role(Role::Slider)
            .aria_label("Input sensitivity")
            .aria_value(SharedString::from(format!("{threshold} dB")))
            .aria_numeric_value(f64::from(threshold))
            .aria_numeric_value_step(1.0)
            .aria_min_numeric_value(f64::from(THRESHOLD_MIN_DB))
            .aria_max_numeric_value(f64::from(THRESHOLD_MAX_DB))
            .track_focus(&self.focus)
            .cursor_pointer()
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                if let Some(db) = keyed_threshold(threshold, &ev.keystroke.key) {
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
                    .left(relative(level::fraction(f32::from(threshold))))
                    .ml(px(-1.0))
                    .w(px(2.0))
                    .h_full()
                    .rounded_full()
                    .bg(line),
            )
            .into_any_element()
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

/// The threshold when a screen reader moves the slider at `db`: the arrows' steps, or a
/// number of its own.
fn asked_threshold(db: i8, to: Slide) -> i8 {
    let to = match to {
        Slide::More => f64::from(db) + 1.0,
        Slide::Less => f64::from(db) - 1.0,
        Slide::To(number) => number.round(),
    };
    // Within an `i8` once it's within the ends.
    to.clamp(f64::from(THRESHOLD_MIN_DB), f64::from(THRESHOLD_MAX_DB)) as i8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_reader_moves_the_threshold_as_the_arrows_do_or_to_a_number() {
        assert_eq!(asked_threshold(-40, Slide::More), -39);
        assert_eq!(asked_threshold(-40, Slide::Less), -41);
        assert_eq!(asked_threshold(-40, Slide::To(-32.4)), -32);
        assert_eq!(asked_threshold(-40, Slide::To(-1e9)), THRESHOLD_MIN_DB);
        assert_eq!(
            asked_threshold(THRESHOLD_MAX_DB, Slide::More),
            THRESHOLD_MAX_DB
        );
    }

    #[test]
    fn the_arrows_move_the_threshold_by_a_decibel_and_pages_by_six() {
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
}
