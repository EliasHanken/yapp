//! Whom a channel's field asks: the agent it was turned to, until you choose another or go back
//! to the chat. Nothing else changes it, whoever connects, goes or is asked elsewhere: what you
//! began to write to one is never an order to another. If that one can't be asked when you send
//! it, it isn't sent.

use std::collections::HashMap;

use gpui::{App, Context, Window};
use yapp_client_core::ClientHandle;
use yapp_domain::ChannelId;
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::UserDto;

use crate::blocking::shown_name;
use crate::composer::ComposeTarget;
use crate::shell::Shell;
use crate::stop_agents::here::who_and_when;

/// Whom each channel's field asks, or asked before it went back to the chat.
#[derive(Default)]
pub(super) struct Whom(HashMap<ChannelId, Kept>);

struct Kept {
    agent: UserDto,
    on: bool,
}

impl Whom {
    pub(super) fn now(&self, channel: ChannelId) -> Option<&UserDto> {
        let kept = self.0.get(&channel).filter(|kept| kept.on);
        kept.map(|kept| &kept.agent)
    }

    pub(super) fn before(&self, channel: ChannelId) -> Option<&UserDto> {
        self.0.get(&channel).map(|kept| &kept.agent)
    }

    /// `channel` was opened: as it was left, in an earlier run too.
    pub(super) fn recall(&mut self, channel: ChannelId, client: &ClientHandle) {
        if !self.0.contains_key(&channel)
            && let Some(agent) = client.asks_in(channel)
        {
            self.0.insert(channel, Kept { agent, on: true });
        }
    }

    fn set(&mut self, channel: ChannelId, agent: UserDto, client: &ClientHandle) {
        client.set_asks_in(channel, Some(&agent));
        self.0.insert(channel, Kept { agent, on: true });
    }

    pub(super) fn back_to_chat(&mut self, channel: ChannelId, client: &ClientHandle) {
        client.set_asks_in(channel, None);
        if let Some(kept) = self.0.get_mut(&channel) {
            kept.on = false;
        }
    }
}

impl Shell {
    /// The agent that the open channel's field asks, whether it can be asked now or not.
    /// Nothing while the field is for the chat.
    pub(crate) fn asks_agent(&self) -> Option<&UserDto> {
        let asked = self.ai_field.whom.now(self.channel?)?;
        (!self.holds_no_words()).then_some(asked)
    }

    /// What's known of the agent that the field asks, if it's here.
    pub(super) fn asked_here(&self) -> Option<&AgentDto> {
        let asked = self.asks_agent()?.id;
        let here = self.agents_to_ask().into_iter();
        here.into_iter().find(|agent| agent.bot.id == asked)
    }

    /// Why the agent that the field asks can't be asked, as far as that's known: what's sent
    /// while nobody knows is still for that one.
    pub(crate) fn why_cant_ask(&self) -> Option<String> {
        let asked = self.asks_agent()?;
        let channel = self.channel?;
        let workspace = self.workspace_of(channel)?;
        self.agents_here.of(workspace)?;
        let known = self.channel_people.contains_key(&channel);
        let stopped = self.agents_here.stopped(workspace).is_some();
        if !known || (self.asked_here().is_some() && !stopped) {
            return None;
        }
        let name = shown_name(asked);
        if let Some(stopped) = self.agents_here.stopped(workspace) {
            return Some(who_and_when(stopped, self.client.user_id()));
        }
        let is_off = (self.agents_here.one(workspace, asked.id)).is_some_and(|agent| agent.off);
        Some(match is_off {
            true => format!("{name} is switched off"),
            false => format!("{name} doesn't read {} now", self.channel_as_said()),
        })
    }

    /// The field asks `agent` from now on.
    pub(super) fn ask_this_one(&mut self, agent: UserDto, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let says = format!("Asking {}", shown_name(&agent));
        self.ai_field.whom.set(channel, agent, &self.client);
        self.say(says, gpui::accesskit::Live::Polite, cx);
    }

    /// Whom to ask as the field is turned to AI: the one it asked before, else the one you
    /// asked last anywhere, else the first that's here.
    pub(super) fn whom_to_ask(&self) -> Option<UserDto> {
        let here = self.agents_to_ask();
        let find = |id| here.iter().find(|agent| Some(agent.bot.id) == id);
        let before = self.ai_field.whom.before(self.channel?);
        let agent = find(before.map(|agent| agent.id))
            .or_else(|| find(self.client.asked_last()))
            .or(here.first())?;
        Some(agent.bot.clone())
    }

    /// One was chosen in the menu: for this field, and the first choice where none was made.
    pub(super) fn chose_agent(
        &mut self,
        agent: UserDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (client, id) = (self.client.clone(), agent.id);
        self.voice_job(async move { client.set_asked_last(id).await }, cx);
        self.ask_this_one(agent, cx);
        self.focus_composer_of(ComposeTarget::Channel, window, cx);
    }

    /// Whether Escape is for the field: not while the keys are on something large beside it.
    pub(crate) fn escape_leaves_ai(&self, window: &Window, cx: &App) -> bool {
        !self.watching_large()
            || self.composer_focus.contains_focused(window, cx)
            || self.writing_somewhere(window, cx)
    }
}
