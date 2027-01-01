//! The call details panel over the voice bar's connection bars (#169): how the call is
//! doing as key and value (quality, round trip, which way it goes, packet loss, jitter,
//! codec, noise suppression, devices), each person's delay (`call_delay.rs`), and Copy
//! report for the full report a bug needs.
//!
//! The rows are read from the call report (`ClientHandle::call_report`), so what the
//! panel shows and what gets copied can't disagree; [`rows`] picks and words them. The
//! delays are the exception: the report numbers people and the panel names them, so
//! they're read from the client, with the same figures.

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, Role, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::{NoiseFallback, NoiseSuppression};

use crate::form::trap_focus;
use crate::popover::{self, PopoverToggle};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::ghost_button;
use crate::ui::focus::{keeps_focus, reachable};
use crate::ui::property_row::{property_list, property_row};
use crate::ui::scroll_keys::{self, scrolls};
use crate::ui::scrollbar::Scrolls as _;
use crate::voice::CallBox;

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

/// The panel, open or not, and where the keys are in it. Opened by the keyboard it has them,
/// and Tab stays in it; by the mouse, whatever had them keeps them.
pub(crate) struct CallDetails {
    toggle: PopoverToggle,
    /// The report was copied since the panel opened.
    copied: bool,
    pub(crate) scroll: ScrollHandle,
    /// The connection bars, which open it.
    pub(crate) bars: FocusHandle,
    /// All of the panel. It hands the keys on to what's in it once that's laid out.
    pub(crate) panel: FocusHandle,
    copy: FocusHandle,
    rows: FocusHandle,
}

impl CallDetails {
    pub(crate) fn new(cx: &App) -> Self {
        CallDetails {
            toggle: PopoverToggle::default(),
            copied: false,
            scroll: ScrollHandle::new(),
            bars: cx.focus_handle().tab_stop(true),
            panel: cx.focus_handle(),
            copy: cx.focus_handle().tab_stop(true),
            rows: cx.focus_handle().tab_stop(true),
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.toggle.is_open()
    }

    /// The call ended, or lost its numbers. What had the keys in the panel is gone:
    /// [`Shell::settle_call_details`] sees to them.
    pub(crate) fn close(&mut self) {
        self.toggle.close();
    }

    /// At the end of the panel, so that the rows are laid out: with the keys on the panel
    /// itself, they go to the rows if those scroll, and to Copy report if not.
    fn hand_on_keys(&self) -> impl IntoElement + use<> {
        let (panel, copy) = (self.panel.clone(), self.copy.clone());
        let (rows, scroll) = (self.rows.clone(), self.scroll.clone());
        let hand_on = move |_, window: &mut Window, cx: &mut App| {
            if panel.is_focused(window) {
                let to = match scroll.max_offset().y > px(0.0) {
                    true => rows,
                    false => copy,
                };
                window.defer(cx, move |window, cx| window.focus(&to, cx));
            }
        };
        canvas(hand_on, |_, _, _, _| {}).absolute().size_0()
    }
}

impl Shell {
    /// The connection bars were pressed.
    pub(crate) fn press_connection_bars(
        &mut self,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = popover::pressed_at(click);
        let details = &mut self.call_details;
        details.toggle.clicked(pressed);
        if details.is_open() {
            details.copied = false;
            details.scroll.set_offset(Default::default());
            if pressed.is_none() {
                window.focus(&details.panel, cx);
            }
        }
        cx.notify();
    }

    /// You close the details: the keys, if they're in there, go back to the bars.
    pub(crate) fn close_call_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.call_details.close();
        if self.call_details.panel.contains_focused(window, cx) {
            window.focus(&self.call_details.bars, cx);
        }
        cx.notify();
    }

    /// Before drawing: they close where your call is in short, without the bars they hang on.
    /// Closed by themselves (or the call ended), or under a press elsewhere, with the keys still
    /// in them: they go to the large dialog that's open, or where you were.
    pub(crate) fn settle_call_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.box_in_use(window) == CallBox::SettingsInShort {
            self.call_details.close();
        }
        let details = &self.call_details;
        if details.is_open() || !details.panel.contains_focused(window, cx) {
            return;
        }
        match self.round_of_the_large(cx) {
            Some(round) => window.focus(&round[0], cx),
            None => self.focus_where_you_were(window, cx),
        }
    }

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
        let copy_label = match self.call_details.copied {
            true => "Copied",
            false => "Copy report",
        };
        let list = rows(&report, &noise)
            .into_iter()
            .fold(property_list(&t), |list, (key, value)| {
                list.child(property_row(key, div().truncate().child(value), &t))
            });
        let panel = trap_focus(div().id("call-details"), &self.call_details.panel);
        // A press on it takes no keys from the message box.
        keeps_focus(panel)
            // Nor does it reach what's under it: beside the settings that would close them.
            .occlude()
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
                this.call_details
                    .toggle
                    .pressed_outside(popover::may_click(press));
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
                        ghost_button("call-report-copy", copy_label, &t)
                            .track_focus(&self.call_details.copy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(report.clone()));
                                this.call_details.copied = true;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                scrolls(div().id("call-details-rows"), &self.call_details.scroll)
                    .key_context(scroll_keys::KEY_CONTEXT)
                    .debug_selector(|| "call-details-rows".into())
                    .role(Role::Region)
                    .aria_label("The call's numbers")
                    .map(reachable)
                    .track_focus(&self.call_details.rows)
                    .focus_visible(|st| st.bg(c.hover))
                    .rounded(px(t.radius.sm))
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(3))
                    .child(list.flex_none())
                    .children(self.render_call_delays())
                    .scrolls_with(&self.call_details.scroll, &t),
            )
            .child(self.call_details.hand_on_keys())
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
Path: direct, not through the server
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
        assert_eq!(rows[2].1, "Direct, not through the server");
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
