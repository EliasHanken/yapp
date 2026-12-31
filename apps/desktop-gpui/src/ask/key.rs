//! What holds asking a bot aloud: the key, the mouse on the chip, or Enter on it until Enter
//! again. As for talking aside (`aside/key.rs`), with two differences:
//!
//! - As long as it's held the call hears nothing of you, whatever became of what you said.
//! - When a release could go unseen, what you said is thrown away and not sent, and the call goes on
//!   hearing nothing until you're seen to be back ([`Shell::is_back`]).

use gpui::{Context, KeyUpEvent, Keystroke, KeystrokeEvent, Subscription, Window};
use yapp_client_core::ask::{AskError, AskStep};
use yapp_client_core::speech::{NoSpeech, Readiness};

use super::words;
use crate::aside::{Unfit, is_alone, keeps_its_name, unfit_to_hold};
use crate::confirm::{Ask, Confirmation};
use crate::shell::Shell;

/// What's holding it now.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Holds {
    /// The key that went down. It stays here until it comes up, also once it's over: repeated by
    /// the system, it must not begin another.
    key: Option<String>,
    /// The one before, which nobody saw come up: until the call hears you again. Repeated by the
    /// system it says nothing of you, as it's down still.
    lost: Option<String>,
    mouse: bool,
    pub(super) locked: bool,
}

/// How you were told of [`Silent::Unseen`].
#[derive(Debug, Default)]
pub(super) struct Told {
    by_sound: bool,
    by_notification: bool,
}

/// How it stands with the call hearing you.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Silent {
    /// It hears you, unless you're muted.
    No,
    /// Until the key or the mouse comes up.
    Down,
    /// Until Enter again.
    Locked,
    /// Nobody saw you let go: until you do something in YAPP.
    Unseen,
}

impl Holds {
    fn any(&self) -> bool {
        self.key.is_some() || self.mouse || self.locked
    }

    /// The key's release may go unseen from here on. Whether one was down.
    fn lose_key(&mut self) -> bool {
        let key = self.key.take();
        let had = key.is_some();
        self.lost = key.or(self.lost.take());
        had
    }
}

/// Hands `shell` each key pressed in its window before the app's bindings see it.
pub(super) fn listen(window: &Window, cx: &mut Context<Shell>) -> Subscription {
    let (shell, its_window) = (cx.weak_entity(), window.window_handle());
    cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
        if window.window_handle() != its_window {
            return;
        }
        // Only repeated by the system it says nothing of you. Pressed anew it comes once more, and
        // meanwhile does nothing else that it's for.
        let is_lost = shell.read_with(cx, |shell, _| shell.is_lost_key(&event.keystroke));
        if is_lost.unwrap_or_default() && !crate::keys::is_pressed_anew(cx) {
            return crate::keys::hold_back(event.keystroke.clone(), window, cx);
        }
        let took = shell.update(cx, |shell, cx| {
            shell.ask_key_down(&event.keystroke, window, cx)
        });
        if took.unwrap_or_default() {
            crate::keys::taken(cx);
            cx.stop_propagation();
        }
    })
}

impl Shell {
    /// The key to hold. None if another use of it was set since: that one has it.
    pub(super) fn ask_key(&self) -> Option<String> {
        let taken = [self.client.push_to_talk_key(), self.client.aside_key()];
        let key = self.client.ask_key().filter(|key| keeps_its_name(key))?;
        (!taken.contains(&Some(key.clone()))).then_some(key)
    }

    /// Whether the key was for asking: the one that's being set, the one to hold, or Escape while
    /// something is said or waits.
    fn ask_key_down(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // With ⌘ down macOS says nothing of another key that comes up, so that one may be down still.
        // Nor does ⌘ alone say anything of it: GPUI makes a key of that once it's up.
        if !keystroke.modifiers.platform && keystroke.key != "platform" {
            self.is_back(cx);
        }
        if self.ask.setting_key {
            self.ask_key_chosen(keystroke, cx);
            return true;
        }
        let step = self.client.asking().map(|now| now.step);
        if step.is_some() && is_alone(keystroke, Some("escape")) {
            self.throw_ask_away(cx);
            return true;
        }
        if matches!(step, Some(AskStep::ByHand(_))) && self.key_for_card(keystroke, cx) {
            return true;
        }
        let settings = self.settings_panel();
        if settings.is_some_and(|panel| panel.read(cx).waits_for_talk_key())
            || self.confirming.is_some()
            || self.asks_whom().is_none()
            || !is_alone(keystroke, self.ask_key().as_deref())
        {
            return false;
        }
        if self.ask.holds.key.as_ref() != Some(&keystroke.key) {
            self.ask.holds.key = Some(keystroke.key.clone());
            self.modifiers_heard = keystroke.modifiers;
            self.begin_ask(window, cx);
        }
        true
    }

