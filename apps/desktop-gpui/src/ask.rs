//! Asking a bot aloud in a call: you hold a key and speak, this computer makes text of it, and the
//! text goes as your message (`yapp_client_core::ask`).
//!
//! - **The chip** is in your call's box where there's a bot to ask ([`chip`]): whom, how, or why it
//!   can't be. It's a button to hold, as talking aside's is, and by Enter until Enter again.
//! - **The card** shows your words as they come and, once you let go, what will be sent, for as
//!   long as it can be taken back ([`card`]).
//! - **The key** is yours to set, on this device ([`key`]). As long as it's down, or what else holds
//!   it, the call doesn't hear you, whatever became of what you said; the chip says so.
//! - **Everyone else** sees whom you ask on your tile and in the lists ([`Shell::ask_sign`]).

mod card;
mod chip;
mod key;
#[cfg(test)]
mod tests;
mod words;

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div,
};
use yapp_client_core::ask::AskEnd;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::{UserDto, VoiceStateDto};

use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::ui::menu::ContextMenu;
use crate::ui::tooltip::Tooltip;
use crate::voice::CallBox;
pub(crate) use words::{Owner, ToAsk};

/// What the app keeps of asking between draws.
pub(crate) struct Asks {
    /// The call it's in, as last looked at.
    call: Option<ChannelId>,
    /// The bots that read that call's chat, yours first.
    whom: Vec<ToAsk>,
    /// Which look at them was the last: an answer to one before it is old news.
    look: u64,
    holds: key::Holds,
    /// How you were told that the call doesn't hear you, since it doesn't.
    told: key::Told,
    /// The next key pressed is the one to hold from now on.
    setting_key: bool,
    /// The chip's menu.
    pub(crate) menu: ContextMenu<CallBox>,
    /// Where the card's words are scrolled to.
    words: ScrollHandle,
    /// They wait for you to send them, as last drawn.
    by_hand: bool,
    _keys: Subscription,
}

impl Asks {
    pub(crate) fn new(window: &Window, cx: &mut Context<Shell>) -> Self {
        Asks {
            call: None,
            whom: Vec::new(),
            look: 0,
            holds: key::Holds::default(),
            told: key::Told::default(),
            setting_key: false,
            menu: ContextMenu::new(cx),
            words: ScrollHandle::new(),
            by_hand: false,
            _keys: key::listen(window, cx),
        }
    }
}

/// Those of `readers` to ask, with what `agents` says of them: your agents, other bots, and then
/// the agents of others, which take no orders from you.
fn to_ask(readers: Vec<UserDto>, agents: Vec<AgentDto>, me: UserId) -> Vec<ToAsk> {
    let agents: HashMap<UserId, AgentDto> =
        (agents.into_iter().map(|agent| (agent.bot.id, agent))).collect();
    let bots = readers.into_iter().filter(|one| one.bot);
    let mut whom: Vec<ToAsk> = bots
        .map(|bot| match agents.get(&bot.id) {
            None => ToAsk {
                bot,
                of: None,
                there: true,
            },
            Some(agent) => ToAsk {
                bot,
                of: Some(match agent.owner.id == me {
                    true => Owner::You,
                    false => Owner::Other(shown_name(&agent.owner).to_owned()),
                }),
                there: agent.connected && !agent.off,
            },
        })
        .collect();
    whom.sort_by_key(|one| match one.of {
        Some(Owner::You) => (0, !one.there),
        None => (1, false),
        Some(Owner::Other(_)) => (2, !one.there),
    });
    whom
}

impl Shell {
    /// Whom you'd ask in your call: the one you asked last, if it's there, else the first.
    fn asks_whom(&self) -> Option<&ToAsk> {
        let here = self.client.voice_here()?;
        if self.ask.call != Some(here) {
            return None;
        }
        let whom = &self.ask.whom;
        let last = self.client.asked_last();
        let last = whom.iter().find(|one| Some(one.bot.id) == last);
        last.or_else(|| whom.first())
    }

    fn ask_name(&self, bot: UserId) -> String {
        shown_name(&self.person_in_call(bot)).to_owned()
    }

