//! The call details panel over the voice bar's connection bars (#169): how the call is
//! doing as key and value (quality, round trip, path, packet loss, jitter, codec, noise
//! suppression, devices), each person's delay (`call_delay.rs`), and Copy report for
//! the full report a bug needs.
//!
//! The rows are read from the call report (`ClientHandle::call_report`), so what the
//! panel shows and what gets copied can't disagree; [`rows`] picks and words them. The
//! delays are the exception: the report numbers people and the panel names them, so
//! they're read from the client, with the same figures.

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseDownEvent, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{NoiseFallback, NoiseSuppression};

use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::ghost_button;
use crate::ui::focus::reachable;
use crate::ui::property_row::{property_list, property_row};
use crate::ui::scroll_keys::{self, scrolls};

/// The report's lines the panel shows, in order, and what each is called there.
const SHOWN: [(&str, &str); 8] = [
    ("Quality", "Quality"),
    ("Round trip", "Round trip"),
    ("Path", "Path"),
    ("Packet loss", "Packet loss"),
    ("Jitter", "Jitter"),
    ("Codec", "Codec"),
    ("Microphone", "Microphone"),
    ("Speakers", "Speakers"),
];

/// What the panel leaves of the window's height: its margins, and the bar it opens from.
const AROUND: f32 = 72.0;

/// Where noise suppression goes among the rows: after the codec.
const NOISE_AFTER: &str = "Codec";

/// The panel's rows from `report` (`Label: value` lines), with `noise` (the
/// [`noise_line`]) after the codec. A line the report lacks is left out.
pub fn rows(report: &str, noise: &str) -> Vec<(&'static str, String)> {
    let value_of = |label: &str| {
        report
            .lines()
            .filter_map(|l| l.split_once(": "))
            .find(|(key, _)| *key == label)
            .map(|(_, value)| sentence_case(value))
    };
    let mut rows = Vec::with_capacity(SHOWN.len() + 1);
    for (label, shown) in SHOWN {
        if let Some(value) = value_of(label) {
            rows.push((shown, value));
        }
        if label == NOISE_AFTER {
            rows.push(("Noise", noise.to_owned()));
        }
    }
    rows
}

