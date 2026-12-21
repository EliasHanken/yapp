//! Voice settings for this device, in sections: Input (the microphone, its meter and
//! "Test my mic"), Output (the speakers), Noise suppression, Mode (open mic or
//! push-to-talk and its key) and Advanced (input sensitivity), folded away at first.
//!
//! The microphone is opened for the meter while this page is open, and closed as it
//! closes ([`VoicePage::closed`]); the page says so, as the system may show it in use.
//!
//! A Bluetooth microphone or speakers gets a calm line under its dropdown
//! ([`crate::bluetooth_note`]): by the device's transport, or by the meter's microphone
//! recording in a headset's call mode.

mod advanced;
mod devices;
mod meter;
mod mic_check;
mod noise;
mod sensitivity;

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::VoiceInput;
use yapp_client_core::call::{AudioDeviceId, AudioDevices, Bluetooth, DeviceChoice, DeviceKind};

use super::SettingsPanel;
use crate::bluetooth_note;
use crate::dropdown::{Dropdown, Picked};
use crate::errors;
use crate::form;
use crate::push_to_talk::key_label;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::section_label::section_label;
use devices::device_rows;
use mic_check::MicCheck;
pub(super) use mic_check::MicRate;
use sensitivity::Sensitivity;

/// The page's own state, kept by the settings panel.
pub(super) struct VoicePage {
    mic: Entity<Dropdown>,
    speakers: Entity<Dropdown>,
    /// While the page is open: the meter and check, which hold the microphone open.
    check: Option<Entity<MicCheck>>,
    /// The microphone and speakers `check` opened, by name.
    check_devices: (Option<String>, Option<String>),
    /// What `check`'s microphone records at, once it said: one of the two Bluetooth
    /// signals (`bluetooth_note`).
    meter_rate: Option<u32>,
    _check_rate: Option<Subscription>,
    /// While the page is open: the input sensitivity, read once as it opens.
    sensitivity: Option<Entity<Sensitivity>>,
    advanced_open: bool,
    /// Waiting for the push-to-talk key to be pressed.
    capturing_talk_key: bool,
    /// Why the last voice setting didn't save.
    result: Option<String>,
    _subs: Vec<Subscription>,
}

impl VoicePage {
    pub(super) fn new(theme: Theme, cx: &mut Context<SettingsPanel>) -> Self {
        let mic = cx.new(|cx| Dropdown::new("voice-mic", "Microphone", theme, cx));
        let speakers = cx.new(|cx| Dropdown::new("voice-speakers", "Speakers", theme, cx));
        let subs = vec![
            cx.subscribe(&mic, |this, _, Picked(i): &Picked, cx| {
                this.pick_device(DeviceKind::Input, *i, cx)
            }),
            cx.subscribe(&speakers, |this, _, Picked(i): &Picked, cx| {
                this.pick_device(DeviceKind::Output, *i, cx)
            }),
        ];
        VoicePage {
            mic,
            speakers,
            check: None,
            check_devices: (None, None),
            meter_rate: None,
            _check_rate: None,
            sensitivity: None,
            advanced_open: false,
            capturing_talk_key: false,
            result: None,
            _subs: subs,
        }
    }

    /// Draw the device lists in `theme` from now on. The meter and check take the
    /// panel's theme when the page next opens.
    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<SettingsPanel>) {
        for list in [&self.mic, &self.speakers] {
            list.update(cx, |d, cx| d.set_theme(theme, cx));
        }
    }

    /// The page closed: let go of the microphone at once, and save a sensitivity still
    /// waiting (as [`Sensitivity`] goes).
    pub(super) fn closed(&mut self) {
        self.check = None;
        self.meter_rate = None;
        self._check_rate = None;
        self.sensitivity = None;
        self.capturing_talk_key = false;
        self._subs.truncate(DROPDOWN_SUBS);
    }
}

/// The subscriptions to the dropdowns, which last as long as the page's state; others
/// come and go with the page.
const DROPDOWN_SUBS: usize = 2;

