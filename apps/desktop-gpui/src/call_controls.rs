//! Your call's controls (#169): mute and deafen with their shortcuts (⌘⇧M, ⌘⇧D, or
//! Ctrl elsewhere), share, a terminal (`terminal_start.rs`), camera (`camera_view.rs`), fold
//! and Leave, as a dock under the stage. What each says is `call_button.rs`'s. The same
//! toggles serve the voice bar, the ⌘J palette and the keys, so they all do the same thing.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, actions, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{ChannelId, ChannelUse};
use yapp_protocol::http::VoiceStateDto;

use crate::call_button::{self, CallButton, MicrophonePress, Unheard, press_microphone};
use crate::icons::Icon;
use crate::share::share_action;
use crate::shell::Shell;
use crate::stage::{StageMode, join_label};
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button};
use crate::ui::icon_button::IconButton;
use crate::voice::{mute_mark, no_microphone};

actions!(
    yapp_call,
    [
        /// ⌘⇧M: mute or unmute your microphone in a call.
        ToggleMicrophone,
        /// ⌘⇧D: deafen or undeafen in a call.
        ToggleDeafen
    ]
);

impl Shell {
    /// Mute or unmute, if you're in voice; deafened, hear and be heard again.
    pub(crate) fn toggle_microphone(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.client.my_voice_channel() else {
            return;
        };
        let client = self.client.clone();
        let choice = client.voice_choice();
        let press = press_microphone(choice, self.unheard_because().is_some());
        let says = match press {
            MicrophonePress::Nothing => Some(self.why_still_muted(call)),
            MicrophonePress::Unmute | MicrophonePress::UnmuteAndHear => {
                self.unmuted_for_later().map(Into::into)
            }
            MicrophonePress::Mute | MicrophonePress::HearMuted => None,
        };
        if let Some(says) = says {
            self.show_toast(says, None, cx);
        }
        let job = async move {
            match press {
                MicrophonePress::Mute => client.set_self_mute(true).await,
                MicrophonePress::Unmute => client.set_self_mute(false).await,
                // Both back, whatever your mute was: you can't see it while deafened.
                MicrophonePress::UnmuteAndHear => client.unmute_and_undeafen().await,
                MicrophonePress::HearMuted => client.undeafen_muted().await,
                MicrophonePress::Nothing => Ok(()),
            }
        };
        self.voice_job(job, cx)
    }

    /// Deafen or undeafen, if you're in voice.
    pub(crate) fn toggle_deafen(&mut self, cx: &mut Context<Self>) {
        if self.client.my_voice_channel().is_none() {
            return;
        }
        let client = self.client.clone();
        let deaf = !client.voice_choice().self_deaf;
        self.voice_job(async move { client.set_self_deaf(deaf).await }, cx)
    }

    /// Leave the call you're in.
    pub(crate) fn leave_call(&mut self, cx: &mut Context<Self>) {
        self.last_call.leaving();
        let client = self.client.clone();
        self.voice_job(async move { client.leave_voice().await }, cx)
    }

    /// What a press on your microphone is told while it can't unmute you in `call`.
    fn why_still_muted(&self, call: ChannelId) -> SharedString {
        let Some(held) = self.client.microphone_held_back() else {
            return self.microphone_button().hint;
        };
        match crate::voice_host::held_back(held) {
            Some((why, how_long)) => format!("{why}. {how_long}").into(),
            None => (self.rules_before_speaking(call))
                .unwrap_or_else(|| "Unmuting won't work for now.".into())
                .into(),
        }
    }

    /// What keeps you unheard in the call on this device besides your own mute and deafen.
    pub(crate) fn unheard_because(&self) -> Option<Unheard> {
        self.client.voice_here()?;
        if let Some(held) = self.client.microphone_held_back() {
            let why = match crate::voice_host::held_back(held) {
                Some((why, how_long)) => format!("{why}. {how_long}"),
                None => "You can't speak here yet.".to_owned(),
            };
            return Some(Unheard {
                why,
                mutes_you: true,
            });
        }
        let why = no_microphone(self.client.call_state(), self.client.microphone_state())?;
        Some(Unheard {
            why: why.to_owned(),
            mutes_you: false,
        })
    }