    /// You may be in another call than before.
    pub(crate) fn follow_ask_call(&mut self, cx: &mut Context<Self>) {
        let now = self.client.voice_here();
        if std::mem::replace(&mut self.ask.call, now) == now {
            return;
        }
        self.ask.whom.clear();
        self.ask.menu.dismiss();
        self.ask.look += 1;
        self.ask.setting_key = false;
        // What holds it holds it still: the next call hears nothing of you either.
        self.stop_asking_aloud();
        self.mind_unseen(self.window_active, cx);
        if now.is_some() {
            self.look_at_speech(cx);
            self.look_whom_to_ask(cx);
        }
    }

    /// Look again whether this computer can make text of speech. It asks nobody anything.
    fn look_at_speech(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let look = async move {
            client.look_at_speech().await;
            Ok(())
        };
        self.voice_job(look, cx);
    }

    /// Look again who reads your call's chat.
    fn look_whom_to_ask(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(call) = self.ask.call else {
            return;
        };
        self.ask.look += 1;
        let look = self.ask.look;
        let (client, workspace) = (self.client.clone(), self.workspace_of(call));
        let me = client.user_id();
        let job = self.rt.spawn(async move {
            let readers = client.channel_members(call).await?;
            // An older server has none, and in a conversation outside one there's no list.
            let agents = match workspace {
                Some(workspace) => client.agents(workspace).await.unwrap_or_default(),
                None => Vec::new(),
            };
            Ok::<_, yapp_client_core::ClientError>(to_ask(readers, agents, me))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(whom)) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.ask.look == look {
                    this.ask.whom = whom;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The rooms changed, and with them maybe who reads one. Where there's a bot to ask already, the
    /// chip's menu looks.
    pub(crate) fn look_for_the_first_to_ask(&mut self, cx: &mut Context<Self>) {
        if self.ask.whom.is_empty() && self.ask.call.is_some() {
            self.look_whom_to_ask(cx);
        }
    }

    /// Before each draw: a closed menu gives the keys back.
    pub(crate) fn settle_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The settings opened over it or closed with it in them, or the box there is in short now.
        let now = self.box_in_use(window);
        if self.ask.menu.target().is_some_and(|place| *place != now) {
            self.ask.menu.dismiss();
        }
        self.ask.menu.settle(window, cx);
    }

    /// It's over ([`yapp_client_core::ClientEvent::AskEnded`]).
    pub(crate) fn ask_ended(&mut self, end: &AskEnd, cx: &mut Context<Self>) {
        match end {
            AskEnd::Sent => {
                let call = self.ask.call.filter(|call| self.channel != Some(*call));
                if let Some(call) = call {
                    let sent = format!("Sent in {}", self.call_name(call));
                    self.show_toast(sent, None, cx);
                }
            }
            AskEnd::Nothing => {
                let nothing = "Nothing was understood. Hold it for as long as you speak.";
                self.show_toast(nothing, None, cx);
            }
            AskEnd::Failed(why) => self.show_toast(why.clone(), None, cx),
            AskEnd::ThrownAway => {}
        }
        cx.notify();
    }

    /// Whom `state`'s person speaks to instead of the call, in words.
    pub(crate) fn ask_mark(&self, state: &VoiceStateDto) -> Option<String> {
        let bot = state.asking?;
        Some(format!("Asking {}", self.ask_name(bot)))
    }

    /// The sign of it, `size` across, with the words under the pointer. `place` tells it from the
    /// same person's sign elsewhere.
    pub(crate) fn ask_sign(
        &self,
        place: &str,
        state: &VoiceStateDto,
        size: f32,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let words = self.ask_mark(state)?;
        let id = format!("ask-{place}-{}", state.user_id);
        let sign = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .flex_none()
            .child(icon(Icon::Actions, size, t.colors.accent_text))
            .tooltip(Tooltip::builder(words, t));
        Some(sign.into_any_element())
    }

    /// [`Self::ask_sign`] on `user`'s tile.
    pub(crate) fn ask_sign_on_tile(
        &self,
        place: &str,
        user: UserId,
        size: f32,
    ) -> Option<AnyElement> {
        let seats = self.client.voice_in(self.client.voice_channel_of(user)?);
        let state = seats.iter().find(|seat| seat.user_id == user)?;
        self.ask_sign(place, state, size)
    }

    /// `whom` are there to be asked in the call you're in, for tests and pictures.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) fn pretend_to_ask(&mut self, whom: Vec<ToAsk>) {
        self.ask.call = self.client.voice_here();
        self.ask.look += 1;
        self.ask.whom = whom;
    }
}
