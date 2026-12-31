//! Talking aside in a call (docs/plans/2026-12-22-side-talk.md, slice 3): you choose up to
//! four people in it, and while you hold a key only they hear you.
//!
//! - **Choosing** is in a person's menu, wherever they show in the call
//!   ([`Shell::aside_action`]), in the chip's own, and in the search (⌘K).
//! - **The chip** is in your bar while someone is chosen ([`chip`]): whom, how it stands, and
//!   in so many words who hears you while you hold. Holding it with the mouse is holding the
//!   key, and Enter on it holds until Enter again.
//! - **The key** is yours to set, on this device ([`key`], which has what holds it at all).
//!   It's let go of whenever its release could go unseen.
//! - **Everyone else** reads on a tile who talks aside to whom ([`Shell::aside_mark`]), and
//!   those it's for read it in their bar too.
//!
//! All of it shows only where [`yapp_client_core::ClientHandle::server_has_asides`] says so:
//! on a server that has it, once this app names the feature too.

mod chip;
mod key;
pub(crate) use chip::{PRESS_A_KEY, status};
pub(crate) use key::{Unfit, is_alone, keeps_its_name, unfit_to_hold};
#[cfg(test)]
mod tests;
pub(crate) mod words;

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use yapp_client_core::call::AsideError;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::aside::MAX_ASIDE;
use yapp_protocol::http::VoiceStateDto;

use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::palette::ToAside;
use crate::shell::Shell;
use crate::stage::TileSize;
use crate::theme::Theme;
use crate::ui::menu::ContextMenu;
use crate::ui::tooltip::Tooltip;
use crate::voice::CallBox;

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

impl AsideAction {
    /// Whether they hear you aside from then on.
    fn begins(self) -> bool {
        matches!(self, AsideAction::TalkTo | AsideAction::Add)
    }
}

/// What the app keeps of your talking aside between draws.
pub(crate) struct Asides {
    /// The call it's in, as last looked at.
    call: Option<ChannelId>,
    /// Those you talk aside to, to tell who went by themselves.
    known: Vec<UserId>,
    /// Whom you asked for last, while that has no answer: the next change is to these.
    asked: Option<Vec<UserId>>,
    /// Which of your changes was the last: an answer to one before it is old news.
    change: u64,
    /// Why the server said no, as last looked at.
    refused: Option<String>,
    /// What holds it now.
    holds: key::Holds,
    /// The next key pressed is the one to hold from now on.
    setting_key: bool,
    /// The chip's menu, in the box it was opened in.
    pub(crate) menu: ContextMenu<CallBox>,
    _keys: Subscription,
}

impl Asides {
    /// Your aside is held without a key or the mouse, until you end it.
    pub(crate) fn is_locked(&self) -> bool {
        self.holds.is_locked()
    }

