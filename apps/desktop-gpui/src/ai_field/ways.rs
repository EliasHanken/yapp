//! How the agent does what you ask: Ask, Plan or Build, of those that it offers (`agents.ways.v1`,
//! ADR-0022, 18). Only for your own agent, in the channel where it takes orders.
//!
//! - **What's lit is what's sent,** beside the message and never in its words: the others in the
//!   channel don't get to know it.
//! - **It never does more than was lit.** What can't be sent with the choice isn't sent without it
//!   either ([`Shell::why_not_so`]).
//! - **It's kept for each agent** on this device.
//! - **What you wrote under Ask or Plan stays that** ([`super::begun`]).

use std::path::PathBuf;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _,
};
use yapp_client_core::{AgentChoice, ChosenFor, Speed};
use yapp_domain::{ChannelId, MessageId, UserId, mentions_bot};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::UserDto;

use super::speed::{self, Speeds};
use crate::blocking::shown_name;
use crate::composer::ComposeTarget;
use crate::draft_gif::DraftGif;
use crate::segmented::{low_segment, segmented_low};
use crate::shell::Shell;
use crate::ui::focus::keeps_focus;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// Each with its word, how wide that is, and what it does.
const WAYS: [(AgentWay, &str, f32, &str); 3] = [
    (
        AgentWay::Ask,
        "Ask",
        42.0,
        "Reads and answers. Nothing changes.",
    ),
    (
        AgentWay::Plan,
        "Plan",
        46.0,
        "Shows you the steps first. Nothing changes.",
    ),
    (
        AgentWay::Build,
        "Build",
        50.0,
        "Does it, and asks you when it matters.",
    ),
];

/// The one of `offered` that's lit when `chosen` was chosen last. Without a choice it's all that it
/// may do, as it always was. One that's gone never becomes more.
fn way_of(offered: &[AgentWay], chosen: Option<AgentWay>) -> Option<AgentWay> {
    let has = |way: &AgentWay| offered.contains(way);
    let known = || WAYS.iter().map(|way| way.0);
    (chosen.or(Some(AgentWay::Build)).filter(has)).or_else(|| known().find(|way| has(way)))
}

/// What's sent with an order to `agent`, by what was `chosen`.
pub(super) fn choice_of(agent: &AgentDto, chosen: &ChosenFor) -> AgentChoice {
    let speed = speed::pick(&Speeds::of(agent), chosen.speed.as_ref());
    let (model, effort) = speed.map_or((None, None), |pick| (pick.model, pick.effort));
    AgentChoice {
        way: way_of(&agent.ways, chosen.way),
        model,
        effort,
    }
}

/// With this way nothing is changed.
pub(super) fn narrows(way: Option<AgentWay>) -> bool {
    !matches!(way, None | Some(AgentWay::Build))
}

/// The order of which it was said that it goes as more than was chosen: sent again, it does. What was
/// chosen stays, and any change makes it another order.
#[derive(PartialEq)]
pub(super) struct Told {
    agent: UserId,
    channel: Option<ChannelId>,
    answers: Option<MessageId>,
    text: String,
    files: Vec<PathBuf>,
    gif: Option<DraftGif>,
}

/// What goes out of the field.
pub(crate) struct Sends {
    pub(crate) text: String,
    /// For the agent that it's an order to. Nothing in it for people.
    pub(crate) choice: AgentChoice,
}

impl From<String> for Sends {
    fn from(text: String) -> Self {
        Sends {
            text,
            choice: AgentChoice::default(),
        }
    }
}

impl Shell {
    /// Your `agent`, if it offers something to choose for what's asked in the open channel.
    pub(super) fn offer_of(&self, agent: UserId) -> Option<&AgentDto> {
        if !self.client.server_agents_ways() {
            return None;
        }
        let mut here = self.agents_to_ask().into_iter();
        let agent = here.find(|one| one.bot.id == agent)?;
        let offers = agent.channel == self.channel && way_of(&agent.ways, None).is_some();
        offers.then_some(agent)
    }

    pub(super) fn chosen_for(&self, agent: UserId) -> ChosenFor {
        let known = self.ai_field.chosen.get(&agent).cloned();
        known.unwrap_or_else(|| self.client.chosen_for(agent))
    }

