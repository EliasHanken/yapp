//! Sound settings for this device: sounds on or off, how loud, and which kinds play
//! (docs/design/sounds.md). Each kind has a play button to hear one of its sounds.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::{SoundGroup, SoundPrefs};

use super::check::Check;
use super::{SettingsEvent, SettingsPanel, choice_card, helper_text};
use crate::errors;
use crate::icons::Icon;
use crate::settings::find::Findable as _;
use crate::sounds::Sound;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;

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
        SoundGroup::Yours => (
            "Your voice",
            "Joining, leaving, being moved, mute and deafen.",
        ),
        SoundGroup::Messages => (
            "Messages",
            "Mentions and direct messages while YAPP isn't in front.",
        ),
    }
}

/// The sound a group's play button plays: one it covers.
fn sample(group: SoundGroup) -> Sound {
    match group {
        SoundGroup::Calls => Sound::RingIncoming,
        SoundGroup::People => Sound::JoinOther,
        SoundGroup::Yours => Sound::JoinSelf,
        SoundGroup::Messages => Sound::Message,
    }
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

    /// A row that turns one of the sound settings on or off.
    fn sound_check(
        &self,
        check: Check,
        change: impl Fn(&mut SoundPrefs, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.check_row(
            check,
            move |this, on, cx| {
                let mut prefs = this.client.sound_prefs();
                change(&mut prefs, on);
                this.save_sounds(prefs, cx);
            },
            cx,
        )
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
                .aria_toggled(selected.into())
                .when(prefs.on, |d| d.focusable())
                .tab_stop(prefs.on)
                .px(Theme::space(3))
                .py(px(4.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .text_size(px(t.size.small))
                .border_color(if selected { c.accent } else { c.line })
                .when(selected, |d| d.text_color(c.accent_text))
                .when(prefs.on, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(c.hover))
                        .focus_visible(|s| s.bg(c.hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let prefs = SoundPrefs {
                                volume,
                                ..this.client.sound_prefs()
                            };
                            this.save_sounds(prefs, cx);
                        }))
                })
                .child(label)
                .when(selected && prefs.on, |d| d.takes_found_keys())
        });
        div()
            .id("sound-volume")
            .role(Role::RadioGroup)
            .aria_label("Volume")
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .when(!prefs.on, |d| d.opacity(0.5))
            .findable("Volume")
            .child(section_label("Volume", &t))
            .child(div().flex().gap(Theme::space(2)).children(steps))
            .into_any_element()
    }

    pub(super) fn render_sounds(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let prefs = self.client.sound_prefs();
        let master = self.sound_check(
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
                let play = IconButton::new(
                    SharedString::from(format!("{id}-play")),
                    Icon::Voice,
                    format!("Play the {label} sound"),
                )
                .build(&t)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(SettingsEvent::PreviewSound(sample(group)))
                }));
                div()
                    .flex()
                    .items_start()
                    .gap(Theme::space(1))
                    .child(div().flex_1().min_w_0().child(self.sound_check(
                        check,
                        move |p, on| p.set(group, on),
                        cx,
                    )))
                    .child(div().pt(px(2.0)).child(play))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(choice_card(&t).child(master))
            .child(choice_card(&t).child(self.render_volume(prefs, cx)))
            .child(
                choice_card(&t)
                    .gap(px(2.0))
                    .child(div().pb(px(2.0)).child(section_label("Sounds for", &t)))
                    .children(groups),
            )
            .child(helper_text(
                "Sounds play through the speakers you chose for calls.",
                &t,
            ))
            .children(
                self.sounds_result
                    .clone()
                    .map(|e| problem(e, &t).text_size(px(t.size.small))),
            )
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
    fn each_groups_play_button_plays_one_of_its_sounds() {
        for group in SoundGroup::ALL {
            assert_eq!(sample(group).group(), group, "{group:?}");
        }
    }

    #[test]
    fn every_group_says_what_it_covers() {
        for group in SoundGroup::ALL {
            let (label, detail) = group_text(group);
            assert!(!label.is_empty() && detail.ends_with('.'), "{group:?}");
        }
    }
}
