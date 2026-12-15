//! Sound settings for this device: sounds on or off, how loud, and which kinds play
//! (docs/design/sounds.md).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::{SoundGroup, SoundPrefs};

use super::SettingsPanel;
use crate::errors;
use crate::form;
use crate::theme::Theme;

/// The volume steps offered, as the setting's 0–100.
const VOLUMES: [(u8, &str); 4] = [(25, "Quiet"), (50, "Low"), (75, "Medium"), (100, "Full")];

/// The step to show as chosen: the nearest to `volume` (a stored value may be any).
fn volume_step(volume: u8) -> u8 {
    VOLUMES
        .iter()
        .map(|(v, _)| *v)
        .min_by_key(|v| v.abs_diff(volume))
        .unwrap_or(volume)
}

/// What each group is called here, and what it covers.
fn group_text(group: SoundGroup) -> (&'static str, &'static str) {
    match group {
        SoundGroup::Calls => (
            "Calls",
            "Someone calling you, ringing while you call, and a call nobody answered.",
        ),
        SoundGroup::People => ("People in your call", "Others joining and leaving."),
        SoundGroup::Yours => ("Your voice", "Joining, leaving, mute and deafen."),
        SoundGroup::Messages => (
            "Messages",
            "Mentions and direct messages while YAPP isn't in front.",
        ),
    }
}

/// A setting that is on or off.
struct Check {
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    checked: bool,
    /// Off while sounds as a whole are off.
    enabled: bool,
}

impl SettingsPanel {
    fn save_sounds(&mut self, prefs: SoundPrefs, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_sound_prefs(prefs).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.sounds_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
    }

    /// A row that turns something on or off.
    fn check_row(
        &self,
        check: Check,
        change: impl Fn(&mut SoundPrefs, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Check {
            id,
            label,
            detail,
            checked,
            enabled,
        } = check;
        div()
            .id(id)
            .role(Role::CheckBox)
            .aria_label(SharedString::from(format!("{label}: {detail}")))
            .aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .tab_stop(enabled)
            .flex()
            .items_start()
            .gap(Theme::space(3))
            .px(Theme::space(2))
            .py(px(6.0))
            .rounded(px(t.radius.sm))
            .when(!enabled, |d| d.opacity(0.5))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(c.surface_hover))
                    .focus_visible(|s| s.bg(c.surface_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut prefs = this.client.sound_prefs();
                        change(&mut prefs, !checked);
                        this.save_sounds(prefs, cx);
                    }))
            })
            .child(
                div()
                    .mt(px(2.0))
                    .flex_none()
                    .size(px(14.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(if checked { c.accent } else { c.ink_muted })
                    .when(checked, |d| d.bg(c.accent)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(t.size.small)).child(label))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.ink_muted)
                            .child(detail),
                    ),
            )
            .into_any_element()
    }

    fn render_volume(&self, prefs: SoundPrefs, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let chosen = volume_step(prefs.volume);
        let steps = VOLUMES.iter().map(|&(volume, label)| {
            let selected = volume == chosen;
            div()
                .id(SharedString::from(format!("sound-volume-{volume}")))
                .role(Role::RadioButton)
                .aria_label(SharedString::from(format!("Volume: {label}")))
                .aria_selected(selected)
                .tab_stop(prefs.on)
                .px(Theme::space(3))
                .py(px(4.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .text_size(px(t.size.small))
                .border_color(if selected { c.accent } else { c.line })
                .when(selected, |d| d.text_color(c.accent))
                .when(prefs.on, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(c.surface_hover))
                        .focus_visible(|s| s.bg(c.surface_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let prefs = SoundPrefs {
                                volume,
                                ..this.client.sound_prefs()
                            };
                            this.save_sounds(prefs, cx);
                        }))
                })
                .child(label)
        });
        div()
            .id("sound-volume")
            .role(Role::RadioGroup)
            .aria_label("Volume")
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .when(!prefs.on, |d| d.opacity(0.5))
            .child(form::section_heading("Volume", &t))
            .child(div().flex().gap(Theme::space(2)).children(steps))
            .into_any_element()
    }

    pub(super) fn render_sounds(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let prefs = self.client.sound_prefs();
        let master = self.check_row(
            Check {
                id: "sounds-on",
                label: "Play sounds",
                detail: "On this device. Do Not Disturb silences calls ringing you and messages.",
                checked: prefs.on,
                enabled: true,
            },
            |p, on| p.on = on,
            cx,
        );
        let groups: Vec<AnyElement> = SoundGroup::ALL
            .into_iter()
            .map(|group| {
                let (label, detail) = group_text(group);
                let id = match group {
                    SoundGroup::Calls => "sounds-calls",
                    SoundGroup::People => "sounds-people",
                    SoundGroup::Yours => "sounds-yours",
                    SoundGroup::Messages => "sounds-messages",
                };
                let check = Check {
                    id,
                    label,
                    detail,
                    // Shown as set even while sounds as a whole are off.
                    checked: SoundPrefs { on: true, ..prefs }.plays(group),
                    enabled: prefs.on,
                };
                self.check_row(check, move |p, on| p.set(group, on), cx)
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(master)
            .child(self.render_volume(prefs, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .pb(px(2.0))
                            .child(form::section_heading("Sounds for", &t)),
                    )
                    .children(groups),
            )
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.ink_muted)
                    .child("Sounds play through the speakers you chose for calls."),
            )
            .children(self.sounds_result.clone().map(|e| {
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
    fn the_volume_shown_is_the_nearest_step() {
        assert_eq!(volume_step(75), 75);
        assert_eq!(volume_step(0), 25);
        assert_eq!(volume_step(60), 50);
        assert_eq!(volume_step(90), 100);
        assert!(
            VOLUMES
                .iter()
                .any(|(v, _)| *v == SoundPrefs::default().volume),
            "the default is a step"
        );
    }

    #[test]
    fn every_group_says_what_it_covers() {
        for group in SoundGroup::ALL {
            let (label, detail) = group_text(group);
            assert!(!label.is_empty() && detail.ends_with('.'), "{group:?}");
        }
    }
}
