//! Sharing your screen (M2b slice 3). First as plain decisions: what the stage's share
//! button does, and what a share that stopped or couldn't start tells you ([`YourShare`]).
//! Then starting and stopping one. That you share is said by `one_sign.rs`; the button
//! itself is on the stage (`stage.rs`); the app's own picker is `share_picker.rs`.

use gpui::{
    AnyElement, AppContext as _, Context, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    CallState, ScreenShare, ShareError, SharePicking, ShareStop, ShareTarget, SoundOf,
};
use yapp_domain::ChannelUse;
use yapp_protocol::share::ShareSlot;

use crate::ended_unseen::{EndedUnseen, Shown};
use crate::icons::{Icon, icon};
use crate::lifecycle::PutAway;
use crate::share_picker::{SharePickerDialog, SharePickerEvent};
use crate::shell::{ModalKind, Shell};
use crate::terminals::WORDS_WIDE;
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;

/// What pressing the stage's share button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShareAction {
    /// Open the system's own picker and share what is picked in it.
    SystemPicker,
    /// Open the app's own list of windows and screens.
    OurPicker,
    /// Stop the share, or call off one that is starting.
    Stop,
    /// Nothing yet: the last share is still stopping, or the call isn't connected.
    Wait,
}

/// What pressing Share does in the call you're in, wherever it's pressed. Starting one needs
/// a role that may; what's shared can always be stopped.
pub(crate) fn share_action(client: &ClientHandle) -> Option<ShareAction> {
    share_button(
        client.voice_here().is_some() && client.may_here(ChannelUse::Share),
        client.call_state() == CallState::Connected,
        &client.screen_share(),
        &client.share_support().picking,
    )
}

/// What pressing Share does (how it looks: `call_button.rs`). `None` where this device can't
/// share (Settings says why), or where you may not (`may_start`) and there's none to stop.
/// It's there before the call is `connected`, so it doesn't push the others aside then.
fn share_button(
    may_start: bool,
    connected: bool,
    share: &ScreenShare,
    picking: &SharePicking,
) -> Option<ShareAction> {
    let start = match picking {
        SharePicking::System => ShareAction::SystemPicker,
        SharePicking::List => ShareAction::OurPicker,
        SharePicking::Unavailable(_) => return None,
    };
    match share {
        ScreenShare::On(_) | ScreenShare::Starting(_) => Some(ShareAction::Stop),
        ScreenShare::Stopping => may_start.then_some(ShareAction::Wait),
        ScreenShare::Off | ScreenShare::Stopped(_) => may_start.then_some(match connected {
            true => start,
            false => ShareAction::Wait,
        }),
    }
}

/// What to tell you when your share went from `before` to `now`: why it stopped, or why
/// it couldn't start. Nothing when you stopped it yourself, or left the call.
pub(crate) fn share_note(before: &ScreenShare, now: &ScreenShare) -> Option<String> {
    let ScreenShare::Stopped(stop) = now else {
        return None;
    };
    let note = match stop {
        ShareStop::You | ShareStop::Left => return None,
        ShareStop::Failed(why) if matches!(before, ScreenShare::Starting(_)) => {
            format!("Couldn't share: {why}")
        }
        ShareStop::Failed(why) => format!("Your share stopped: {why}"),
        ShareStop::SourceClosed => {
            "Your share stopped: the window closed or the screen went away.".to_owned()
        }
        ShareStop::CallLost => {
            "Your share stopped when the call dropped. Share again when you're ready.".to_owned()
        }
        ShareStop::NotAllowed => crate::call_refusals::NO_SHARE.to_owned(),
    };
    Some(note)
}

/// Your share as the app follows it.
#[derive(Debug, Default)]
pub(crate) struct YourShare {
    /// As last seen, to tell what changed.
    seen: ScreenShare,
    /// What you picked in the app's own picker (the system's picker doesn't say).
    pub title: Option<String>,
    /// Why it stopped or couldn't start, until you close it or share again.
    pub note: Option<String>,
    /// The sound you were told all of what goes along with it: once for each share.
    pub told_of_sound: Option<SoundOf>,
}