/// "not measured" reads as "Not measured" in a row of its own.
fn sentence_case(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Noise suppression in words: what you chose, and what runs if the call fell back and
/// why (Strong becomes Standard on a Bluetooth headset in call mode or a slow machine).
pub fn noise_line(
    chosen: NoiseSuppression,
    active: Option<NoiseSuppression>,
    fallback: Option<NoiseFallback>,
) -> String {
    let name = |n: NoiseSuppression| match n {
        NoiseSuppression::Off => "Off",
        NoiseSuppression::Standard => "Standard",
        NoiseSuppression::Strong => "Strong",
    };
    let Some(now) = active.filter(|now| *now != chosen) else {
        return name(chosen).to_owned();
    };
    let (now, chosen) = (name(now), name(chosen));
    match fallback {
        Some(NoiseFallback::TooSlow) => format!("{now} ({chosen} couldn't keep up)"),
        Some(NoiseFallback::LowRateMicrophone) => {
            format!("{now} ({chosen} needs a 48 kHz microphone)")
        }
        Some(NoiseFallback::Unavailable) => format!("{now} ({chosen} couldn't start)"),
        None => format!("{now} (you chose {chosen})"),
    }
}

impl Shell {
    /// The details panel, as property rows, with Copy report. In a low window or a big
    /// call the rows scroll under it.
    pub(crate) fn render_call_details(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let report = self.client.call_report();
        // What runs and why, read together.
        let state = self.client.noise_suppression_state();
        let noise = noise_line(
            self.client.noise_suppression(),
            state.map(|s| s.running),
            state.and_then(|s| s.fallback),
        );
        let copy_label = match self.call_report_copied {
            true => "Copied",
            false => "Copy report",
        };
        let list = rows(&report, &noise)
            .into_iter()
            .fold(property_list(&t), |list, (key, value)| {
                list.child(property_row(key, div().truncate().child(value), &t))
            });
        div()
            .id("call-details")
            .role(Role::Dialog)
            .aria_label("Call details")
            .w(px(320.0))
            .max_h(window.viewport_size().height - px(AROUND))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .bg(c.panel)
            .text_color(c.text)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, _, cx| {
                this.call_details.pressed_outside(press.position);
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Call details"),
                    )
                    .child(
                        ghost_button("call-report-copy", copy_label, &t).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(report.clone()));
                                this.call_report_copied = true;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                scrolls(div().id("call-details-rows"), &self.call_details_scroll)
                    .key_context(scroll_keys::KEY_CONTEXT)
                    .debug_selector(|| "call-details-rows".into())
                    .role(Role::Region)
                    .aria_label("The call's numbers")
                    .map(reachable)
                    .focus_visible(|st| st.bg(c.hover))
                    .rounded(px(t.radius.sm))
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.call_details_scroll)
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .child(list.flex_none())
                    .children(self.render_call_delays()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "YAPP call report
App: YAPP 0.1.0 (client-core)
System: macos aarch64
Media engine: LiveKit
Call: Connected
Quality: Good
Round trip: 42 ms
Path: relay
Jitter: 3 ms
Packet loss: 0.0%
Sending: 32 kbps
Receiving: 64 kbps
Codec: opus
People heard: 1
  Person 1: jitter 3 ms, packet loss 0.0%, 32 kbps
Microphone: system default (MacBook Pro Microphone)
Speakers: system default (MacBook Pro Speakers)
Muted: no
Deafened: no
";

    #[test]
    fn the_panel_shows_how_the_call_is_doing_then_the_devices() {
        let rows = rows(REPORT, "Strong");
        let keys: Vec<_> = rows.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            keys,
            [
                "Quality",
                "Round trip",
                "Path",
                "Packet loss",
                "Jitter",
                "Codec",
                "Noise",
                "Microphone",
                "Speakers"
            ]
        );
        assert_eq!(rows[0].1, "Good");
        assert_eq!(rows[2].1, "Relay");
        assert_eq!(rows[5].1, "Opus");
        assert_eq!(rows[6].1, "Strong");
        assert_eq!(rows[7].1, "System default (MacBook Pro Microphone)");
    }

    #[test]
    fn a_line_the_report_lacks_is_left_out_and_values_read_as_words() {
        let report = "Quality: not measured\nCodec: not measured\n";
        assert_eq!(
            rows(report, "Off"),
            [
                ("Quality", "Not measured".to_owned()),
                ("Codec", "Not measured".to_owned()),
                ("Noise", "Off".to_owned()),
            ]
        );
    }

    #[test]
    fn a_person_line_is_not_taken_for_a_device() {
        let rows = rows("  Person 1: jitter 3 ms\nMicrophone: USB mic\n", "Off");
        assert_eq!(rows.last(), Some(&("Microphone", "USB mic".to_owned())));
    }

    #[test]
    fn noise_suppression_says_when_the_call_fell_back() {
        use NoiseSuppression::*;
        assert_eq!(noise_line(Strong, None, None), "Strong");
        assert_eq!(noise_line(Strong, Some(Strong), None), "Strong");
        assert_eq!(
            noise_line(Strong, Some(Standard), None),
            "Standard (you chose Strong)"
        );
        assert_eq!(
            noise_line(Strong, Some(Standard), Some(NoiseFallback::TooSlow)),
            "Standard (Strong couldn't keep up)"
        );
        assert_eq!(
            noise_line(
                Strong,
                Some(Standard),
                Some(NoiseFallback::LowRateMicrophone)
            ),
            "Standard (Strong needs a 48 kHz microphone)"
        );
        assert_eq!(
            noise_line(Strong, Some(Standard), Some(NoiseFallback::Unavailable)),
            "Standard (Strong couldn't start)"
        );
        assert_eq!(noise_line(Off, Some(Off), None), "Off");
    }
}
