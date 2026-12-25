//! Talking aside in a call (docs/plans/2026-12-22-side-talk.md, slice 3): you choose up to
//! four people in it, and while you hold a key only they hear you.
//!
//! - **Choosing** is in a person's menu, wherever they show in the call
//!   ([`Shell::aside_action`]), and in the chip's own.
//! - **The chip** is in your bar while someone is chosen ([`chip`]): whom, how it stands, and
//!   in so many words who hears you while you hold. Holding it with the mouse is holding the
//!   key, and Enter on it holds until Enter again.
//! - **The key** is yours to set, on this device ([`key`]). It's let go of whenever its
//!   release could go unseen.
//! - **Everyone else** reads on a tile who talks aside to whom ([`Shell::aside_mark`]), and
//!   those it's for read it in their bar too.
//!
//! Still switched off for everyone (`SERVER_ONLY_FEATURES`): all of it shows only where
//! [`yapp_client_core::ClientHandle::server_has_asides`] says so, which a development build
//! started with `YAPP_TRY_ASIDE=1` gets (`bridge.rs`).

mod chip;
mod key;
#[cfg(test)]
mod tests;
pub(crate) mod words;

use gpui::{App, Context};
use yapp_client_core::call::AsideError;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::aside::MAX_ASIDE;
use yapp_protocol::http::VoiceStateDto;

use crate::blocking::shown_name;
use crate::shell::Shell;
use crate::ui::menu::ContextMenu;

/// What a person's menu offers about talking aside to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsideAction {
    /// Them alone, from now on.
    TalkTo,
    /// Them too.
    Add,
    /// Them too, if you hadn't chosen as many as there can be: shown, and can't be chosen.
    Full,
    Remove,
}

/// What the app keeps of your talking aside between draws.
pub(crate) struct Asides {
    /// Those you asked for, to tell who went by themselves.
    asked: Vec<UserId>,
    /// The next key pressed is the one to hold from now on.
    setting_key: bool,
    /// Held without the key down, by Enter on the chip, until that's pressed again.
    locked: bool,
    /// The mouse went down on the chip and hasn't come up.
    pressing: bool,
    /// The chip's menu.
    menu: ContextMenu<()>,
}

impl Asides {
    pub(crate) fn new(cx: &mut App) -> Self {
        Asides {
            asked: Vec::new(),
            setting_key: false,
            locked: false,
            pressing: false,
            menu: ContextMenu::new(cx),
        }
    }
}

impl Shell {
    /// The call talking aside is offered in: yours on this device, on a server that has it.
    fn aside_call(&self) -> Option<ChannelId> {
        let has = self.client.server_has_asides();
        has.then(|| self.client.voice_here()).flatten()
    }

    /// Those you talk aside to now.
    fn aside_to(&self) -> Vec<UserId> {
        let yours = self.client.talking_aside();
        yours.map(|yours| yours.to).unwrap_or_default()
    }

    fn aside_name(&self, user: UserId) -> String {
        shown_name(&self.person_in_call(user)).to_owned()
    }

    /// What `user`'s menu offers about talking aside to them: nothing unless they're in your
    /// call. Nor in a call of two, where there's nobody to keep it from.
    pub(crate) fn aside_action(&self, user: UserId) -> Option<AsideAction> {
        let call = self.aside_call()?;
        let with_you = self.client.voice_channel_of(user) == Some(call);
        if user == self.client.user_id() || !with_you {
            return None;
        }
        let chosen = self.aside_to();
        if chosen.contains(&user) {
            return Some(AsideAction::Remove);
        }
        match chosen.len() {
            0 if self.client.voice_in(call).len() < 3 => None,
            0 => Some(AsideAction::TalkTo),
            n if n < MAX_ASIDE => Some(AsideAction::Add),
            _ => Some(AsideAction::Full),
        }
    }

    /// `action` was chosen for `user`.
    pub(crate) fn aside_chose(
        &mut self,
        action: AsideAction,
        user: UserId,
        cx: &mut Context<Self>,
    ) {
        let mut to = self.aside_to();
        match action {
            AsideAction::TalkTo | AsideAction::Add => to.push(user),
            AsideAction::Remove => to.retain(|one| *one != user),
            AsideAction::Full => return,
        }
        self.talk_aside_to(to, cx);
    }

    /// Talk aside to `to` from now on; to nobody, you're done with it. If the server says
    /// no, those you had chosen before stay, and why is said.
    fn talk_aside_to(&mut self, to: Vec<UserId>, cx: &mut Context<Self>) {
        if to.is_empty() {
            return self.end_aside(cx);
        }
        self.aside.asked = to.clone();
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.talk_aside_to(&to).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match answer {
                    // The answer to what you chose since says how that went.
                    Ok(Ok(()) | Err(AsideError::Replaced)) => return,
                    Ok(Err(e)) => e.to_string(),
                    Err(e) => e.to_string(),
                };
                this.aside.asked = this.aside_to();
                this.show_toast(why, None, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// You're done talking aside.
    pub(crate) fn end_aside(&mut self, cx: &mut Context<Self>) {
        self.aside.asked.clear();
        self.aside.setting_key = false;
        // Held by Enter there's no key to come up.
        if std::mem::take(&mut self.aside.locked) {
            self.client.hold_aside(false);
        }
        self.client.end_aside();
        cx.notify();
    }

    /// Whom you talk aside to changed, or how it stands with that
    /// ([`yapp_client_core::ClientEvent::AsideChanged`]). Whoever went without your doing is
    /// named: they left, turned it off, or can't be reached for another reason, which the
    /// server doesn't say.
    pub(crate) fn aside_changed(&mut self, cx: &mut Context<Self>) {
        let yours = self.client.talking_aside();
        let to = (yours.as_ref()).map(|yours| yours.to.clone());
        let to = to.unwrap_or_default();
        let (stays, gone): (Vec<UserId>, Vec<UserId>) =
            (self.aside.asked.iter().copied()).partition(|one| to.contains(one));
        self.aside.asked = stays;
        if yours.is_none() {
            self.aside.locked = false;
            self.aside.pressing = false;
            self.aside.setting_key = false;
            self.aside.menu.dismiss();
        }
        // In the call still: leaving it yourself needs no word about them.
        if !gone.is_empty() && self.client.voice_here().is_some() {
            let names: Vec<String> = gone.into_iter().map(|one| self.aside_name(one)).collect();
            let went = format!("{} can't be reached aside any more", words::listed(&names));
            self.show_toast(went, None, cx);
        }
        cx.notify();
    }

    /// What's said of `state`'s person while they talk aside: to you, or to whom. Nothing of
    /// yourself: your chip says that.
    pub(crate) fn aside_mark(&self, state: &VoiceStateDto) -> Option<String> {
        let me = self.client.user_id();
        if state.user_id == me {
            return None;
        }
        words::mark(state.aside.as_ref()?, me, |user| self.aside_name(user))
    }

    /// Whether you should hear `user` in your call and can't.
    pub(crate) fn is_unheard(&self, user: UserId) -> bool {
        self.aside_call().is_some() && self.client.unheard().contains(&user)
    }
}