impl YourShare {
    /// Your share is `now`: say why if it stopped by itself or couldn't start, unless that's
    /// for `unseen` to say.
    pub(crate) fn changed(&mut self, now: ScreenShare, unseen: &mut EndedUnseen) {
        if now == ScreenShare::Stopping {
            // Why is said once it has stopped, and by what it was before this.
            return;
        }
        match now {
            ScreenShare::Stopped(_) if unseen.ended(Shown::Share) => self.note = None,
            ScreenShare::Starting(_) | ScreenShare::On(_) => {
                self.note = None;
                unseen.on_again(Shown::Share);
            }
            _ => self.note = share_note(&self.seen, &now).or(self.note.take()),
        }
        if now.target().is_none() {
            self.title = None;
        }
        if matches!(now, ScreenShare::Starting(_)) || now.target() != self.seen.target() {
            self.told_of_sound = None;
        }
        self.seen = now;
    }
}

/// What to tell you when asking for a share was turned down before it began (a share
/// that started and failed says so through [`share_note`]).
pub(crate) fn start_error(e: &ShareError) -> Option<String> {
    match e {
        ShareError::NotInCall => Some("You can share once the call is connected.".to_owned()),
        ShareError::Busy => {
            Some("A share is still starting or stopping. Try again in a moment.".to_owned())
        }
        ShareError::TryingOut
        | ShareError::NotAllowed
        | ShareError::OneOnly
        | ShareError::OtherCall => Some(crate::errors::sentence(&e.to_string())),
        ShareError::Cancelled | ShareError::Stopped | ShareError::Failed(_) => None,
    }
}