    /// Before each draw: what was chosen for the one that's asked is at hand.
    pub(super) fn recall_chosen(&mut self, agent: UserId) {
        if !self.ai_field.chosen.contains_key(&agent) {
            let chosen = self.client.chosen_for(agent);
            self.ai_field.chosen.insert(agent, chosen);
        }
        // It can go as it was meant again.
        if self.ai_field.told.is_some() && self.can_narrow(agent) {
            self.ai_field.told = None;
        }
    }

    /// The way that's lit for `agent`.
    pub(super) fn lit_for(&self, agent: UserId) -> Option<AgentWay> {
        way_of(&self.offer_of(agent)?.ways, self.meant_for(agent).way)
    }

    /// Whether `agent` offers to do no more than was chosen.
    fn can_narrow(&self, agent: UserId) -> bool {
        narrows(self.lit_for(agent))
    }

    /// Something else is chosen for the agent that the field asks.
    pub(super) fn choose(&mut self, change: impl FnOnce(&mut ChosenFor), cx: &mut Context<Self>) {
        let Some(agent) = self.asks_agent().map(|agent| agent.id) else {
            return;
        };
        let mut chosen = self.chosen_for(agent);
        change(&mut chosen);
        self.ai_field.told = None;
        self.client.set_chosen_for(agent, &chosen);
        self.ai_field.chosen.insert(agent, chosen);
        // You're at the next one: the line says what this does, and no longer how the last one ended.
        self.ai_field.followed.goes_on();
        cx.notify();
    }

    pub(crate) fn choose_way(&mut self, way: AgentWay, cx: &mut Context<Self>) {
        let asked = self.asks_agent().map(|agent| agent.id);
        if let Some((channel, agent)) = self.channel.zip(asked) {
            self.let_go(channel, agent);
        }
        self.choose(|chosen| chosen.way = Some(way), cx);
        if let Some(says) = self.what_it_does() {
            self.say(says, gpui::accesskit::Live::Polite, cx);
        }
    }

    /// `text` as an order to the agent that the field asks, with what's lit, or why it isn't sent. One
    /// that was to be an Ask or a Plan goes as more only once that was said for this very order.
    pub(super) fn ordered(&mut self, text: String) -> Result<Sends, String> {
        let Some(agent) = self.asks_agent().cloned() else {
            return Ok(text.into());
        };
        let told = self.ai_field.told.take();
        if let Some(why) = self.why_not_so(&text) {
            return Err(why);
        }
        let meant = self.meant_for(agent.id);
        let offer = self.offer_of(agent.id);
        let choice = offer.map_or_else(AgentChoice::default, |offer| choice_of(offer, &meant));
        let sends = Sends {
            text: super::order(&agent.username, &text),
            choice,
        };
        let goes_as_more = narrows(meant.way) && !narrows(sends.choice.way);
        let files = self.composer.model().attachments().iter();
        let now = Told {
            agent: agent.id,
            channel: self.channel,
            answers: self.composer.replying_to().map(|to| to.message.id),
            text,
            files: files.map(|file| file.path.clone()).collect(),
            gif: self.draft_gif(ComposeTarget::Channel).cloned(),
        };
        if !goes_as_more || told.as_ref() == Some(&now) {
            return Ok(sends);
        }
        let name = shown_name(&agent);
        // Nobody knows yet what there is to choose.
        let Some(here) = self.asked_here() else {
            return Err(format!(
                "what {name} offers isn't known yet. Try again in a moment"
            ));
        };
        let why = match here.channel.is_some() && here.channel != self.channel {
            true => format!(
                "{name} takes no orders in {}, as far as YAPP knows. If it does, it may change things",
                self.channel_as_said()
            ),
            false => {
                let way = WAYS.iter().find(|way| Some(way.0) == meant.way);
                let way = way.map_or("this", |way| way.1);
                format!("{name} doesn't offer {way} now, so it may change things")
            }
        };
        self.ai_field.told = Some(now);
        Err(format!("{why}. Send it again if that's fine"))
    }

