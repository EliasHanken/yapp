//! Voice settings for this device: open mic or push-to-talk and its key (M2a slice 4),
//! and which microphone and speakers calls use (slice 3b).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::VoiceInput;
use yapp_client_core::call::{AudioDevice, AudioDeviceId, DeviceChoice, DeviceKind};

use super::SettingsPanel;
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::push_to_talk::key_label;
use crate::theme::Theme;

/// One line of a device list: the system default, a device that's there, or your pick
/// while it's unplugged.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeviceRow {
    label: String,
    detail: Option<String>,
    selected: bool,
    /// What picking it asks for: a device, or `None` to follow the system default.
    target: Option<AudioDeviceId>,
    /// An unplugged pick can't be picked again until it's back.
    enabled: bool,
}

/// The rows for one kind of device: the system default first (naming the device it is
/// when the system says), then each device, then your pick if it's unplugged.
fn device_rows(present: &[AudioDevice], choice: &DeviceChoice) -> Vec<DeviceRow> {
    let default = match present.iter().find(|d| d.is_default) {
        Some(d) => format!("System default ({})", d.name),
        None => "System default".to_owned(),
    };
    let mut rows = vec![DeviceRow {
        label: default,
        detail: None,
        selected: choice.chosen.is_none(),
        target: None,
        enabled: true,
    }];
    rows.extend(present.iter().map(|d| DeviceRow {
        label: d.name.clone(),
        detail: None,
        selected: !choice.missing && choice.using.as_ref() == Some(&d.id),
        target: Some(d.id.clone()),
        enabled: true,
    }));
    if let (true, Some(pick)) = (choice.missing, &choice.chosen) {
        rows.push(DeviceRow {
            label: pick.name.clone(),
            detail: Some("Not connected: the system default stands in".into()),
            selected: true,
            target: None,
            enabled: false,
        });
    }
    rows
}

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

/// Why changing how you talk didn't work.
fn voice_error(e: &yapp_client_core::ClientError) -> String {
    errors::user_message(e, "this device")
}

impl SettingsPanel {
    /// List the microphones and speakers again (when the Voice page opens). Never opens
    /// them, so no permission is asked.
    pub(super) fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.refresh_audio_devices().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let _ = job.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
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