    /// Whether it's the key whose release nobody saw, and the call doesn't hear you since.
    fn is_lost_key(&self, keystroke: &Keystroke) -> bool {
        self.ask.holds.lost.as_ref() == Some(&keystroke.key)
            && !keystroke.modifiers.platform
            && self.ask_silences_you() == Silent::Unseen
    }

    /// What waits for you to send it, by keys, whatever has them.
    fn key_for_card(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        match keystroke.key.as_str() {
            "enter" if keystroke.modifiers.secondary(cx) => self.send_ask(cx),
            "pageup" => self.page_ask_words(-1.0, cx),
            "pagedown" => self.page_ask_words(1.0, cx),
            _ => return false,
        }
        true
    }

    /// Why the call doesn't hear you, if it doesn't.
    pub(super) fn ask_silences_you(&self) -> Silent {
        let holds = &self.ask.holds;
        match self.client.asking_silences_you() {
            false => Silent::No,
            true if holds.key.is_some() || holds.mouse => Silent::Down,
            true if holds.locked => Silent::Locked,
            true => Silent::Unseen,
        }
    }

    /// You did something in YAPP: if nobody saw you let go, you have by now.
    fn is_back(&mut self, cx: &mut Context<Self>) {
        if self.ask_silences_you() == Silent::Unseen {
            self.ask_let_go(cx);
        }
    }

    /// The left mouse button goes down, anywhere in the window and before what's there hears of it.
    /// So it was up, also where that was missed.
    pub(crate) fn mouse_down_while_asking(&mut self, cx: &mut Context<Self>) {
        self.ask.holds.mouse = false;
        self.is_back(cx);
    }

    /// The box's own way to talk in the call again, unless a key is down.
    pub(super) fn go_on_talking(&mut self, cx: &mut Context<Self>) {
        self.ask.holds.locked = false;
        self.ask_let_go(cx);
    }