/// Why picking a device didn't work: one that went away between listing and the click
/// is named as a device, not as something you lost access to.
fn device_error(e: &yapp_client_core::ClientError) -> String {
    match e {
        yapp_client_core::ClientError::NotFound => {
            "That device isn't connected now. Pick another.".into()
        }
        e => errors::user_message(e, "this device"),
    }
}

/// Escape (the Shell's `CloseTopmost` binding) while waiting for the push-to-talk key:
/// end the wait and stop there, so Settings stays open; otherwise pass it on, and
/// Settings closes. Returns whether a wait ended.
///
/// GPUI dispatches key bindings before key-down listeners, so
/// [`SettingsPanel::capture_talk_key`] never sees an Escape that's bound (#115); this
/// runs as an action on the settings root, before the Shell's handler further up.
pub(super) fn cancel_talk_key_capture(capturing: &mut bool, cx: &mut gpui::App) -> bool {
    if *capturing {
        *capturing = false;
        true
    } else {
        cx.propagate();
        false
    }
}

/// What the push-to-talk key row says, and whether it offers to clear the key: only
/// once one is set, and not while waiting for one (Escape backs out of that).
fn talk_key_row(capturing: bool, key: Option<&str>) -> (String, bool) {
    match (capturing, key) {
        (true, _) => ("Press a key… (Escape cancels)".to_owned(), false),
        (false, Some(key)) => (key_label(key), true),
        (false, None) => ("Not set".to_owned(), false),
    }
}

/// Under Input: the meter keeps the microphone open while the page is, and the
/// system may show it in use.
const MIC_IN_USE_NOTE: &str = "The meter listens to your microphone while this page is open, \
     so your system may show it in use.";

/// Why changing a voice setting didn't work.
fn voice_error(e: &yapp_client_core::ClientError) -> String {
    errors::user_message(e, "this device")
}

