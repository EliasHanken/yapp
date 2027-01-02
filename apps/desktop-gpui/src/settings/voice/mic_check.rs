//! "Test my mic" and the input meter, under the microphone dropdown: the meter
//! ([`MicMeter`]), the button, and what to say about them. It holds the microphone open
//! (through [`MicTest`]) for as long as it lives; dropping it (the page closing, or the
//! devices changing) stops the test.
//!
//! It looks at the microphone about 30 times a second, but redraws only when what it
//! shows changes: the meter by a visible step, the button and notes when their words do.
//! While the test runs, the meter shows what you hear, and a preset picked meanwhile is
//! passed on at the next look, so you hear the difference at once.

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CallState, NoiseSuppression};

use super::meter::{METER_HEIGHT, MicMeter};
use super::sensitivity::Sensitivity;
use crate::mic_test::Levels;
use crate::mic_test::level::{self, FLOOR_DB};
use crate::mic_test::session::Event;
use crate::mic_test::through::Through;
use crate::mic_test::{MicTest, Status};
use crate::theme::Theme;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::{button, say};

/// How often the microphone's level is looked at.
const FRAME: Duration = Duration::from_millis(33);

/// Everything the button and notes show: redrawn only when it changes.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    label: &'static str,
    can_press: bool,
    hint: String,
    through: Option<&'static str>,
    note: Option<String>,
    /// The note is why the microphone or the test didn't work.
    failed: bool,
    manual: bool,
}

pub(in crate::settings) struct MicCheck {
    theme: Theme,
    client: ClientHandle,
    test: MicTest,
    meter: Entity<MicMeter>,
    sensitivity: Entity<Sensitivity>,
    /// The levels the meter is falling from, and when they were last looked at.
    levels: Levels,
    looked_at: Instant,
    opened_at: Instant,
    /// The preset the running test was last given.
    preset: NoiseSuppression,
    shown: Shown,
    _frames: Task<()>,
    _observe: Subscription,
}

impl MicCheck {
    /// Opens the microphone `input` (by name; `None`: the system default), to play the
    /// test on `output`. It stays open until this is dropped.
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
        let preset = client.noise_suppression();
        let mut check = MicCheck {
            theme,
            client,
            test: MicTest::start(input, output, preset),
            meter,
            sensitivity,
            levels: Levels {
                heard: FLOOR_DB,
                raw: FLOOR_DB,
            },
            looked_at: now,
            opened_at: now,
            preset,
            shown: Shown {
                label: "",
                can_press: false,
                hint: String::new(),
                through: None,
                note: None,
                failed: false,
                manual: false,
            },
            _frames: frames,
            _observe: observe,
        };
        check.shown = check.to_show(cx);
        check
    }

    /// Draw in `theme` from now on, the meter too. The microphone stays open.
    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.meter.update(cx, |m, cx| m.set_theme(theme, cx));
        cx.notify();
    }

    fn frame(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let now_heard = self.test.take_levels();
        let elapsed = now - self.looked_at;
        let shown = self.levels;
        self.levels = Levels {
            heard: level::falling(shown.heard, now_heard.heard, elapsed),
            raw: level::falling(shown.raw, now_heard.raw, elapsed),
        };
        self.looked_at = now;
        let levels = self.levels;
        self.meter.update(cx, |m, cx| m.show(levels, cx));
        let status = self.test.status();
        if stop_for_call(&status, self.in_call()) {
            self.test.send(Event::CallStarted);
        }
        let preset = self.client.noise_suppression();
        if preset != self.preset {
            self.preset = preset;
            self.test.send(Event::Preset(preset));
        }
        self.refresh(cx);
    }

    fn in_call(&self) -> bool {
        self.client.call_state() != CallState::Idle
    }

    /// The button: start the test, or stop it.
    fn press(&mut self, cx: &mut Context<Self>) {
        let event = match self.test.status() {
            Status::Monitoring { .. } => Event::Stop,
            _ => {
                self.preset = self.client.noise_suppression();
                Event::Start(self.preset)
            }
        };
        self.test.send(event);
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
        let in_call = self.in_call();
        Shown {
            label: check_label(&status),
            can_press: can_press(&status, in_call),
            hint: hint(&status, in_call),
            through: through_note(&status),
            note: meter_note(
                &status,
                self.test.heard_anything(),
                self.opened_at.elapsed(),
                self.test.is_as_asked(),
            ),
            failed: matches!(status, Status::Failed(_) | Status::MonitorFailed(_)),
            manual: !self.sensitivity.read(cx).value().automatic,
        }
    }
}