    pub(crate) fn ask_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if self.ask.holds.key.as_ref() == Some(&ev.keystroke.key) {
            self.ask.holds.key = None;
            self.ask_let_go(cx);
        } else if self.ask.holds.lost.as_ref() == Some(&ev.keystroke.key) {
            self.is_back(cx);
        }
    }

    /// ⌘ went down, and macOS says nothing of a key that comes up meanwhile.
    pub(crate) fn lose_ask_key(&mut self, cx: &mut Context<Self>) {
        if self.ask.holds.lose_key() && !self.ask.holds.any() {
            self.stop_asking_aloud();
            self.mind_unseen(self.window_active, cx);
            cx.notify();
        }
    }

    pub(super) fn press_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask.holds.mouse = true;
        self.begin_ask(window, cx);
    }

    pub(super) fn let_go_of_ask_chip(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.ask.holds.mouse) {
            self.ask_let_go(cx);
        }
    }

    /// Enter on the chip: it's held from now on, or no longer, and what you said is sent.
    pub(super) fn lock_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.ask.holds.locked) {
            return self.ask_let_go(cx);
        }
        self.ask.holds.locked = true;
        self.begin_ask(window, cx);
    }

    /// The card's own way: to be done with what Enter holds, or to send what waits for you.
    pub(super) fn send_ask(&mut self, cx: &mut Context<Self>) {
        let now = self.client.asking().map(|now| now.step);
        if now.is_some_and(AskStep::is_listening) {
            return self.go_on_talking(cx);
        }
        self.client.send_ask();
        cx.notify();
    }

    fn ask_let_go(&mut self, cx: &mut Context<Self>) {
        self.ask.holds.lost = None;
        if !self.ask.holds.any() {
            self.client.let_go_of_ask();
        }
        self.mind_unseen(self.window_active, cx);
        cx.notify();
    }

    /// Escape, or the card's button: whatever it is, it goes nowhere.
    pub(super) fn throw_ask_away(&mut self, cx: &mut Context<Self>) {
        self.client.throw_ask_away();
        cx.notify();
    }

    /// YAPP isn't in front any more, and a release may go unseen from here on. What you had let go
    /// of already waits until you can see it.
    pub(crate) fn drop_ask(&mut self) {
        self.ask.holds.lose_key();
        self.ask.holds.mouse = false;
        self.ask.holds.locked = false;
        self.ask.setting_key = false;
        self.client.ask_is_out_of_sight();
        self.stop_asking_aloud();
    }

    /// The same, and you're told if the call doesn't hear you from here on.
    pub(crate) fn ask_put_away(&mut self, cx: &mut Context<Self>) {
        self.drop_ask();
        self.mind_unseen(false, cx);
    }

    /// The call doesn't hear you and nobody saw you let go, so you may be talking to it: a sound
    /// says so, once, and where YAPP isn't `in_front` a notification, until it hears you again.
    pub(crate) fn mind_unseen(&mut self, in_front: bool, cx: &mut Context<Self>) {
        let unseen = self.ask_silences_you() == Silent::Unseen;
        if !unseen || self.client.voice_here().is_none() {
            if std::mem::take(&mut self.ask.told).by_notification {
                self.notification_of_silence_over(cx);
            }
            return;
        }
        if !std::mem::replace(&mut self.ask.told.by_sound, true) {
            self.sounds.not_heard(&self.client);
        }
        if !in_front && !std::mem::replace(&mut self.ask.told.by_notification, true) {
            self.notify_not_heard(cx);
        }
    }

    /// What you're saying is thrown away.
    pub(super) fn stop_asking_aloud(&mut self) {
        let now = self.client.asking().map(|now| now.step);
        if now.is_some_and(AskStep::is_listening) {
            self.client.throw_ask_away();
        }
    }

    /// The chip is out of sight, so nothing on it can be let go of any more. What the key holds
    /// goes on, and so does what Enter holds: the card has what ends it.
    pub(crate) fn ask_chip_out_of_sight(&mut self, cx: &mut Context<Self>) {
        self.ask.setting_key = false;
        self.ask.menu.dismiss();
        if std::mem::take(&mut self.ask.holds.mouse) && !self.ask.holds.any() {
            self.stop_asking_aloud();
            cx.notify();
        }
    }

    fn begin_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(whom) = self.asks_whom().map(|whom| whom.bot.id) else {
            return;
        };
        let Err(why) = self.client.begin_ask(whom) else {
            return;
        };
        // What holds it stays noted until it's let go of: the call hears nothing until then.
        let now = self.client.asking().map(|now| now.step);
        match why {
            // It's held another way already.
            AskError::Busy if now.is_some_and(AskStep::is_listening) => {}
            AskError::ToAllow => self.ask_to_allow_speech(window, cx),
            AskError::ToFetch(language) => self.ask_to_fetch_speech(&language, window, cx),
            // The person may have turned it on since.
            AskError::NoSpeech(why) => {
                self.look_at_speech(cx);
                self.show_toast(why.to_string(), None, cx);
            }
            why => self.show_toast(why.to_string(), None, cx),
        }
    }

    /// What it is, in YAPP's words, and only on yes macOS's own question.
    fn ask_to_allow_speech(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ask = Ask {
            title: words::ALLOW_TITLE.into(),
            detail: words::ALLOW_DETAIL.into(),
            action: "Continue",
        };
        let question = Confirmation::new(ask, cx, |this: &mut Self, _, cx| this.allow_speech(cx));
        self.ask(question.or_not("Not now"), window, cx);
    }

    /// From whom it comes and that it's once, and only on yes macOS fetches it.
    fn ask_to_fetch_speech(&mut self, language: &str, window: &mut Window, cx: &mut Context<Self>) {
        // It's on its way: the chip says so.
        let readiness = self.client.speech_readiness();
        if matches!(readiness, Some(Readiness::Fetching { .. })) {
            return;
        }
        let ask = Ask {
            title: words::fetch_title(language),
            detail: words::FETCH_DETAIL.into(),
            action: "Get it",
        };
        let question = Confirmation::new(ask, cx, |this: &mut Self, _, cx| {
            let client = this.client.clone();
            this.speech_job(async move { client.fetch_speech().await }, cx);
        });
        self.ask(question.or_not("Not now"), window, cx);
    }

    fn allow_speech(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.speech_job(async move { client.allow_speech().await }, cx);
    }

    /// Runs `job`, and says why if it comes to nothing.
    fn speech_job(
        &mut self,
        job: impl Future<Output = Result<(), NoSpeech>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let job = self.rt.spawn(job);
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(why)) = answer {
                    this.show_toast(why.to_string(), None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Wait for the key to hold from now on: the next one pressed.
    pub(super) fn wait_for_ask_key(&mut self, cx: &mut Context<Self>) {
        self.ask.setting_key = true;
        cx.notify();
    }

    fn ask_key_chosen(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let key = keystroke.key.as_str();
        let others = [self.client.push_to_talk_key(), self.client.aside_key()];
        if key == "escape" {
            self.ask.setting_key = false;
            return cx.notify();
        }
        let why = match unfit_to_hold(keystroke) {
            Some(Unfit::Modifier) => return,
            Some(Unfit::Because(why)) => why,
            None if others.contains(&Some(key.to_owned())) => {
                "That key is for talking in a call already. Press another."
            }
            None => return self.set_ask_key(Some(key.to_owned()), cx),
        };
        self.show_toast(why, None, cx);
    }

    pub(super) fn set_ask_key(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        self.ask.setting_key = false;
        let client = self.client.clone();
        let saved = async move { client.set_ask_key(key.as_deref()).await };
        self.voice_job(saved, cx);
        cx.notify();
    }
}