/// A control with its label on the left, the labels of a section lined up.
fn labelled(label: &'static str, control: impl IntoElement, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .child(
            div()
                .w(LABEL_WIDTH)
                .flex_none()
                .text_color(t.colors.muted)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// How wide the labels on the left are.
const LABEL_WIDTH: gpui::Pixels = px(88.0);

/// A Bluetooth note under its device's dropdown (lined up with it when it's shown),
/// for screen readers too.
fn note_under_device(
    id: &'static str,
    note: &'static str,
    aligned: bool,
    t: &Theme,
) -> Stateful<Div> {
    caption(note, t)
        .id(id)
        .role(Role::Label)
        .aria_label(note)
        .when(aligned, |d| d.pl(LABEL_WIDTH + Theme::space(3)))
}

fn caption(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(text.into())
}

impl SettingsPanel {
    /// The Voice page opened: list the devices (which never opens them) and open the
    /// microphone for the meter (which may ask the system for permission, once).
    pub(super) fn voice_page_opened(&mut self, cx: &mut Context<Self>) {
        let sensitivity = self.open_sensitivity(cx);
        self.voice
            ._subs
            .push(cx.observe(&sensitivity, |_, _, cx| cx.notify()));
        self.voice.sensitivity = Some(sensitivity);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.refresh_audio_devices().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let _ = job.await;
            let _ = this.update(cx, |this, cx| {
                this.sync_check(cx);
                cx.notify();
            });
        }));
        self.sync_check(cx);
    }

    /// The input sensitivity, read from client-core once, saved there as it changes.
    fn open_sensitivity(&self, cx: &mut Context<Self>) -> Entity<Sensitivity> {
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let value = client.input_sensitivity();
        let save: sensitivity::Save = Arc::new(move |value| {
            let client = client.clone();
            // Detached on purpose: a save started as the page closes still finishes.
            drop(rt.spawn(async move {
                if let Err(e) = client.set_input_sensitivity(value).await {
                    log::warn!("couldn't save the input sensitivity: {e}");
                }
            }));
        });
        cx.new(|_| Sensitivity::new(value, save))
    }

    /// The meter and check while the page is open, for a test to speak for.
    #[cfg(test)]
    pub(super) fn voice_check(&self) -> Option<Entity<MicCheck>> {
        self.voice.check.clone()
    }

    /// Open the meter and check on the devices picked now, unless they're already.
    fn sync_check(&mut self, cx: &mut Context<Self>) {
        if self.tab != super::SettingsTab::Voice {
            return;
        }
        let Some(sensitivity) = self.voice.sensitivity.clone() else {
            return;
        };
        let devices = self.client.audio_devices();
        let wanted = (
            devices::test_device(&devices.input),
            devices::test_device(&devices.output),
        );
        if self.voice.check.is_some() && self.voice.check_devices == wanted {
            return;
        }
        // The old one lets go of the microphone before the new one opens it.
        self.voice.check = None;
        self.voice.meter_rate = None;
        let (input, output) = wanted.clone();
        let (client, theme) = (self.client.clone(), self.theme);
        let check = cx.new(|cx| MicCheck::new(input, output, client, sensitivity, theme, cx));
        self.voice._check_rate = Some(cx.subscribe(&check, |this, _, MicRate(rate), cx| {
            this.voice.meter_rate = Some(*rate);
            cx.notify();
        }));
        self.voice.check = Some(check);
        self.voice.check_devices = wanted;
    }

    /// Option `index` of a device dropdown was picked.
    fn pick_device(&mut self, kind: DeviceKind, index: usize, cx: &mut Context<Self>) {
        let devices = self.client.audio_devices();
        let (present, choice) = match kind {
            DeviceKind::Input => (&devices.inputs, &devices.input),
            DeviceKind::Output => (&devices.outputs, &devices.output),
        };
        let Some(row) = device_rows(present, choice).into_iter().nth(index) else {
            return;
        };
        self.choose_device(kind, row.target, cx);
    }

    fn choose_device(
        &mut self,
        kind: DeviceKind,
        target: Option<AudioDeviceId>,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match kind {
                DeviceKind::Input => client.set_input_device(target.as_ref()).await,
                DeviceKind::Output => client.set_output_device(target.as_ref()).await,
            }
        });
        self.after_voice_change(job, device_error, cx);
    }

    fn set_voice_input(&mut self, input: VoiceInput, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_voice_input(input).await });
        self.after_voice_change(job, voice_error, cx);
    }

    /// Escape on the settings root: ends a wait for the push-to-talk key, or closes
    /// Settings (see [`cancel_talk_key_capture`]).
    pub(super) fn escape_talk_key(&mut self, cx: &mut Context<Self>) {
        if cancel_talk_key_capture(&mut self.voice.capturing_talk_key, cx) {
            cx.notify();
        }
    }

    /// While waiting for the push-to-talk key: take the next key pressed (Escape
    /// cancels), so it doesn't reach the rest of the window. A key with a binding, such
    /// as Escape, reaches actions first: see [`cancel_talk_key_capture`].
    pub(super) fn capture_talk_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.voice.capturing_talk_key {
            return;
        }
        cx.stop_propagation();
        self.voice.capturing_talk_key = false;
        let key = ev.keystroke.key.clone();
        if key == "escape" {
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_push_to_talk_key(Some(&key)).await });
        self.after_voice_change(job, voice_error, cx);
    }

    /// Back to no push-to-talk key ("Not set").
    fn clear_talk_key(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_push_to_talk_key(None).await });
        self.after_voice_change(job, voice_error, cx);
    }

    fn after_voice_change(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
        describe: fn(&yapp_client_core::ClientError) -> String,
        cx: &mut Context<Self>,
    ) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(describe(&e)),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                // A new microphone or speakers: the meter follows.
                this.sync_check(cx);
                cx.notify();
            });
        }));
    }

    /// Give a device dropdown the options there are now.
    fn sync_dropdown(
        &self,
        dropdown: &Entity<Dropdown>,
        present: &[yapp_client_core::call::AudioDevice],
        choice: &DeviceChoice,
        cx: &mut Context<Self>,
    ) {
        let (options, selected) = devices::options(&device_rows(present, choice));
        dropdown.update(cx, |d, cx| d.set_options(options, selected, cx));
    }

    /// One device dropdown, labelled, with what to say about its pick under it.
    fn render_device(
        &self,
        label: &'static str,
        dropdown: &Entity<Dropdown>,
        present: &[yapp_client_core::call::AudioDevice],
        choice: &DeviceChoice,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        // Synced as the page draws, from client-core's device state, which the page
        // reads afresh each time; the dropdown redraws only when its options change.
        self.sync_dropdown(dropdown, present, choice, cx);
        let note = devices::note(&device_rows(present, choice));
        let failed = choice.switch_failed.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(labelled(label, dropdown.clone(), &t))
            .children(note.map(|n| {
                div()
                    .pl(LABEL_WIDTH + Theme::space(3))
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.warning)
                    .child(n)
            }))
            .children(failed.map(|why| {
                div()
                    .pl(LABEL_WIDTH + Theme::space(3))
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.danger)
                    .child(why)
            }))
    }

    fn render_input(&self, listed: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let devices = self.client.audio_devices();
        let bluetooth = self.bluetooth(&devices);
        let mic = self.voice.mic.clone();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Input", &t))
            .child(caption(MIC_IN_USE_NOTE, &t))
            .when(listed, |d| {
                d.child(self.render_device("Microphone", &mic, &devices.inputs, &devices.input, cx))
            })
            .children(
                self.voice
                    .check
                    .clone()
                    .map(|check| div().pl(LABEL_WIDTH + Theme::space(3)).child(check)),
            )
            .children(
                bluetooth_note::microphone(bluetooth)
                    .map(|note| note_under_device("voice-bluetooth-microphone", note, listed, &t)),
            )
            .into_any_element()
    }

    /// Bluetooth among the devices in use, the microphone's rate included: the call's
    /// while one is up (the meter stops for it), else the meter's.
    fn bluetooth(&self, devices: &AudioDevices) -> Bluetooth {
        let rate = self.client.microphone_rate().or(self.voice.meter_rate);
        devices.bluetooth(rate)
    }

    fn render_output(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let devices = self.client.audio_devices();
        let speakers = self.voice.speakers.clone();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Output", &t))
            .child(self.render_device("Speakers", &speakers, &devices.outputs, &devices.output, cx))
            .children(
                bluetooth_note::speakers(self.bluetooth(&devices))
                    .map(|note| note_under_device("voice-bluetooth-speakers", note, true, &t)),
            )
            .into_any_element()
    }

    /// Open mic or push to talk, with the key for the latter.
    fn render_mode(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let input = self.client.voice_input();
        let modes = segmented("voice-mode", "Mode", &t)
            .child(
                segment("voice-open", "Open mic", input == VoiceInput::Open, &t).on_click(
                    cx.listener(|this, _, _, cx| this.set_voice_input(VoiceInput::Open, cx)),
                ),
            )
            .child(
                segment(
                    "voice-ptt",
                    "Push to talk",
                    input == VoiceInput::PushToTalk,
                    &t,
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_voice_input(VoiceInput::PushToTalk, cx)),
                ),
            );
        let hint = match input {
            VoiceInput::Open => "Others hear you whenever you aren't muted.",
            VoiceInput::PushToTalk => {
                "Others hear you only while you hold the key. It works while YAPP's window is \
                 in front, and doesn't type while it's set; a key that works from any app \
                 needs system permission and comes later."
            }
        };
        let (key, may_clear) = talk_key_row(
            self.voice.capturing_talk_key,
            self.client.push_to_talk_key().as_deref(),
        );
        let key_row = labelled(
            "Key",
            div()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .child(div().child(key))
                .child(
                    form::link("talk-key-set", "Change", c.accent_text, &t)
                        .focusable()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.voice.capturing_talk_key = true;
                            cx.notify();
                        })),
                )
                .when(may_clear, |d| {
                    d.child(
                        form::link("talk-key-clear", "Clear", c.muted, &t)
                            .focusable()
                            .on_click(cx.listener(|this, _, _, cx| this.clear_talk_key(cx))),
                    )
                }),
            &t,
        );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Mode", &t))
            .child(modes)
            .child(caption(hint, &t))
            .when(input == VoiceInput::PushToTalk, |d| d.child(key_row))
            .into_any_element()
    }

    pub(super) fn render_voice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let devices = self.client.audio_devices();
        // Listing comes from the call engine: an app without one has nothing to list.
        let listed = !devices.inputs.is_empty() || !devices.outputs.is_empty();
        let mut sections = vec![self.render_input(listed, cx)];
        if listed {
            sections.push(self.render_output(cx));
        }
        sections.extend([
            self.render_noise(cx),
            self.render_mode(cx),
            self.render_advanced(cx),
        ]);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(form::with_dividers(sections, &t))
            .children(self.voice.result.clone().map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_talk_key_can_be_cleared_but_not_while_choosing_one() {
        assert_eq!(talk_key_row(false, Some("f9")), ("F9".to_owned(), true));
        assert_eq!(talk_key_row(false, None), ("Not set".to_owned(), false));
        assert_eq!(
            talk_key_row(true, Some("f9")),
            ("Press a key… (Escape cancels)".to_owned(), false),
            "while waiting for a key, only Escape backs out"
        );
    }

    #[test]
    fn a_device_that_went_away_is_named_as_a_device() {
        assert_eq!(
            device_error(&yapp_client_core::ClientError::NotFound),
            "That device isn't connected now. Pick another."
        );
    }

    use gpui::{FocusHandle, KeyBinding, Render, TestAppContext, Window};

    use crate::shell::CloseTopmost;

    /// The settings root inside the Shell, as far as Escape goes: the Shell's binding
    /// closes the panel, and the root waits for the push-to-talk key.
    struct Host {
        capturing: bool,
        closed: usize,
        keys: Vec<String>,
        focus: FocusHandle,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("Shell")
                .on_action(cx.listener(|this, _: &CloseTopmost, _, _| this.closed += 1))
                .child(
                    div()
                        .track_focus(&self.focus)
                        .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                            if this.capturing {
                                cx.stop_propagation();
                                this.capturing = false;
                                this.keys.push(ev.keystroke.key.clone());
                            }
                        }))
                        .on_action(cx.listener(|this, _: &CloseTopmost, _, cx| {
                            cancel_talk_key_capture(&mut this.capturing, cx);
                        })),
                )
        }
    }

    #[gpui::test]
    fn escape_while_choosing_the_key_cancels_it_and_a_second_escape_closes(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| cx.bind_keys([KeyBinding::new("escape", CloseTopmost, Some("Shell"))]));
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            capturing: true,
            closed: 0,
            keys: Vec::new(),
            focus: cx.focus_handle(),
        });
        cx.update(|window, cx| window.focus(&host.read(cx).focus.clone(), cx));

        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            let host = host.read(cx);
            assert!(!host.capturing, "the key choice ended");
            assert_eq!(host.closed, 0, "Settings stays open");
            assert!(host.keys.is_empty(), "Escape isn't taken as the key");
        });

        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert_eq!(host.read(cx).closed, 1, "now Settings closes"));
    }

    #[gpui::test]
    fn the_next_key_while_choosing_is_taken_as_the_key(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys([KeyBinding::new("escape", CloseTopmost, Some("Shell"))]));
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            capturing: true,
            closed: 0,
            keys: Vec::new(),
            focus: cx.focus_handle(),
        });
        cx.update(|window, cx| window.focus(&host.read(cx).focus.clone(), cx));

        cx.simulate_keystrokes("f9");
        cx.update(|_, cx| {
            let host = host.read(cx);
            assert_eq!(host.keys, ["f9"]);
            assert!(!host.capturing);
            assert_eq!(host.closed, 0);
        });
    }
}
