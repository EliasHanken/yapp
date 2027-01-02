//! What you wrote under Ask or Plan stays that, whatever the agent offers meanwhile: also where you
//! pressed nothing and it was lit by itself. So the light doesn't move to Build while there's
//! something in the field. It holds until that's sent or taken out, or you press a way yourself, and
//! over a restart and another channel too, as the draft does.

use std::collections::HashMap;

use gpui::App;
use yapp_client_core::{ChosenFor, ClientHandle};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::agent_offer::AgentWay;

use super::ways::narrows;
use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// For each channel's field the agent and the way, if it's held to one.
#[derive(Default)]
pub(super) struct Begun(HashMap<ChannelId, Option<(UserId, AgentWay)>>);

impl Begun {
    pub(super) fn now(&self, channel: ChannelId) -> Option<(UserId, AgentWay)> {
        self.0.get(&channel).copied().flatten()
    }

    /// `channel` was opened: as it was left, in an earlier run too.
    fn recall(&mut self, channel: ChannelId, client: &ClientHandle) {
        self.0
            .entry(channel)
            .or_insert_with(|| client.begun_in(channel));
    }

    fn set(
        &mut self,
        channel: ChannelId,
        begun: Option<(UserId, AgentWay)>,
        client: &ClientHandle,
    ) {
        self.recall(channel, client);
        if self.now(channel) != begun {
            client.set_begun_in(channel, begun);
            self.0.insert(channel, begun);
        }
    }
}

impl Shell {
    /// What was chosen for `agent`, and no more than what's in the field was begun as.
    pub(super) fn meant_for(&self, agent: UserId) -> ChosenFor {
        let chosen = self.chosen_for(agent);
        let begun = self.channel.and_then(|here| self.ai_field.begun.now(here));
        let begun = begun.filter(|(whose, _)| *whose == agent);
        ChosenFor {
            way: begun.map(|(_, way)| way).or(chosen.way),
            ..chosen
        }
    }

    /// Before each draw: what's in the field is held to what's lit over it, and an empty one to
    /// nothing.
    pub(super) fn settle_begun(&mut self, cx: &App) {
        let Some(channel) = self.channel else {
            return;
        };
        self.ai_field.begun.recall(channel, &self.client);
        if self.has_nothing_to_ask(cx) {
            return self.let_go(channel);
        }
        let Some(agent) = self.asks_agent().map(|agent| agent.id) else {
            return;
        };
        let begun = self.ai_field.begun.now(channel);
        if begun.is_some_and(|(whose, _)| whose == agent) {
            return;
        }
        if let Some(way) = self.lit_for(agent) {
            let begun = narrows(Some(way)).then_some((agent, way));
            self.ai_field.begun.set(channel, begun, &self.client);
        }
    }

    fn has_nothing_to_ask(&self, cx: &App) -> bool {
        self.composer.is_blank(cx)
            && self.composer.model().attachments().is_empty()
            && self.draft_gif(ComposeTarget::Channel).is_none()
    }

    /// What's in `channel`'s field from now on isn't held to anything.
    pub(super) fn let_go(&mut self, channel: ChannelId) {
        self.ai_field.begun.set(channel, None, &self.client);
    }

    /// How the words that leave `channel`'s field are held, for if they come back.
    pub(crate) fn begun_in(&self, channel: ChannelId) -> Option<(UserId, AgentWay)> {
        self.ai_field.begun.now(channel)
    }

    /// Words that were `begun` so are in `channel`'s field again. What was written there meanwhile does no
    /// more than it would have either.
    pub(crate) fn begun_again(&mut self, channel: ChannelId, begun: Option<(UserId, AgentWay)>) {
        if let Some((agent, way)) = begun
            && narrows(Some(way))
        {
            let begun = Some((agent, way));
            self.ai_field.begun.set(channel, begun, &self.client);
        }
    }
}
