//! Sharing your screen (M2b slice 3). First as plain decisions: what the stage's share
//! button does, what the "You're sharing" bar says, and what a share that stopped or
//! couldn't start tells you ([`YourShare`]). Then the views: the bar, at the top of the
//! main area wherever you are in the app, and starting and stopping a share. The button
//! itself is on the stage (`stage.rs`); the app's own picker is `share_picker.rs`.

use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{
    CallState, ScreenShare, ShareError, SharePicking, ShareStop, ShareTarget,
};
use yapp_domain::ChannelUse;

use crate::ended_unseen::{EndedUnseen, Shown};
use crate::icons::{Icon, icon};
use crate::lifecycle::PutAway;
use crate::share_picker::{SharePickerDialog, SharePickerEvent};
use crate::share_sound::sound_switch;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::focus::reachable;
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

/// The "You're sharing" bar: its line and its button's label, if it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SharingBar {
    pub line: String,
    pub stop: Option<&'static str>,
}

/// The bar while you share or a share is starting; `title` is what you picked in the
/// app's own picker (the system's picker doesn't say), `place` the call's name, and
/// `picker_closes` whether the app can close the system's picker (macOS: no).
pub(crate) fn sharing_bar(
    share: &ScreenShare,
    title: Option<&str>,
    place: &str,
    picker_closes: bool,
) -> Option<SharingBar> {
    // What was picked, as the line names it: a window by its title in quotes, a
    // screen by its name.
    let what = |target: ShareTarget| match (target, title) {
        (ShareTarget::Window(_), Some(title)) => Some(format!("“{title}”")),
        (ShareTarget::Screen(_), Some(title)) => Some(title.to_owned()),
        _ => None,
    };
    let (line, stop) = match *share {
        ScreenShare::On(target) => {
            let line = match what(target) {
                Some(what) => format!("You're sharing {what} in {place}"),
                None => format!("You're sharing in {place}"),
            };
            (line, "Stop sharing")
        }
        // A picker the app can't close (macOS's) is cancelled there, not here.
        ScreenShare::Starting(ShareTarget::SystemPicker) if !picker_closes => {
            return Some(SharingBar {
                line: "Choose what to share in the system's picker, or cancel it there".to_owned(),
                stop: None,
            });
        }
        ScreenShare::Starting(ShareTarget::SystemPicker) => (
            "Choose what to share in the system's picker".to_owned(),
            "Cancel",
        ),
        ScreenShare::Starting(target) => {
            let line = match what(target) {
                Some(what) => format!("Starting to share {what}…"),
                None => "Starting your share…".to_owned(),
            };
            (line, "Cancel")
        }
        ScreenShare::Stopping => {
            return Some(SharingBar {
                line: "Stopping your share…".to_owned(),
                stop: None,
            });
        }
        ScreenShare::Off | ScreenShare::Stopped(_) => return None,
    };
    Some(SharingBar {
        line,
        stop: Some(stop),
    })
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
        ShareError::TryingOut | ShareError::NotAllowed => {
            Some(crate::errors::sentence(&e.to_string()))
        }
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
            ShareAction::SystemPicker => self.start_share(ShareTarget::SystemPicker, None, cx),
            ShareAction::OurPicker => self.open_share_picker(window, cx),
            ShareAction::Stop => self.stop_share(cx),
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
                if let SharePickerEvent::Picked(source) = event {
                    this.start_share(source.target, Some(source.title.clone()), cx);
                }
            },
        );
        self.open_modal(ModalKind::SharePicker, dialog, sub, window, cx);
    }

    /// Share `target` (`title`: what the bar calls it, if known). How it goes arrives as
    /// [`yapp_client_core::ClientEvent::ShareChanged`]; only a refusal before it began is
    /// said here.
    fn start_share(&mut self, target: ShareTarget, title: Option<String>, cx: &mut Context<Self>) {
        self.your_share.title = title;
        self.your_share.note = None;
        let job = self.rt.spawn(self.client.share_screen(target));
        cx.spawn(async move |this, cx| {
            let refused = match job.await {
                Ok(Err(e)) => start_error(&e),
                Ok(Ok(())) | Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                if refused.is_some() {
                    this.your_share.note = refused;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Stop your share, or call off one that is starting.
    pub(crate) fn stop_share(&mut self, cx: &mut Context<Self>) {
        // Detached: it's done when capture has stopped, and says so with ShareChanged.
        drop(self.rt.spawn(self.client.stop_screen_share()));
        cx.notify();
    }

    /// Your share got further, or stopped.
    pub(crate) fn your_share_changed(&mut self) {
        let now = self.client.screen_share();
        self.your_share.changed(now, &mut self.ended_unseen);
    }

    /// The app went `away` from your sight: your share stops, its sound with it, and you read
    /// why when you're back. You no longer see what others see, nor hear what they do. A
    /// closed window leaves what you share in front of you, so that doesn't stop it.
    pub(crate) fn share_put_away(&mut self, away: PutAway, cx: &mut Context<Self>) {
        if away == PutAway::WindowClosed {
            return;
        }
        if self.client.screen_share().target().is_some() {
            // The news of it may not have been here yet.
            self.your_share_changed();
            self.ended_unseen.ending(Shown::Share, away);
        }
        // Whatever shows: this also takes back what is on its way.
        self.stop_share(cx);
    }

    /// At the top of the main area, wherever you are: "You're sharing …" with Stop while
    /// you share, or why your share stopped until you close that.
    pub(crate) fn render_sharing_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let place = (self.client.my_voice_channel()).map(|channel| self.call_name(channel));
        let bar = sharing_bar(
            &self.client.screen_share(),
            self.your_share.title.as_deref(),
            place.as_deref().unwrap_or("your call"),
            self.client.share_support().picker_closes,
        );
        if let Some(SharingBar { line, stop }) = bar {
            let sound = (self.client.your_share_sound()).map(|sound| sound_switch(&sound));
            let note = sound.as_ref().and_then(|sound| sound.note.clone());
            let bar = div()
                .id("sharing-bar")
                .flex_none()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .px(Theme::space(4))
                .py(Theme::space(2))
                .border_b_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .role(Role::Region)
                .aria_label(line.clone())
                .bg(c.accent_pill);
            let row = div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(icon(Icon::Share, 16.0, c.accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(line),
                )
                // Your own share's tile, hidden, comes back from here.
                .when(
                    crate::watching::can_show_yours(
                        &self.client.screen_share(),
                        self.your_share_hidden,
                    ),
                    |row| {
                        row.child(
                            icon_button(
                                "sharing-show-yours",
                                Icon::ShowYourShare,
                                "Show your share on the stage",
                                &t,
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.hide_your_share(false, cx)),
                            ),
                        )
                    },
                )
                .children(sound.map(|sound| self.render_sound_switch(&sound, cx)))
                .children(stop.map(|stop| {
                    div()
                        .id("sharing-stop")
                        .role(Role::Button)
                        .aria_label(stop)
                        .map(reachable)
                        .flex_none()
                        .px(Theme::space(3))
                        .py(px(3.0))
                        .rounded(px(t.radius.sm))
                        .bg(c.danger_strong)
                        .text_color(c.on_strong)
                        .font_weight(FontWeight::SEMIBOLD)
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(|s| s.border_color(c.focus_ring))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.stop_share(cx)))
                        .child(stop)
                }));
            let bar = bar
                .child(row)
                .children(note.map(|note| self.render_sound_note(note)));
            return Some(bar.into_any_element());
        }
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
            .child(div().flex_1().min_w_0().text_color(c.text).child(note))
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
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: ShareTarget = ShareTarget::Window(7);
    const SCREEN: ShareTarget = ShareTarget::Screen(1);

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
    fn the_bar_says_what_you_share_and_where() {
        let bar = |share, title| sharing_bar(&share, title, "lounge", true);
        assert_eq!(
            bar(ScreenShare::On(WINDOW), Some("Notes")),
            Some(SharingBar {
                line: "You're sharing “Notes” in lounge".into(),
                stop: Some("Stop sharing"),
            })
        );
        assert_eq!(
            bar(ScreenShare::On(SCREEN), Some("Screen 1")).map(|b| b.line),
            Some("You're sharing Screen 1 in lounge".into())
        );
        assert_eq!(
            bar(ScreenShare::On(ShareTarget::SystemPicker), None).map(|b| b.line),
            Some("You're sharing in lounge".into()),
            "the system's picker doesn't say what was picked"
        );
        assert_eq!(
            bar(ScreenShare::Starting(ShareTarget::SystemPicker), None),
            Some(SharingBar {
                line: "Choose what to share in the system's picker".into(),
                stop: Some("Cancel"),
            }),
            "a picker the app can close"
        );
        assert_eq!(
            sharing_bar(
                &ScreenShare::Starting(ShareTarget::SystemPicker),
                None,
                "lounge",
                false
            ),
            Some(SharingBar {
                line: "Choose what to share in the system's picker, or cancel it there".into(),
                stop: None,
            }),
            "macOS's picker stays until answered: no Cancel here that can't close it"
        );
        assert_eq!(
            sharing_bar(&ScreenShare::Starting(WINDOW), None, "lounge", false).and_then(|b| b.stop),
            Some("Cancel"),
            "starting after the pick can always be called off"
        );
        assert_eq!(
            bar(ScreenShare::Starting(WINDOW), Some("Notes")),
            Some(SharingBar {
                line: "Starting to share “Notes”…".into(),
                stop: Some("Cancel"),
            })
        );
        assert_eq!(
            bar(ScreenShare::Stopping, Some("Notes")),
            Some(SharingBar {
                line: "Stopping your share…".into(),
                stop: None,
            })
        );
        assert_eq!(bar(ScreenShare::Off, None), None);
        assert_eq!(
            bar(ScreenShare::Stopped(ShareStop::You), Some("Notes")),
            None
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