    /// The mark on someone's tile: deafened or muted. On yours also when nobody hears you for
    /// another reason, as on your microphone's button.
    pub(crate) fn mark_in_call(&self, state: &VoiceStateDto) -> Option<Icon> {
        let yours = state.user_id == self.client.user_id();
        let unheard = || (yours && self.unheard_because().is_some()).then_some(Icon::Muted);
        mute_mark(state).or_else(unheard)
    }

    fn microphone_button(&self) -> CallButton {
        call_button::microphone(self.client.voice_choice(), self.unheard_because().as_ref())
    }

    fn headphones_button(&self) -> CallButton {
        let choice = self.client.voice_choice();
        let heard = !choice.self_mute && self.unheard_because().is_none();
        call_button::headphones(choice.self_deaf, heard)
    }

    /// The mute and deafen buttons, with their shortcuts, for the dock and the voice bar
    /// (`place` keeps their ids apart).
    pub(crate) fn render_mic_and_ears(
        &self,
        place: &'static str,
        cx: &mut Context<Self>,
    ) -> [Stateful<Div>; 2] {
        let t = self.theme;
        [
            self.microphone_button()
                .build((place, 0usize), Some(crate::keys::MUTE.shown()), &t)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_microphone(cx))),
            self.headphones_button()
                .build((place, 1usize), Some(crate::keys::DEAFEN.shown()), &t)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx))),
        ]
    }

    /// Share your screen, or stop, where you can.
    pub(crate) fn render_share(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let action = share_action(&self.client)?;
        let button = call_button::screen(&self.client.screen_share()).build(id, None, &self.theme);
        Some(
            button.on_click(
                cx.listener(move |this, _, window, cx| this.press_share(action, window, cx)),
            ),
        )
    }

    /// Under the stage. In the call: a dock of mute, deafen and share, fold, then
    /// Leave. Not in it: Join (or Join here, when you're in it on another device), and
    /// fold. Nobody there: no fold, since an empty room is always a strip.
    pub(crate) fn render_call_controls(
        &self,
        mode: StageMode,
        channel: ChannelId,
        voice_room: bool,
        empty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let folded = self.stage_folded == Some(channel);
        let (fold, fold_label) = match folded {
            true => (Icon::Unfold, "Show the call"),
            false => (Icon::Fold, "Fold the call away"),
        };
        let fold = IconButton::new("stage-fold", fold, fold_label)
            .build(&t)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.stage_folded = (!folded).then_some(channel);
                cx.notify();
            }));
        let divider = || div().w(px(1.0)).h(px(18.0)).mx(px(2.0)).bg(c.line);
        let row = div().flex().items_center().gap(Theme::space(2));
        let row = match mode {
            StageMode::Live => {
                let share = self.render_share("stage-share", cx);
                let dock = div()
                    .id("call-controls")
                    .debug_selector(|| "call-controls".into())
                    .role(Role::Toolbar)
                    .aria_label("Call controls")
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(3.0))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.panel)
                    .children(self.render_mic_and_ears("stage-voice", cx))
                    .children(share)
                    .children(self.render_terminal_button(cx))
                    .children(self.render_camera_button(cx))
                    .when(!empty, |d| d.child(divider()).child(fold));
                row.child(dock).child(
                    danger_button("stage-leave", "Leave", &t)
                        .debug_selector(|| "stage-leave".into())
                        .on_click(cx.listener(|this, _, _, cx| this.leave_call(cx))),
                )
            }
            StageMode::Preview => {
                let mine = self.client.my_voice_channel();
                let label = join_label(channel, mine, voice_room);
                // In it on another device: say so, so "Join here" makes sense.
                let elsewhere = (mine == Some(channel)).then(|| {
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child("You're in this call on another device")
                });
                let may = self.client.may_use(channel, ChannelUse::Join);
                let others = (!may).then(|| {
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child(crate::room_row::ONLY_SOME_JOIN)
                });
                let join = primary_button("stage-join", label, may, &t).when(may, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| this.join_voice(channel, cx)))
                });
                row.children(elsewhere)
                    .children(others)
                    .child(join)
                    .when(!empty, |d| d.child(fold))
            }
        };
        row.into_any_element()
    }
}

#[cfg(test)]
mod shell_tests;
