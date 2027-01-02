//! What you wrote under Ask or Plan stays that, whatever the agent offers meanwhile: also where you
//! pressed nothing and it was lit by itself. So the light doesn't move to Build while there's
//! something in the field. It holds until the words are sent or gone for good, or you press a way
//! yourself: over a form, the chat, another agent or channel in between, and a restart.

use std::collections::HashMap;

use gpui::App;
use yapp_client_core::{ChosenFor, ClientHandle};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::agent_offer::AgentWay;

use super::ways::narrows;
use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// For each channel's field the agents that it does no more for, each with the way.
#[derive(Default)]
pub(super) struct Begun(HashMap<ChannelId, Vec<(UserId, AgentWay)>>);

impl Begun {
    fn now(&self, channel: ChannelId) -> &[(UserId, AgentWay)] {
        self.0.get(&channel).map_or(&[], Vec::as_slice)
    }

    fn way(&self, channel: ChannelId, agent: UserId) -> Option<AgentWay> {
        let mut all = self.now(channel).iter();
        all.find(|(whose, _)| *whose == agent).map(|(_, way)| *way)
    }

    /// `channel` was opened: as it was left, in an earlier run too.
    fn recall(&mut self, channel: ChannelId, client: &ClientHandle) {
        self.0
            .entry(channel)
            .or_insert_with(|| client.begun_in(channel));
    }

    fn change(
        &mut self,
        channel: ChannelId,
        client: &ClientHandle,
        change: impl FnOnce(&mut Vec<(UserId, AgentWay)>),
    ) {
        self.recall(channel, client);
        let all = self.0.entry(channel).or_default();
        let before = all.clone();
        change(all);
        if *all != before {
            client.set_begun_in(channel, all);
        }
    }
}

impl Shell {
    /// What was chosen for `agent`, and no more than what's in the field was begun as.
    pub(super) fn meant_for(&self, agent: UserId) -> ChosenFor {
        let chosen = self.chosen_for(agent);
        let begun = self
            .channel
            .and_then(|here| self.ai_field.begun.way(here, agent));
        ChosenFor {
            way: begun.or(chosen.way),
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
        // The words wait under a form, or beside a recording.
        if self.holds_no_words() {
            return;
        }
        if self.has_nothing_to_ask(cx) {
            let begun = &mut self.ai_field.begun;
            return begun.change(channel, &self.client, Vec::clear);
        }
        let Some(agent) = self.asks_agent().map(|agent| agent.id) else {
            return;
        };
        if self.ai_field.begun.way(channel, agent).is_none()
            && let Some(way) = self.lit_for(agent)
        {
            self.begun_again(channel, &[(agent, way)]);
        }
    }

    /// Nothing is in the field, and nothing comes back to it: not by ⌘Z, and not from the notice
    /// with words that found no room in it.
    fn has_nothing_to_ask(&self, cx: &App) -> bool {
        let here = self.timeline_of(ComposeTarget::Channel);
        self.composer.is_blank(cx)
            && !self.composer.input.read(cx).has_history()
            && self.composer.model().attachments().is_empty()
            && self.draft_gif(ComposeTarget::Channel).is_none()
            && !(self.lost_edits.as_ref()).is_some_and(|lost| lost.has_words_of(here))
    }

    /// What's in `channel`'s field isn't held to anything for `agent` any more.
    pub(super) fn let_go(&mut self, channel: ChannelId, agent: UserId) {
        let begun = &mut self.ai_field.begun;
        begun.change(channel, &self.client, |all| {
            all.retain(|(whose, _)| *whose != agent);
        });
    }

    /// How the words that leave `channel`'s field are held, for if they come back.
    pub(crate) fn begun_in(&self, channel: ChannelId) -> Vec<(UserId, AgentWay)> {
        self.ai_field.begun.now(channel).to_vec()
    }

    /// Words that were `begun` so are in `channel`'s field. What was written there meanwhile does no
    /// more than that either.
    pub(crate) fn begun_again(&mut self, channel: ChannelId, begun: &[(UserId, AgentWay)]) {
        for &(agent, way) in begun.iter().filter(|(_, way)| narrows(Some(*way))) {
            let all = &mut self.ai_field.begun;
            all.change(channel, &self.client, |all| {
                match all.iter_mut().find(|(whose, _)| *whose == agent) {
                    Some(one) => one.1 = way,
                    None => all.push((agent, way)),
                }
            });
        }
    }
}
