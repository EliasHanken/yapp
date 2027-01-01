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
use crate::ui::menu::MenuItem;

/// Share one more, beside the one that's on.
pub(crate) const ANOTHER: &str = "Share another screen or window…";

/// Show another in the share that's on: those who watch go on watching.
pub(crate) const SWITCH: &str = "Switch what you share…";
pub(crate) const SWITCH_ICON: Icon = Icon::Switch;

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

/// Which of your shares the Share button is for: the first, or the second while only that one
/// goes out, so the button never looks off while others see something of yours.
fn button_slot(client: &ClientHandle) -> ShareSlot {
    let idle = |slot| {
        let share = client.your_share(slot);
        matches!(share, ScreenShare::Off | ScreenShare::Stopped(_))
    };
    match idle(ShareSlot::First) && !idle(ShareSlot::Second) {
        true => ShareSlot::Second,
        false => ShareSlot::First,
    }
}

/// The share that the Share button shows, and that a press on it stops.
pub(crate) fn on_the_button(client: &ClientHandle) -> ScreenShare {
    client.your_share(button_slot(client))
}

/// What pressing Share does in the call you're in, wherever it's pressed. One more beside
/// what's on is started from the menus. Starting one needs
/// a role that may; what's shared can always be stopped.
pub(crate) fn share_action(client: &ClientHandle) -> Option<ShareAction> {
    share_button(
        client.voice_here().is_some() && client.may_here(ChannelUse::Share),
        client.call_state() == CallState::Connected,
        &on_the_button(client),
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

/// Said in the place of a share you haven't picked yet, beside the one that's on.
pub(crate) const PICKING: &str = PICKING_ON_EACH[cfg!(target_os = "macos") as usize];

/// [`PICKING`] elsewhere, and on a Mac.
pub(crate) const PICKING_ON_EACH: [&str; 2] = [
    "Pick a screen or window in the system's picker",
    "Pick a screen or window in the Mac's picker",
];

/// One more share beside the one that's on, as the menus and tiles of that one have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Another {
    /// You can share one.
    Offered,
    /// You're picking it in the system's picker.
    Picking,
}

impl Another {
    /// Its row in a menu, which does `action`.
    pub(crate) fn row<A: Clone + PartialEq + 'static>(self, action: A) -> MenuItem<A> {
        let words = match self {
            Another::Offered => ANOTHER,
            Another::Picking => PICKING,
        };
        let row = MenuItem::new(action, words).icon(Icon::Share);
        row.enabled(self == Another::Offered)
    }
}

/// Whether your share in `slot` is being picked in the system's picker, beside one that's on.
pub(crate) fn is_being_picked(client: &ClientHandle, slot: ShareSlot) -> bool {
    let picking = ScreenShare::Starting(ShareTarget::SystemPicker);
    client.your_share(slot) == picking
        && (ShareSlot::BOTH.into_iter())
            .any(|other| matches!(client.your_share(other), ScreenShare::On(_)))
}

/// What starts a share beside the one you have on, and in which place: the one that's free.
/// `None` unless you may have two here now.
fn another_action(client: &ClientHandle) -> Option<(ShareSlot, ShareAction)> {
    let on = |slot| matches!(client.your_share(slot), ScreenShare::On(_));
    let free = match (on(ShareSlot::First), on(ShareSlot::Second)) {
        (true, false) => ShareSlot::Second,
        (false, true) => ShareSlot::First,
        _ => return None,
    };
    client.may_share_two().then_some(())?;
    let action = share_button(
        client.voice_here().is_some() && client.may_here(ChannelUse::Share),
        client.call_state() == CallState::Connected,
        &client.your_share(free),
        &client.share_support().picking,
    )?;
    matches!(action, ShareAction::SystemPicker | ShareAction::OurPicker).then_some((free, action))
}

/// What shows something else in the share in `slot`. `None` unless it's on, and nothing of
/// yours is on its way: one thing is picked at a time.
fn switch_action(client: &ClientHandle, slot: ShareSlot) -> Option<ShareAction> {
    let is_on = |slot| matches!(client.your_share(slot), ScreenShare::On(_));
    let busy = ShareSlot::BOTH.into_iter().any(|slot| {
        client.switching_share(slot).is_some()
            || matches!(client.your_share(slot), ScreenShare::Starting(_))
    });
    (is_on(slot) && !busy).then_some(())?;
    // As for a share that isn't there yet.
    let action = share_button(
        client.voice_here().is_some() && client.may_here(ChannelUse::Share),
        client.call_state() == CallState::Connected,
        &ScreenShare::Off,
        &client.share_support().picking,
    )?;
    (action != ShareAction::Wait).then_some(action)
}

