//! Your call's controls (#169): mute and deafen with their shortcuts (⌘⇧M, ⌘⇧D, or
//! Ctrl elsewhere), share, a terminal (`terminal_start.rs`), camera (`camera_view.rs`), fold
//! and Leave, as a dock under the stage. The same toggles serve the voice bar, the ⌘J
//! palette and the keys, so they all do the same thing.

use gpui::{
    AnyElement, App, Context, Div, Hsla, InteractiveElement as _, IntoElement as _, KeyBinding,
    ParentElement as _, Role, Stateful, StatefulInteractiveElement as _, Styled as _, actions, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::call::CallState;
use yapp_domain::ChannelId;

use crate::icons::Icon;
use crate::share::{ShareAction, share_button};
use crate::shell::Shell;
use crate::stage::{StageMode, join_label};
use crate::theme::Theme;
use crate::ui::button::{danger_button, primary_button};
use crate::ui::icon_button::IconButton;

actions!(
    yapp_call,
    [
        /// ⌘⇧M: mute or unmute your microphone in a call.
        ToggleMicrophone,
        /// ⌘⇧D: deafen or undeafen in a call.
        ToggleDeafen
    ]
);

/// The shortcuts, as the tooltips spell them.
pub const MUTE_KEYS: &str = "mod-shift-m";
pub const DEAFEN_KEYS: &str = "mod-shift-d";

pub fn bind_keys(cx: &mut App) {
    let shell = Some("Shell");
    cx.bind_keys([
        KeyBinding::new("cmd-shift-m", ToggleMicrophone, shell),
        KeyBinding::new("ctrl-shift-m", ToggleMicrophone, shell),
        KeyBinding::new("cmd-shift-d", ToggleDeafen, shell),
        KeyBinding::new("ctrl-shift-d", ToggleDeafen, shell),
    ]);
}

/// The microphone control while `muted`: its icon and its words. The words stay
/// "Mute" either way; whether it's on is said as pressed.
pub fn mic_control(muted: bool) -> (Icon, &'static str) {
    match muted {
        true => (Icon::Muted, "Mute"),
        false => (Icon::Mic, "Mute"),
    }
}

/// The deafen control while `deaf`, likewise.
pub fn ears_control(deaf: bool) -> (Icon, &'static str) {
    match deaf {
        true => (Icon::Deafen, "Deafen"),
        false => (Icon::Listening, "Deafen"),
    }
}

impl Shell {
    /// Mute or unmute, if you're in voice.
    pub(crate) fn toggle_microphone(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.client.my_voice_channel() else {
            return;
        };
        let client = self.client.clone();
        let mute = !client.voice_choice().self_mute;
        if !mute && let Some(held) = client.microphone_held_back() {
            let line = match crate::voice_host::held_back(held) {
                Some((why, how_long)) => format!("{why}. {how_long}"),
                None => (self.rules_before_speaking(call))
                    .unwrap_or_else(|| "Unmuting won't work for now.".into()),
            };
            self.show_toast(line, None, cx);
            return;
        }
        if let Some(later) = self.unmuted_for_later().filter(|_| !mute) {
            self.show_toast(later, None, cx);
        }
        self.voice_job(async move { client.set_self_mute(mute).await }, cx)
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

    /// The mute and deafen buttons, with their shortcuts, for the dock and the voice bar
    /// (`place` keeps their ids apart); one that's off takes `off_tint`, if there is one.
    pub(crate) fn render_mic_and_ears(
        &self,
        place: &'static str,
        off_tint: Option<Hsla>,
        cx: &mut Context<Self>,
    ) -> [Stateful<Div>; 2] {
        let t = self.theme;
        let tinted = |button: IconButton, off: bool| match off_tint.filter(|_| off) {
            Some(color) => button.tint(color),
            None => button,
        };
        let choice = self.client.voice_choice();
        let (mic, mic_label) = mic_control(choice.self_mute);
        let (ears, ears_label) = ears_control(choice.self_deaf);
        [
            tinted(
                IconButton::new((place, 0usize), mic, mic_label),
                choice.self_mute,
            )
            .shortcut(MUTE_KEYS)
            .toggled(choice.self_mute)
            .build(&t)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_microphone(cx))),
            tinted(
                IconButton::new((place, 1usize), ears, ears_label),
                choice.self_deaf,
            )
            .shortcut(DEAFEN_KEYS)
            .toggled(choice.self_deaf)
            .build(&t)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx))),
        ]
    }

    /// Share your screen, or stop, where you can.
    pub(crate) fn render_share(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let (action, label) = share_button(
            self.client.call_state() == CallState::Connected,
            &self.client.screen_share(),
            &self.client.share_support().picking,
        )?;
        let (glyph, on) = match action {
            ShareAction::Stop => (Icon::StopSharing, true),
            _ => (Icon::Share, false),
        };
        Some(
            IconButton::new(id, glyph, label)
                .toggled(on)
                .build(&self.theme)
                .on_click(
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
        let row =
            match mode {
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
                        .children(self.render_mic_and_ears("stage-voice", None, cx))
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
                    row.children(elsewhere)
                        .child(primary_button("stage-join", label, true, &t).on_click(
                            cx.listener(move |this, _, _, cx| this.join_voice(channel, cx)),
                        ))
                        .when(!empty, |d| d.child(fold))
                }
            };
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_keep_their_words_and_change_their_icon() {
        assert_eq!(mic_control(false), (Icon::Mic, "Mute"));
        assert_eq!(mic_control(true), (Icon::Muted, "Mute"));
        assert_eq!(ears_control(false), (Icon::Listening, "Deafen"));
        assert_eq!(ears_control(true), (Icon::Deafen, "Deafen"));
    }
}