    pub(crate) fn new(window: &Window, cx: &mut Context<Shell>) -> Self {
        Asides {
            call: None,
            known: Vec::new(),
            asked: None,
            change: 0,
            holds: key::Holds::default(),
            refused: None,
            setting_key: false,
            menu: ContextMenu::new(cx),
            _keys: key::listen(window, cx),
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

    /// Those you want to talk aside to, by what you chose last.
    fn aside_wanted(&self) -> Vec<UserId> {
        self.aside.asked.clone().unwrap_or_else(|| self.aside_to())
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
        let chosen = self.aside_wanted();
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

    /// Whether you've chosen anyone to talk aside to.
    pub(crate) fn talks_aside(&self) -> bool {
        self.aside_call().is_some() && !self.aside_wanted().is_empty()
    }

    /// Those in your call you could talk aside to, too.
    pub(crate) fn to_aside(&self) -> Vec<ToAside> {
        let Some(call) = self.aside_call() else {
            return Vec::new();
        };
        let seats = self.client.voice_in(call).into_iter();
        let begins = |user| {
            let action = self.aside_action(user).filter(|action| action.begins())?;
            let name = self.aside_name(user);
            let label = words::action_label(action, &name);
            Some(ToAside { user, name, label })
        };
        seats.filter_map(|seat| begins(seat.user_id)).collect()
    }

    /// Someone was picked from [`Self::to_aside`], who may have gone since.
    pub(crate) fn begin_aside_to(&mut self, user: UserId, cx: &mut Context<Self>) {
        if let Some(action) = self.aside_action(user).filter(|action| action.begins()) {
            self.aside_chose(action, user, cx);
        }
    }

    /// `action` was chosen for `user`.
    pub(crate) fn aside_chose(
        &mut self,
        action: AsideAction,
        user: UserId,
        cx: &mut Context<Self>,
    ) {
        self.drop_a_key_that_isnt_sure(cx);
        let mut to = self.aside_wanted();
        match action {
            AsideAction::TalkTo | AsideAction::Add => to.push(user),
            AsideAction::Remove => to.retain(|one| *one != user),
            AsideAction::Full => return,
        }
        self.talk_aside_to(to, cx);
    }

    /// Talk aside to `to` from now on; to nobody, you're done with it. If the server says
    /// no, why is said.
    fn talk_aside_to(&mut self, to: Vec<UserId>, cx: &mut Context<Self>) {
        if to.is_empty() {
            return self.end_aside(cx);
        }
        self.aside.change += 1;
        self.aside.asked = Some(to.clone());
        let change = self.aside.change;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.talk_aside_to(&to).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                // You chose again since, or are done with it.
                if this.aside.change != change {
                    return;
                }
                this.aside.asked = None;
                this.aside.known = this.aside_to();
                match answer {
                    Ok(Ok(()) | Err(AsideError::Replaced)) => {}
                    Ok(Err(e)) => this.show_toast(e.to_string(), None, cx),
                    Err(e) => this.show_toast(e.to_string(), None, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Nothing that was asked is waited for any more, and nobody is chosen.
    fn forget_asides(&mut self) {
        self.aside.change += 1;
        self.aside.asked = None;
        self.aside.known.clear();
        self.aside.setting_key = false;
        self.aside.menu.dismiss();
    }

    /// You're done talking aside.
    pub(crate) fn end_aside(&mut self, cx: &mut Context<Self>) {
        self.forget_asides();
        // Until that's done.
        self.aside.asked = (!self.aside_to().is_empty()).then(Vec::new);
        self.unlock_aside(cx);
        self.client.end_aside();
        cx.notify();
    }

    /// You may be in another call than before: whom you chose, and what the chip held, was for
    /// that one.
    pub(crate) fn follow_aside_call(&mut self, cx: &mut Context<Self>) {
        let now = self.client.voice_here();
        let before = std::mem::replace(&mut self.aside.call, now);
        if before.is_some() && before != now {
            self.forget_asides();
            self.chip_gone(cx);
        }
    }

    /// Whom you talk aside to changed, or how it stands with that
    /// ([`yapp_client_core::ClientEvent::AsideChanged`]). Whoever went without your doing is
    /// named: they left, turned it off, or can't be reached for another reason, which the
    /// server doesn't say.
    pub(crate) fn aside_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.follow_aside_call(cx);
        if self.client.voice_here().is_none() {
            // Leaving it needs no word about them.
            self.forget_asides();
            return self.chip_gone(cx);
        }
        let to = self.aside_to();
        let before = std::mem::replace(&mut self.aside.known, to.clone());
        // Whom you took off yourself isn't news.
        let wanted = |one: &UserId| (self.aside.asked.as_ref()).is_none_or(|a| a.contains(one));
        let left = before.iter().filter(|one| !to.contains(one) && wanted(one));
        let gone: Vec<String> = left.map(|one| self.aside_name(*one)).collect();
        if to.is_empty() && self.aside.asked.as_ref().is_some_and(Vec::is_empty) {
            self.aside.asked = None;
        }
        if to.is_empty() && self.aside.asked.is_none() {
            // The chip goes, and with it the key that was waited for.
            self.aside.setting_key = false;
        }
        if !gone.is_empty() {
            let went = format!("{} can't be reached aside any more", words::listed(&gone));
            self.show_toast(went, None, cx);
        }
        // Said here: the chip has room only for who hears you.
        let refused = self.client.talking_aside().and_then(|yours| yours.refused);
        if refused != self.aside.refused {
            self.aside.refused.clone_from(&refused);
            if let Some(why) = refused {
                self.show_toast(why, None, cx);
            }
        }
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

    /// The same of `user`, for where they've a tile: all of it, and whom to in short.
    pub(crate) fn aside_on_tile(&self, user: UserId) -> Option<OnTile> {
        let room = self.client.voice_channel_of(user)?;
        let seats = self.client.voice_in(room);
        let state = seats.iter().find(|seat| seat.user_id == user)?;
        let all = self.aside_mark(state)?;
        let me = self.client.user_id();
        let whom = words::whom_to(state.aside.as_ref()?, me, |one| self.aside_name(one))?;
        Some(OnTile { all, whom })
    }

    /// The sign of it on `user`'s tile of `size`, `high` across: with whom to where there's
    /// room for a second name, and all of it under the pointer. `place` tells it from
    /// another tile's.
    pub(crate) fn render_aside_sign(
        &self,
        place: &'static str,
        user: UserId,
        size: TileSize,
        high: f32,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let OnTile { all, whom } = self.aside_on_tile(user)?;
        let named = size.width >= ROOM_FOR_WHOM;
        let sign = div()
            .id(SharedString::from(format!("aside-{place}-{user}")))
            .debug_selector(|| "aside-sign".into())
            .flex_none()
            .child(render_whom(
                named.then_some(whom),
                high,
                size.width * 0.4,
                &t,
            ))
            .tooltip(Tooltip::builder(all, t));
        Some(sign.into_any_element())
    }

    /// The sign of it where they've no tile, `size` across, with the words under the
    /// pointer. `place` tells it from the same person's sign elsewhere.
    pub(crate) fn aside_sign(
        &self,
        place: &str,
        state: &VoiceStateDto,
        size: f32,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let words = self.aside_mark(state)?;
        let id = format!("aside-{place}-{}", state.user_id);
        let sign = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .flex_none()
            .child(icon(Icon::TalkAside, size, t.colors.accent_text))
            .tooltip(Tooltip::builder(words, t));
        Some(sign.into_any_element())
    }

    /// Whether you should hear `user` in your call and can't.
    pub(crate) fn is_unheard(&self, user: UserId) -> bool {
        self.aside_call().is_some() && self.client.unheard().contains(&user)
    }
}

/// Tiles this wide have room for whom somebody talks aside to, beside their own name.
const ROOM_FOR_WHOM: f32 = 130.0;

/// What a tile says of someone who talks aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OnTile {
    /// "Talking aside to Bo and Eve".
    pub all: String,
    /// "Bo +1".
    pub whom: String,
}

/// The mark of talking aside, `high` across, and `whom` to, at most `wide`.
pub(crate) fn render_whom(whom: Option<String>, high: f32, wide: f32, t: &Theme) -> Div {
    let ink = t.colors.accent_text;
    let whom = whom.map(|whom| {
        div()
            .debug_selector(|| "aside-sign-whom".into())
            .max_w(px(wide))
            .truncate()
            .child(SharedString::from(whom))
    });
    div()
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .text_color(ink)
        .child(icon(Icon::TalkAside, high, ink))
        .children(whom)
}