    /// The one that the order `text` in `channel` is to, and its words as you wrote them.
    pub(crate) fn order_to<'a>(
        &self,
        channel: ChannelId,
        text: &'a str,
    ) -> Option<(UserDto, &'a str)> {
        let all = self.agents_here.of(self.workspace_of(channel)?)?;
        all.iter().find_map(|agent| {
            let words = super::written(&agent.bot.username, text);
            (words != text).then(|| (agent.bot.clone(), words))
        })
    }

    /// An order to `agent` is back in the field of `channel`: that asks the same one again, with the
    /// `choice` that it was sent with.
    pub(crate) fn choice_comes_back(
        &mut self,
        channel: ChannelId,
        agent: UserDto,
        choice: AgentChoice,
        cx: &mut Context<Self>,
    ) {
        let AgentChoice { way, model, effort } = choice;
        let speed = model.map(|id| Speed::Model { id, effort });
        let before = self.chosen_for(agent.id);
        let chosen = ChosenFor {
            way: way.or(before.way),
            speed: speed.or(before.speed),
        };
        self.client.set_chosen_for(agent.id, &chosen);
        self.ai_field.chosen.insert(agent.id, chosen);
        if let Some(way) = way {
            self.begun_again(channel, &[(agent.id, way)]);
        }
        self.ai_field.whom.set(channel, agent, &self.client);
        cx.notify();
    }

    /// Why `text` can't go with what's lit, if it can't: the server takes a choice for one agent
    /// alone, and only with words.
    pub(super) fn why_not_so(&self, text: &str) -> Option<String> {
        let asked = self.offer_of(self.asks_agent()?.id)?;
        let here = ComposeTarget::Channel;
        let gif = (self.timeline_of(here)).is_some_and(|t| self.draft_gifs.get(t).is_some());
        let name = shown_name(&asked.bot);
        if gif {
            return Some(format!("{name} can't see GIFs. Take it out"));
        }
        let answered = self.composer.replying_to().map(|to| to.message.id);
        let rows = self.list.iter().flat_map(|list| list.loaded_rows());
        let answered = answered.and_then(|id| rows.into_iter().find(|row| row.id == Some(id)));
        let answered = answered.map(|row| row.author.id);
        let all = self.agents_here.of(self.workspace_of(self.channel?)?)?;
        let other = all.iter().map(|agent| &agent.bot).find(|one| {
            one.id != asked.bot.id
                && (Some(one.id) == answered || mentions_bot(text, &one.username))
        })?;
        let other = shown_name(other);
        Some(format!(
            "{name} and {other} can't be asked in one message. Ask one of them"
        ))
    }

    /// What the one that's lit does, in words.
    pub(super) fn what_it_does(&self) -> Option<String> {
        let agent = self.offer_of(self.asks_agent()?.id)?;
        let lit = self.lit_for(agent.bot.id)?;
        let (_, word, _, does) = WAYS.iter().find(|way| way.0 == lit)?;
        Some(format!("{word}: {does}"))
    }

    /// Ask, Plan and Build of `agent`, if there's more than one of them.
    pub(super) fn render_ways(&self, agent: UserId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let offer = self.offer_of(agent)?;
        let lit = self.lit_for(agent)?;
        // On its way back to the chat there's nothing to press.
        let asks = self.asks_agent().is_some();
        let offered = WAYS.iter().filter(|way| offer.ways.contains(&way.0));
        let all: Vec<_> = offered
            .map(|&(way, word, wide, does)| {
                let id = format!("way-{}", word.to_lowercase());
                low_segment(
                    gpui::SharedString::from(id.clone()),
                    word,
                    wide,
                    way == lit,
                    &t,
                )
                .debug_selector(move || id)
                .aria_description(does)
                .tab_stop(asks)
                .map(keeps_focus)
                .tip(Tooltip::builder(does, t))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_way(way, cx)))
            })
            .collect();
        let strip = segmented_low("ways", "What it does", &t).flex_none();
        (all.len() > 1).then(|| strip.children(all).into_any_element())
    }

    /// Why what's written so far can't be asked this way.
    pub(super) fn why_not_as_written(&self, cx: &App) -> Option<String> {
        self.why_not_so(&self.composer.draft_text(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentWay::{Ask, Build, Plan, Unknown};

    #[test]
    fn one_thats_gone_never_becomes_more() {
        for (offered, chosen, lit) in [
            (&[Ask, Plan, Build][..], None, Some(Build)),
            (&[Ask, Plan, Build], Some(Plan), Some(Plan)),
            (&[Ask, Plan], None, Some(Ask)),
            (&[Ask, Plan], Some(Build), Some(Ask)),
            (&[Ask, Build], Some(Plan), Some(Ask)),
            (&[Ask, Plan, Build], Some(Unknown), Some(Ask)),
            (&[Unknown], None, None),
            (&[], Some(Ask), None),
        ] {
            assert_eq!(way_of(offered, chosen), lit, "{offered:?} {chosen:?}");
        }
    }
}