/// You picked something else to show in a share that was over by then.
const ENDED_BEFORE: &str = "Your share had already stopped. Share again.";

/// What to tell you when something else couldn't be shown in your share; nothing when you
/// called it off, or the share ended.
fn switch_error(e: &ShareError) -> Option<String> {
    let why = match e {
        ShareError::Cancelled | ShareError::Stopped => return None,
        ShareError::Failed(why) => why.clone(),
        e => return start_error(e),
    };
    Some(format!(
        "Couldn't switch: {why}. Others still see what you shared before."
    ))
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

/// One of your shares as the app follows it.
#[derive(Debug, Default)]
pub(crate) struct YourShare {
    slot: ShareSlot,
    /// As last seen, to tell what changed, and how often it had come to show something else.
    seen: ScreenShare,
    pub(crate) switches: u64,
    /// What you picked for it in the app's own picker, by name (the system's doesn't say). Kept
    /// with what it's the name of, so that a switch never leaves the name of the one before, nor
    /// none: which of them counts is for the share itself to say.
    names: Vec<(ShareTarget, String)>,
    /// Why it stopped or couldn't start, until you close it or share again.
    pub note: Option<String>,
    /// The sound you were told all of what goes along with it: once for each share.
    pub told_of_sound: Option<SoundOf>,
}

impl YourShare {
    /// The second of two, beside the first.
    pub(crate) fn second() -> Self {
        YourShare {
            slot: ShareSlot::Second,
            ..YourShare::default()
        }
    }

    /// You picked `target` for it, called `title` if that's known.
    pub(crate) fn picked(&mut self, target: ShareTarget, title: Option<String>) {
        if let Some(title) = title {
            self.names.retain(|(of, _)| *of != target);
            self.names.push((target, title));
        }
    }

    /// What `target` was called as you picked it.
    pub(crate) fn name_of(&self, target: ShareTarget) -> Option<&str> {
        let mut names = self.names.iter();
        names.find(|(of, _)| *of == target).map(|(_, name)| &**name)
    }

    /// Your share is `now`, and came to show something else that many times (`switches`): say
    /// why if it stopped by itself or couldn't start, unless that's for `unseen` to say.
    pub(crate) fn changed(&mut self, now: ScreenShare, switches: u64, unseen: &mut EndedUnseen) {
        if std::mem::replace(&mut self.switches, switches) != switches {
            // It came, also if it had been given up.
            self.note = None;
        }
        if now == ScreenShare::Stopping {
            // Why is said once it has stopped, and by what it was before this.
            return;
        }
        let shown = Shown::share(self.slot);
        match now {
            ScreenShare::Stopped(_) if unseen.ended(shown) => self.note = None,
            // Something else about it changed, or a switch came to nothing: that note stays.
            _ if now == self.seen => {}
            ScreenShare::Starting(_) | ScreenShare::On(_) => {
                self.note = None;
                unseen.on_again(shown);
            }
            _ => self.note = share_note(&self.seen, &now).or(self.note.take()),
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
        | ShareError::AlreadyShared
        | ShareError::OtherCall => Some(crate::errors::sentence(&e.to_string())),
        ShareError::Cancelled | ShareError::Stopped | ShareError::Failed(_) => None,
    }
}

impl Shell {
    /// What the app follows of your share in `slot`.
    fn follows_share(&mut self, slot: ShareSlot) -> &mut YourShare {
        match slot {
            ShareSlot::First => &mut self.your_share,
            ShareSlot::Second => &mut self.your_second_share,
        }
    }

    /// The stage's share button was pressed.
    pub(crate) fn press_share(
        &mut self,
        action: ShareAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.does_share(button_slot(&self.client), action, window, cx);
    }

    /// Whether another could be shared now beside the one you share.
    pub(crate) fn may_share_another(&self) -> bool {
        another_action(&self.client).is_some()
    }

    /// One more beside the one you share, if there can be one or you're picking it.
    pub(crate) fn another_share(&self) -> Option<Another> {
        let mut both = ShareSlot::BOTH.into_iter();
        match both.any(|slot| is_being_picked(&self.client, slot)) {
            true => Some(Another::Picking),
            false => self.may_share_another().then_some(Another::Offered),
        }
    }

    /// Share one more beside it, if you may now.
    pub(crate) fn share_another(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((slot, action)) = another_action(&self.client) {
            self.does_share(slot, action, window, cx);
        }
    }

    /// Whether your share in `slot` could show something else now.
    pub(crate) fn may_switch(&self, slot: ShareSlot) -> bool {
        switch_action(&self.client, slot).is_some()
    }

    /// The shares that could.
    pub(crate) fn shares_to_switch(&self) -> Vec<ShareSlot> {
        let both = ShareSlot::BOTH.into_iter();
        both.filter(|slot| self.may_switch(*slot)).collect()
    }

    /// Pick something else to show in your share in `slot`. Until that's there others see
    /// what they see now, and closing the picker changes nothing.
    pub(crate) fn switch_share(
        &mut self,
        slot: ShareSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match switch_action(&self.client, slot) {
            Some(ShareAction::SystemPicker) => {
                self.start_switch(slot, ShareTarget::SystemPicker, None, false, cx)
            }
            Some(ShareAction::OurPicker) => {
                let now = self.client.your_share(slot).target();
                self.open_share_picker(slot, now, window, cx)
            }
            Some(ShareAction::Stop | ShareAction::Wait) | None => {}
        }
    }

    /// Show `target`, called `title`, in your share in `slot`. Its sound is off then, unless
    /// you asked for it `with_sound`.
    fn start_switch(
        &mut self,
        slot: ShareSlot,
        target: ShareTarget,
        title: Option<String>,
        with_sound: bool,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.client.your_share(slot), ScreenShare::On(_)) {
            // It ended while you picked, and why may stand there still.
            self.your_share_changed();
            let note = &mut self.follows_share(slot).note;
            note.get_or_insert_with(|| ENDED_BEFORE.to_owned());
            return cx.notify();
        }
        let switches = self.client.share_switches(slot);
        let follows = self.follows_share(slot);
        follows.picked(target, title);
        follows.note = None;
        let job = self.rt.spawn(self.client.switch_share(slot, target));
        cx.spawn(async move |this, cx| {
            let Ok(done) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                match done {
                    // Not if something else took its place meanwhile.
                    Ok(()) if this.client.your_share(slot) == ScreenShare::On(target) => {
                        // The news of it may not have been here yet.
                        this.your_share_changed();
                        this.follows_share(slot).told_of_sound = None;
                        if with_sound {
                            this.turn_share_sound(true, cx);
                        }
                    }
                    Ok(()) => {}
                    // It came after all, just as it was given up: then nothing failed.
                    Err(_) if this.client.share_switches(slot) != switches => {}
                    Err(e) => this.follows_share(slot).note = switch_error(&e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn does_share(
        &mut self,
        slot: ShareSlot,
        action: ShareAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ShareAction::SystemPicker => {
                self.start_share(slot, ShareTarget::SystemPicker, None, false, cx)
            }
            ShareAction::OurPicker => self.open_share_picker(slot, None, window, cx),
            ShareAction::Stop => self.stop_share(slot, cx),
            ShareAction::Wait => {}
        }
    }

    /// The app's own picker, over the chat; picking in it starts the share, or shows that
    /// `instead` of what's shared now.
    fn open_share_picker(
        &mut self,
        slot: ShareSlot,
        instead: Option<ShareTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_is(ModalKind::SharePicker) {
            return self.close_modal(window, cx);
        }
        let room = self.call_to_share_into();
        let call = room.0;
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog =
            cx.new(|cx| SharePickerDialog::new(slot, instead, rt, client, room, theme, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            move |this, _, event: &SharePickerEvent, window, cx| {
                this.close_modal(window, cx);
                match (event, call) {
                    (SharePickerEvent::Picked { source, with_sound }, _) => {
                        let (target, title) = (source.target, Some(source.title.clone()));
                        match instead {
                            Some(_) => this.start_switch(slot, target, title, *with_sound, cx),
                            None => this.start_share(slot, target, title, *with_sound, cx),
                        }
                    }
                    (SharePickerEvent::OnlySound(program), Some(call)) => {
                        this.share_sound_of(program.clone(), call, cx);
                    }
                    (SharePickerEvent::OnlySound(_), None) | (SharePickerEvent::Dismiss, _) => {}
                }
            },
        );
        self.open_modal(ModalKind::SharePicker, dialog, sub, window, cx);
    }

    /// Share `target` in `slot` (`title`: what the bar calls it, if known), `with_sound` if it has one
    /// and you asked for that. How it goes arrives as
    /// [`yapp_client_core::ClientEvent::ShareChanged`]; only a refusal before it began is
    /// said here.
    fn start_share(
        &mut self,
        slot: ShareSlot,
        target: ShareTarget,
        title: Option<String>,
        with_sound: bool,
        cx: &mut Context<Self>,
    ) {
        let follows = self.follows_share(slot);
        follows.names.clear();
        follows.picked(target, title);
        follows.note = None;
        let job = self.rt.spawn(self.client.start_share(slot, target));
        cx.spawn(async move |this, cx| {
            let refused = match job.await {
                Ok(Err(e)) => start_error(&e),
                Ok(Ok(())) | Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                // Of this share only, not of one that took its place meanwhile.
                if with_sound && this.client.your_share(slot) == ScreenShare::On(target) {
                    this.turn_share_sound(true, cx);
                }
                if refused.is_some() {
                    this.follows_share(slot).note = refused;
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

    /// A share of yours got further, or stopped.
    pub(crate) fn your_share_changed(&mut self) {
        for slot in ShareSlot::BOTH {
            let now = self.client.your_share(slot);
            let follows = match slot {
                ShareSlot::First => &mut self.your_share,
                ShareSlot::Second => &mut self.your_second_share,
            };
            let switches = self.client.share_switches(slot);
            follows.changed(now, switches, &mut self.ended_unseen);
        }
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
        for slot in ShareSlot::BOTH {
            if self.client.your_share(slot).target().is_some() {
                // The news of it may not have been here yet.
                self.your_share_changed();
                self.ended_unseen.ending(Shown::share(slot), away);
            }
            self.stop_share(slot, cx);
        }
    }

    /// At the top of the main area: why a share of yours stopped or couldn't start, until you
    /// close that. That you share is the sign's to say (`one_sign.rs`). What ended both is said
    /// once.
    pub(crate) fn render_share_notes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let first = self.your_share.note.clone();
        let second = self.your_second_share.note.clone();
        let both = first == second;
        let first = first.map(|note| {
            self.render_note_bar("sharing-note", note, cx, move |this| {
                this.your_share.note = None;
                if both {
                    this.your_second_share.note = None;
                }
            })
        });
        let second = second.filter(|_| !both).map(|note| {
            self.render_note_bar("second-sharing-note", note, cx, |this| {
                this.your_second_share.note = None
            })
        });
        first.into_iter().chain(second).collect()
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
mod switch_tests;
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
            names: vec![(WINDOW, "Notes".into())],
            ..YourShare::default()
        };
        yours.changed(ScreenShare::Starting(WINDOW), 0, &mut unseen);
        yours.changed(
            ScreenShare::Stopped(ShareStop::Failed("it's gone".into())),
            0,
            &mut unseen,
        );
        assert_eq!(yours.note.as_deref(), Some("Couldn't share: it's gone"));

        yours.picked(WINDOW, Some("Budget".into()));
        yours.changed(ScreenShare::Starting(WINDOW), 0, &mut unseen);
        assert_eq!(yours.note, None, "sharing again clears the note");
        yours.changed(ScreenShare::On(WINDOW), 0, &mut unseen);
        assert_eq!(yours.name_of(WINDOW), Some("Budget"));

        // Another in its place: each has its own name at any time, also before the answer.
        let screen = ShareTarget::Screen(1);
        yours.picked(screen, Some("Screen 1".into()));
        assert_eq!(yours.name_of(WINDOW), Some("Budget"));
        yours.changed(ScreenShare::On(screen), 0, &mut unseen);
        assert_eq!(yours.name_of(screen), Some("Screen 1"));
        assert_eq!(yours.name_of(ShareTarget::Screen(2)), None);
        yours.changed(ScreenShare::Stopped(ShareStop::You), 0, &mut unseen);
        assert_eq!(yours.note, None);
    }

    /// News of the share before, which you hadn't been told of yet.
    #[test]
    fn what_you_just_picked_keeps_its_name_whatever_is_heard_of_the_one_before() {
        let mut unseen = EndedUnseen::default();
        let mut yours = YourShare::default();
        yours.changed(ScreenShare::On(ShareTarget::Screen(1)), 0, &mut unseen);
        yours.picked(WINDOW, Some("Notes".into()));
        yours.changed(ScreenShare::Stopped(ShareStop::You), 0, &mut unseen);
        yours.changed(ScreenShare::Starting(WINDOW), 0, &mut unseen);
        yours.changed(ScreenShare::On(WINDOW), 0, &mut unseen);
        assert_eq!(yours.name_of(WINDOW), Some("Notes"));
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
            start_error(&ShareError::AlreadyShared).as_deref(),
            Some("You already share that.")
        );
        assert_eq!(
            start_error(&ShareError::Failed("this app can't share a screen".into())),
            None,
            "a share that failed starting says so through its state"
        );
    }
}