impl Shell {
    /// The stage's share button was pressed.
    pub(crate) fn press_share(
        &mut self,
        action: ShareAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ShareAction::SystemPicker => {
                self.start_share(ShareTarget::SystemPicker, None, false, cx)
            }
            ShareAction::OurPicker => self.open_share_picker(window, cx),
            ShareAction::Stop => self.stop_share(ShareSlot::First, cx),
            ShareAction::Wait => {}
        }
    }

    /// The app's own picker, over the chat; picking in it starts the share.
    fn open_share_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::SharePicker) {
            return self.close_modal(window, cx);
        }
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| SharePickerDialog::new(rt, client, theme, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &SharePickerEvent, window, cx| {
                this.close_modal(window, cx);
                if let SharePickerEvent::Picked { source, with_sound } = event {
                    this.start_share(source.target, Some(source.title.clone()), *with_sound, cx);
                }
            },
        );
        self.open_modal(ModalKind::SharePicker, dialog, sub, window, cx);
    }

    /// Share `target` (`title`: what the bar calls it, if known), `with_sound` if it has one
    /// and you asked for that. How it goes arrives as
    /// [`yapp_client_core::ClientEvent::ShareChanged`]; only a refusal before it began is
    /// said here.
    fn start_share(
        &mut self,
        target: ShareTarget,
        title: Option<String>,
        with_sound: bool,
        cx: &mut Context<Self>,
    ) {
        self.your_share.title = title;
        self.your_share.note = None;
        let job = self.rt.spawn(self.client.share_screen(target));
        cx.spawn(async move |this, cx| {
            let refused = match job.await {
                Ok(Err(e)) => start_error(&e),
                Ok(Ok(())) | Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                // Of this share only, not of one that took its place meanwhile.
                if with_sound && this.client.screen_share() == ScreenShare::On(target) {
                    this.turn_share_sound(true, cx);
                }
                if refused.is_some() {
                    this.your_share.note = refused;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Stop your share in `slot`, or call off one that is starting.
    pub(crate) fn stop_share(&mut self, slot: ShareSlot, cx: &mut Context<Self>) {
        // Detached: it's done when capture has stopped, and says so with ShareChanged.
        drop(self.rt.spawn(self.client.stop_share(slot)));
        cx.notify();
    }

    /// Your share got further, or stopped.
    pub(crate) fn your_share_changed(&mut self) {
        let now = self.client.screen_share();
        self.your_share.changed(now, &mut self.ended_unseen);
    }

    /// The app went `away` from your sight: what you share stops, and you read why when you're
    /// back. A sound you share alone always does: only the app says that it goes on. A closed
    /// window leaves the screen you share in front of you, so that goes on.
    pub(crate) fn share_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        if self.shares_only_sound() {
            // The news of it may not have been here yet.
            self.your_sound_changed();
            self.ended_unseen.ending(Shown::Sound, away);
        }
        // Whatever shows: this also takes back what is on its way.
        self.stop_only_sound(cx);
        if away == PutAway::WindowClosed {
            return;
        }
        if self.client.screen_share().target().is_some() {
            // The news of it may not have been here yet.
            self.your_share_changed();
            self.ended_unseen.ending(Shown::Share, away);
        }
        self.stop_share(ShareSlot::First, cx);
    }

    /// At the top of the main area: why your share stopped or couldn't start, until you close
    /// that. That you share is the sign's to say (`one_sign.rs`).
    pub(crate) fn render_share_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.your_share.note.clone()?;
        Some(self.render_note_bar("sharing-note", note, cx, |this| this.your_share.note = None))
    }

    /// What of yours ended while the app was out of your sight, at the top of the main area
    /// until you close it.
    pub(crate) fn render_ended_unseen(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let note = self.ended_unseen.note()?;
        Some(self.render_note_bar("ended-unseen", note, cx, |this| this.ended_unseen.close()))
    }

    /// At the top of the main area: why something of yours in the call (a share, your
    /// camera) stopped or couldn't start, with Close, which calls `close`.
    pub(crate) fn render_note_bar(
        &self,
        id: &'static str,
        note: String,
        cx: &mut Context<Self>,
        close: impl Fn(&mut Self) + 'static,
    ) -> AnyElement {
        self.render_note_bar_with(id, note, None, cx, close)
    }

    /// The same with `button`, for what can be done about it.
    pub(crate) fn render_note_bar_with(
        &self,
        id: &'static str,
        note: String,
        button: Option<Stateful<Div>>,
        cx: &mut Context<Self>,
        close: impl Fn(&mut Self) + 'static,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        div()
            .id(id)
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .py(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .text_size(px(t.size.small))
            .role(Role::Status)
            .aria_label(note.clone())
            .child(icon(Icon::Failed, 16.0, c.warning))
            .child(
                // The button goes below the words where there isn't room for both.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex_basis(px(WORDS_WIDE))
                            .flex_grow_1()
                            .flex_shrink_1()
                            .min_w_0()
                            .text_color(c.text)
                            .child(note),
                    )
                    .children(button.map(|button| button.flex_none().ml_auto())),
            )
            .child(
                icon_button(
                    SharedString::from(format!("{id}-close")),
                    Icon::Close,
                    "Close",
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.notify();
                })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod shell_tests;

#[cfg(test)]
mod two_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: ShareTarget = ShareTarget::Window(7);

    #[test]
    fn the_share_button_opens_the_right_picker_or_stops() {
        let off = ScreenShare::Off;
        assert_eq!(
            share_button(true, true, &off, &SharePicking::System),
            Some(ShareAction::SystemPicker)
        );
        assert_eq!(
            share_button(true, true, &off, &SharePicking::List),
            Some(ShareAction::OurPicker)
        );
        let stopped = ScreenShare::Stopped(ShareStop::SourceClosed);
        assert_eq!(
            share_button(true, true, &stopped, &SharePicking::List),
            Some(ShareAction::OurPicker),
            "share again after one stopped"
        );
        assert_eq!(
            share_button(true, true, &ScreenShare::On(WINDOW), &SharePicking::List),
            Some(ShareAction::Stop)
        );
        assert_eq!(
            share_button(
                true,
                true,
                &ScreenShare::Starting(WINDOW),
                &SharePicking::System
            ),
            Some(ShareAction::Stop),
            "a share that is starting can be called off"
        );
        for picking in [SharePicking::System, SharePicking::List] {
            assert_eq!(
                share_button(true, true, &ScreenShare::Stopping, &picking),
                Some(ShareAction::Wait),
                "no new share while the last one stops"
            );
        }
        let unavailable = SharePicking::Unavailable("Sharing needs macOS 14.4 or later.".into());
        assert_eq!(
            share_button(true, true, &off, &unavailable),
            None,
            "no button that can't work; Settings says why"
        );
        assert_eq!(
            share_button(true, false, &off, &SharePicking::System),
            Some(ShareAction::Wait),
            "in its place, and nothing to share into until the call is connected"
        );
        assert_eq!(
            share_button(false, true, &off, &SharePicking::System),
            None,
            "not where your role may not"
        );
        assert_eq!(
            share_button(
                false,
                false,
                &ScreenShare::On(WINDOW),
                &SharePicking::System
            ),
            Some(ShareAction::Stop),
            "a share can always be stopped"
        );
    }

    #[test]
    fn a_share_that_stops_by_itself_says_why_and_one_you_stop_says_nothing() {
        let on = ScreenShare::On(WINDOW);
        let note = |stop| share_note(&on, &ScreenShare::Stopped(stop));
        assert_eq!(note(ShareStop::You), None);
        assert_eq!(note(ShareStop::Left), None, "leaving says enough");
        assert_eq!(
            note(ShareStop::SourceClosed).as_deref(),
            Some("Your share stopped: the window closed or the screen went away.")
        );
        assert_eq!(
            note(ShareStop::CallLost).as_deref(),
            Some("Your share stopped when the call dropped. Share again when you're ready.")
        );
        assert_eq!(
            note(ShareStop::NotAllowed).as_deref(),
            Some("You can't share in this call.")
        );
        assert_eq!(
            note(ShareStop::Failed("capture failed".into())).as_deref(),
            Some("Your share stopped: capture failed")
        );
        assert_eq!(
            share_note(
                &ScreenShare::Starting(WINDOW),
                &ScreenShare::Stopped(ShareStop::Failed("that window isn't there".into()))
            )
            .as_deref(),
            Some("Couldn't share: that window isn't there"),
            "it never started"
        );
        assert_eq!(
            share_note(&ScreenShare::Off, &ScreenShare::Starting(WINDOW)),
            None,
            "a new share clears the note"
        );
    }

    #[test]
    fn your_share_keeps_what_you_picked_while_it_runs_and_a_note_once_it_fails() {
        let mut unseen = EndedUnseen::default();
        let mut yours = YourShare {
            title: Some("Notes".into()),
            ..YourShare::default()
        };
        yours.changed(ScreenShare::Starting(WINDOW), &mut unseen);
        yours.changed(
            ScreenShare::Stopped(ShareStop::Failed("it's gone".into())),
            &mut unseen,
        );
        assert_eq!(yours.note.as_deref(), Some("Couldn't share: it's gone"));
        assert_eq!(yours.title, None, "nothing shared any more");

        yours.title = Some("Budget".into());
        yours.changed(ScreenShare::Starting(WINDOW), &mut unseen);
        assert_eq!(yours.note, None, "sharing again clears the note");
        yours.changed(ScreenShare::On(WINDOW), &mut unseen);
        assert_eq!(yours.title.as_deref(), Some("Budget"));
        yours.changed(ScreenShare::Stopped(ShareStop::You), &mut unseen);
        assert_eq!((yours.title, yours.note), (None, None));
    }

    #[test]
    fn a_share_turned_down_before_it_began_says_why_unless_you_called_it_off() {
        assert_eq!(
            start_error(&ShareError::Cancelled),
            None,
            "you closed the picker"
        );
        assert_eq!(start_error(&ShareError::Stopped), None, "you stopped it");
        let trying = start_error(&ShareError::TryingOut);
        assert!(trying.is_some_and(|says| says.starts_with("You're trying out a role")));
        assert_eq!(
            start_error(&ShareError::NotInCall).as_deref(),
            Some("You can share once the call is connected.")
        );
        assert_eq!(
            start_error(&ShareError::Busy).as_deref(),
            Some("A share is still starting or stopping. Try again in a moment.")
        );
        assert_eq!(
            start_error(&ShareError::Failed("this app can't share a screen".into())),
            None,
            "a share that failed starting says so through its state"
        );
    }
}