/// The least room for the words beside the button: with less, they go under it.
const HINT: f32 = 160.0;

impl Render for MicCheck {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let shown = &self.shown;
        let caption = |text: SharedString| note(text, &t).text_size(px(t.size.caption));
        let warning =
            |line: Stateful<Div>| line.text_size(px(t.size.caption)).text_color(c.warning);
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
                    .flex_wrap()
                    .items_center()
                    .gap_x(Theme::space(3))
                    .gap_y(Theme::space(2))
                    .child(
                        button::secondary_button_if(shown.can_press, "mic-check", shown.label, &t)
                            .flex_none()
                            .py(px(5.0))
                            .when(shown.can_press, |b| {
                                b.focusable()
                                    .on_click(cx.listener(|this, _, _, cx| this.press(cx)))
                            }),
                    )
                    // Takes the rest of the row and wraps there, rather than run off it.
                    .child(
                        caption(shown.hint.clone().into())
                            .debug_selector(|| "mic-check-hint".to_owned())
                            .flex_1()
                            .min_w(px(HINT)),
                    ),
            )
            // It comes of pressing the button.
            .children(
                shown
                    .through
                    .map(|n| warning(say::politely(note(n, &t), n))),
            )
            .children(shown.note.clone().map(|n| {
                warning(match shown.failed {
                    true => problem(n, &t),
                    false => note(n, &t),
                })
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

/// What the button says.
pub(super) fn check_label(status: &Status) -> &'static str {
    match status {
        Status::Monitoring { .. } => "Stop",
        _ => "Test my mic",
    }
}

/// Whether the button does anything now: Stop always does; "Test my mic" once the
/// microphone is open, outside a call.
pub(super) fn can_press(status: &Status, in_call: bool) -> bool {
    match status {
        Status::Monitoring { .. } => true,
        Status::Listening | Status::MonitorFailed(_) => !in_call,
        Status::Starting | Status::Failed(_) => false,
    }
}

/// The line beside the button: what you hear, or would.
pub(super) fn hint(status: &Status, in_call: bool) -> String {
    match status {
        Status::Monitoring { hearing, .. } => format!(
            "You're hearing yourself as others will, {}.",
            with_suppression(*hearing)
        ),
        _ if in_call => "Leave your call to test your mic.".into(),
        _ => "Hear yourself live, as others will, through your noise suppression.".into(),
    }
}

fn with_suppression(level: NoiseSuppression) -> &'static str {
    match level {
        NoiseSuppression::Off => "with noise suppression off",
        NoiseSuppression::Standard => "with Standard noise suppression",
        NoiseSuppression::Strong => "with Strong noise suppression",
    }
}

/// A warning while you hear yourself through what may not be headphones.
pub(super) fn through_note(status: &Status) -> Option<&'static str> {
    match status {
        Status::Monitoring {
            through: Through::Speakers,
            ..
        } => Some(
            "Use headphones to hear yourself: through speakers it would howl, so nothing plays.",
        ),
        Status::Monitoring {
            through: Through::Unknown,
            ..
        } => Some("Use headphones to hear yourself: it plays quietly in case these are speakers."),
        _ => None,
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
        Status::MonitorFailed(why) => Some(format!("Couldn't play you back: {why}.")),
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

/// Whether the test must stop because a call is on: what plays would go into it.
pub(super) fn stop_for_call(status: &Status, in_call: bool) -> bool {
    in_call && matches!(status, Status::Monitoring { .. })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::settings::SettingsTab;
    use crate::settings::tests::panel;
    use NoiseSuppression::*;

    fn monitoring(hearing: NoiseSuppression, through: Through) -> Status {
        Status::Monitoring { hearing, through }
    }

    #[test]
    fn the_button_starts_the_test_and_becomes_stop() {
        assert_eq!(check_label(&Status::Listening), "Test my mic");
        assert_eq!(
            check_label(&monitoring(Strong, Through::Headphones)),
            "Stop"
        );
        assert!(can_press(&Status::Listening, false));
        assert!(!can_press(&Status::Listening, true), "not in a call");
        assert!(
            !can_press(&Status::Starting, false),
            "the microphone isn't open yet"
        );
        assert!(
            can_press(&monitoring(Off, Through::Headphones), true),
            "Stop always works"
        );
        assert!(
            can_press(&Status::MonitorFailed("busy".into()), false),
            "try again"
        );
    }

    #[test]
    fn the_hint_says_what_you_hear() {
        assert_eq!(
            hint(&monitoring(Strong, Through::Headphones), false),
            "You're hearing yourself as others will, with Strong noise suppression."
        );
        assert_eq!(
            hint(&monitoring(Standard, Through::Headphones), false),
            "You're hearing yourself as others will, with Standard noise suppression."
        );
        assert_eq!(
            hint(&monitoring(Off, Through::Headphones), false),
            "You're hearing yourself as others will, with noise suppression off."
        );
        assert_eq!(
            hint(&Status::Listening, false),
            "Hear yourself live, as others will, through your noise suppression."
        );
        assert_eq!(
            hint(&Status::Listening, true),
            "Leave your call to test your mic."
        );
    }

    #[test]
    fn only_headphones_go_without_a_warning() {
        assert_eq!(through_note(&monitoring(Strong, Through::Headphones)), None);
        assert_eq!(
            through_note(&monitoring(Strong, Through::Speakers)),
            Some(
                "Use headphones to hear yourself: through speakers it would howl, so nothing plays."
            )
        );
        assert_eq!(
            through_note(&monitoring(Strong, Through::Unknown)),
            Some("Use headphones to hear yourself: it plays quietly in case these are speakers.")
        );
        assert_eq!(through_note(&Status::Listening), None);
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
    fn a_call_starting_stops_the_test() {
        assert!(stop_for_call(
            &monitoring(Strong, Through::Headphones),
            true
        ));
        assert!(!stop_for_call(&Status::Listening, true), "nothing to stop");
        assert!(!stop_for_call(
            &monitoring(Strong, Through::Headphones),
            false
        ));
    }

    #[test]
    fn problems_are_named() {
        let note = |status: &Status, as_asked| meter_note(status, true, Duration::ZERO, as_asked);
        assert_eq!(
            note(&Status::Failed("no permission".into()), true).as_deref(),
            Some("Couldn't open the microphone: no permission.")
        );
        assert_eq!(
            note(&Status::MonitorFailed("device busy".into()), true).as_deref(),
            Some("Couldn't play you back: device busy.")
        );
        assert_eq!(
            note(&Status::Listening, false).as_deref(),
            Some(
                "Testing your system default microphone: the one you picked wasn't found \
                 under its name."
            )
        );
    }

    #[gpui::test]
    fn in_the_smallest_window_the_hint_has_room_for_its_words(cx: &mut TestAppContext) {
        let (_, cx, _rt, _client) = panel(cx, SettingsTab::Voice);
        cx.simulate_resize(gpui::size(px(crate::NARROWEST_WINDOW), px(400.0)));
        cx.run_until_parked();
        let hint = cx.debug_bounds("mic-check-hint").expect("the hint");
        assert!(hint.size.width >= px(HINT), "{hint:?}");
    }

    /// The system went from light to dark, say, with the page open.
    #[gpui::test]
    fn another_theme_redraws_the_meter_and_button_and_leaves_the_microphone_open(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Voice);
        let open_check = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.read(cx).voice.check.clone())
                .expect("the page holds the microphone open")
        };
        let check = open_check(cx);
        let meter = cx.update(|_, cx| check.read(cx).meter.clone());
        let (check_redrawn, meter_redrawn) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let _seen = cx.update(|_, cx| {
            let (c, m) = (check_redrawn.clone(), meter_redrawn.clone());
            [
                cx.observe(&check, move |_, _| c.set(true)),
                cx.observe(&meter, move |_, _| m.set(true)),
            ]
        });

        let dark = Theme::load(true);
        assert_ne!(dark.colors.bg, Theme::load(false).colors.bg);
        cx.update(|_, cx| view.update(cx, |p, cx| p.set_theme(dark, cx)));

        cx.update(|_, cx| {
            assert_eq!(check.read(cx).theme.colors.bg, dark.colors.bg, "the button");
            assert_eq!(meter.read(cx).theme.colors.bg, dark.colors.bg, "the meter");
        });
        assert!(check_redrawn.get(), "the button is drawn again");
        assert!(meter_redrawn.get(), "the meter is drawn again");
        assert_eq!(
            open_check(cx).entity_id(),
            check.entity_id(),
            "the microphone wasn't opened again"
        );
    }
}