    /// "Microphone" or "Speakers": the system default, each device, your pick if it's
    /// unplugged, and why a switch didn't happen.
    fn render_devices(
        &self,
        kind: DeviceKind,
        present: &[AudioDevice],
        choice: &DeviceChoice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (title, key) = match kind {
            DeviceKind::Input => ("Microphone", "input"),
            DeviceKind::Output => ("Speakers", "output"),
        };
        let rows = device_rows(present, choice)
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let label = match &row.detail {
                    Some(detail) => format!("{}, {detail}", row.label),
                    None => row.label.clone(),
                };
                let target = row.target.clone();
                div()
                    .id(SharedString::from(format!("device-{key}-{i}")))
                    .role(Role::RadioButton)
                    .aria_label(SharedString::from(label))
                    .aria_selected(row.selected)
                    .tab_stop(row.enabled)
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .px(Theme::space(2))
                    .py(px(5.0))
                    .rounded(px(t.radius.sm))
                    .text_size(px(t.size.small))
                    .when(row.enabled, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c.surface_hover))
                            .focus_visible(|s| s.bg(c.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.choose_device(kind, target.clone(), cx)
                            }))
                    })
                    .child(
                        div()
                            .size(px(14.0))
                            .flex_none()
                            .rounded_full()
                            .border_1()
                            .border_color(if row.selected { c.accent } else { c.line })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(row.selected, |d| {
                                d.child(div().size(px(6.0)).rounded_full().bg(c.accent))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(row.label))
                            .children(row.detail.map(|d| {
                                div()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.warning)
                                    .child(d)
                            })),
                    )
            });
        div()
            .id(SharedString::from(format!("devices-{key}")))
            .role(Role::RadioGroup)
            .aria_label(title)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb(px(2.0))
                    .child(title),
            )
            .children(rows)
            .children(choice.switch_failed.clone().map(|why| {
                div()
                    .px(Theme::space(2))
                    .text_size(px(t.size.caption))
                    .text_color(c.danger)
                    .child(why)
            }))
            .into_any_element()
    }

    fn set_voice_input(&mut self, input: VoiceInput, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_voice_input(input).await });
        self.after_voice_change(job, voice_error, cx);
    }

    /// While waiting for the push-to-talk key: take the next key pressed (Escape
    /// cancels), so it doesn't reach the rest of the window.
    pub(super) fn capture_talk_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.capturing_talk_key {
            return;
        }
        cx.stop_propagation();
        self.capturing_talk_key = false;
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

    fn after_voice_change(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), yapp_client_core::ClientError>>,
        describe: fn(&yapp_client_core::ClientError) -> String,
        cx: &mut Context<Self>,
    ) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.voice_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(describe(&e)),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
    }

    pub(super) fn render_voice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let input = self.client.voice_input();
        let modes = div()
            .flex()
            .gap(Theme::space(2))
            .child(
                form::choice_card(
                    "voice-open",
                    Icon::Mic,
                    "Open mic",
                    "Others hear you whenever you aren't muted.".into(),
                    input == VoiceInput::Open,
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.set_voice_input(VoiceInput::Open, cx))),
            )
            .child(
                form::choice_card(
                    "voice-ptt",
                    Icon::Muted,
                    "Push to talk",
                    "Others hear you only while you hold a key.".into(),
                    input == VoiceInput::PushToTalk,
                    &t,
                )
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_voice_input(VoiceInput::PushToTalk, cx)),
                ),
            );
        let key = match (self.capturing_talk_key, self.client.push_to_talk_key()) {
            (true, _) => "Press a key… (Escape cancels)".to_owned(),
            (false, Some(key)) => key_label(&key),
            (false, None) => "Not set".to_owned(),
        };
        let key_row = div()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .text_size(px(t.size.small))
            .child(div().text_color(c.ink_muted).child("Key"))
            .child(div().child(key))
            .child(
                form::link("talk-key-set", "Change", c.accent, &t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.capturing_talk_key = true;
                        cx.notify();
                    },
                )),
            );
        let devices = self.client.audio_devices();
        // Listing comes from the call engine: an app without one has nothing to list.
        let listed = !devices.inputs.is_empty() || !devices.outputs.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .when(listed, |d| {
                d.child(self.render_devices(DeviceKind::Input, &devices.inputs, &devices.input, cx))
                    .child(self.render_devices(
                        DeviceKind::Output,
                        &devices.outputs,
                        &devices.output,
                        cx,
                    ))
            })
            .child(form::section_heading("Voice on this device", &t))
            .child(modes)
            .children((input == VoiceInput::PushToTalk).then_some(key_row))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.ink_muted)
                    .child(
                        "The key works while YAPP's window is in front, and doesn't type \
                         while it's set. A key that works from any app needs system \
                         permission and comes later.",
                    ),
            )
            .children(self.voice_result.clone().map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::{AudioDevice, AudioDeviceId, ChosenDevice, DeviceChoice};

    use super::*;

    fn device(id: &str, name: &str, is_default: bool) -> AudioDevice {
        AudioDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
            is_default,
        }
    }

    fn chosen(id: &str, name: &str) -> Option<ChosenDevice> {
        Some(ChosenDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
        })
    }

    #[test]
    fn a_device_that_went_away_is_named_as_a_device() {
        assert_eq!(
            device_error(&yapp_client_core::ClientError::NotFound),
            "That device isn't connected now. Pick another."
        );
    }

    #[test]
    fn the_system_default_comes_first_and_names_the_device_it_is() {
        let present = [
            device("1", "MacBook Pro Microphone", true),
            device("2", "USB Mic", false),
        ];
        let rows = device_rows(&present, &DeviceChoice::default());
        let labels: Vec<_> = rows
            .iter()
            .map(|r| (r.label.as_str(), r.selected))
            .collect();
        assert_eq!(
            labels,
            [
                ("System default (MacBook Pro Microphone)", true),
                ("MacBook Pro Microphone", false),
                ("USB Mic", false),
            ]
        );
        assert_eq!(rows[0].target, None, "picking it follows the default");
        assert_eq!(rows[2].target, Some(AudioDeviceId::new("2")));
    }

    #[test]
    fn your_pick_is_checked_and_a_missing_one_says_so() {
        let present = [device("1", "MacBook Pro Microphone", false)];
        let picked = DeviceChoice {
            chosen: chosen("1", "MacBook Pro Microphone"),
            using: Some(AudioDeviceId::new("1")),
            ..DeviceChoice::default()
        };
        let rows = device_rows(&present, &picked);
        assert_eq!(
            rows[0].label, "System default",
            "no default known: just the words"
        );
        assert!(rows[1].selected && !rows[0].selected);

        let gone = DeviceChoice {
            chosen: chosen("9", "USB Headset"),
            using: None,
            missing: true,
            ..DeviceChoice::default()
        };
        let rows = device_rows(&present, &gone);
        let last = rows.last().expect("the missing pick is listed");
        assert_eq!(last.label, "USB Headset");
        assert_eq!(
            last.detail.as_deref(),
            Some("Not connected: the system default stands in")
        );
        assert!(last.selected, "still your pick");
        assert_eq!(last.target, None, "can't be picked while it's gone");
    }
}
