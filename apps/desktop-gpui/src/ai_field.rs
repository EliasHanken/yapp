//! The channel's message field, asking an agent: Chat and AI are one field, which grows from
//! one into the other and back (`docs/design/motion.md`), with a [`light`] round its edge while
//! it asks.
//!
//! - **What it offers is what works.** Of agents it's yours that read the open channel, as an
//!   agent takes orders from its owner alone (ADR-0022, 4). Where there's none the field is as it
//!   always was.
//! - **What it sends is your message**, in the channel, and begins with the agent's name: that is
//!   what makes it an order. So it says that everyone there sees it.
//! - **What you wrote is the same text in both**, so nothing is lost as you go from one to the
//!   other. Which of them a channel has, and [`whom`] it asks, stays as you left it.
//! - **What both have stays where it is**: +, Chat and AI, and the round button (`composer/shape.rs`).
//!   The agent's pill comes on top and what's known before you ask goes round it ([`layout`]).
//!   While the agent works and nothing is written, the button is [`stop`].
//!
//! An agent doesn't read threads, and a command, a form or a voice message isn't an order. There
//! the field is for the chat.

mod begun;
mod build_it;
mod layout;
mod light;
#[cfg(any(test, feature = "drawing-bench"))]
pub(crate) mod made_up;
mod menu;
mod mood;
mod sent;
mod speed;
mod step_in;
mod stop;
#[cfg(test)]
mod tests;
mod trip;
mod ways;
mod whom;

pub(crate) use layout::PILLS;
pub(crate) use mood::JobEnd;
pub(crate) use stop::ROUND;
pub(crate) use ways::Sends;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ChosenFor;
use yapp_domain::{ChannelId, MessageId, UserId, mentions_bot};
use yapp_protocol::agents::AgentDto;

use crate::agent_word::{self, Whose};
use crate::ball::{Pattern, State, ball};
use crate::blocking::shown_name;
use crate::composer::ComposeTarget;
use crate::segmented::{low_segment, segmented_low};
use crate::shell::Shell;
use crate::ui::focus::keeps_focus;
use crate::ui::menu::ContextMenu;
use crate::ui::tooltip::{Tips as _, Tooltip};
#[cfg(feature = "drawing-bench")]
pub(crate) use light::tint_of;
pub(crate) use light::{Told, light};
use mood::Mood;
pub(crate) use trip::Trip;

/// An agent's ball in the field, and in the menu of them.
const BALL: f32 = 20.0;

pub(crate) struct AiField {
    /// Whom each channel's field asks.
    whom: whom::Whom,
    /// Whom to ask.
    menu: ContextMenu<()>,
    /// Your agents at work here whose work wasn't in sight as it was drawn last.
    out_of_sight: HashSet<UserId>,
    /// How fast it is.
    speeds: ContextMenu<()>,
    /// What you chose for each of your agents.
    chosen: HashMap<UserId, ChosenFor>,
    /// Which fields do no more than what's in them was begun as.
    begun: begun::Begun,
    /// What you may send again though it goes as more than you chose.
    told: Option<ways::Told>,
    /// Plans you said yes to just now.
    building: HashSet<MessageId>,
    /// Where the ball of whoever is asked is.
    seat: trip::Seat,
    sent: sent::Sent,
    /// The round button is held down, since this press.
    held: stop::Held,
    /// When it turned to AI.
    turned: Option<Instant>,
    /// Whom you told to stop.
    stops: stop::Stops,
    /// Whether the one that's asked just got done.
    followed: mood::Followed,
    /// Where its pill is, for the light that comes from there.
    home: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// You last wrote something while it asked, and last pressed any key.
    typed: Option<Instant>,
    you: Option<Instant>,
    /// The channel and the agent that the empty field's words are for.
    said: (Option<ChannelId>, Option<UserId>),
    /// Whoever is asked is at work for as long as it's measured.
    #[cfg(feature = "drawing-bench")]
    pub(crate) works_on: bool,
}

impl AiField {
    pub(crate) fn new(cx: &mut App) -> Self {
        AiField {
            whom: whom::Whom::default(),
            menu: ContextMenu::new(cx),
            out_of_sight: HashSet::new(),
            speeds: ContextMenu::new(cx),
            chosen: HashMap::new(),
            begun: Default::default(),
            told: None,
            building: HashSet::new(),
            seat: trip::Seat::default(),
            sent: Default::default(),
            held: Default::default(),
            turned: None,
            stops: Default::default(),
            followed: Default::default(),
            home: Rc::default(),
            typed: None,
            you: None,
            said: (None, None),
            #[cfg(feature = "drawing-bench")]
            works_on: false,
        }
    }
}

/// `text` as an order to the agent `username`: it's named in it.
fn order(username: &str, text: &str) -> String {
    if mentions_bot(text, username) {
        return text.to_owned();
    }
    // A quote, a list or code is one only where a line begins.
    let begins_a_block = text.starts_with(['>', '`', '-', '*', '#', '+', '~']);
    let then = if begins_a_block { '\n' } else { ' ' };
    format!("@{username}{then}{text}")
}

/// What was written, of an [`order`].
fn written<'a>(username: &str, order: &'a str) -> &'a str {
    let rest = order
        .strip_prefix('@')
        .and_then(|o| o.strip_prefix(username));
    let text = rest.and_then(|rest| rest.strip_prefix([' ', '\n']));
    text.unwrap_or(order)
}

impl Shell {
    /// Your agents that read the open channel, those that are connected first.
    fn agents_to_ask(&self) -> Vec<&AgentDto> {
        let found = || {
            let channel = self.channel.filter(|_| self.forum.is_none())?;
            let readers = self.channel_people.get(&channel)?;
            let all = self.agents_here.of(self.workspace_of(channel)?)?;
            let me = self.client.user_id();
            let yours = all.iter().filter(|agent| agent.owner.id == me);
            let reads =
                |agent: &&AgentDto| !agent.off && readers.iter().any(|one| one.id == agent.bot.id);
            Some(yours.filter(reads).collect::<Vec<_>>())
        };
        let mut agents = found().unwrap_or_default();
        agents.sort_by_key(|agent| !agent.connected);
        agents
    }

    /// Whether what's in the field is something else than words to send.
    fn holds_no_words(&self) -> bool {
        let here = ComposeTarget::Channel;
        let voice = (self.timeline_of(here)).is_some_and(|t| self.voice_message_ready(t));
        voice || self.is_recording() || self.has_form(here) || self.composer.command().is_some()
    }

    /// Whether the field has Chat and AI to choose from.
    pub(crate) fn offers_ai(&self) -> bool {
        self.asks_agent().is_some() || (!self.holds_no_words() && !self.agents_to_ask().is_empty())
    }

    /// `text` as `target`'s field sends it, or why it can't.
    pub(crate) fn as_sent(
        &mut self,
        target: ComposeTarget,
        text: String,
        files: bool,
    ) -> Result<Sends, String> {
        let to = self
            .asks_agent()
            .filter(|_| target == ComposeTarget::Channel);
        match to {
            Some(_) if files || !text.trim().is_empty() => match self.why_cant_ask() {
                Some(why) => Err(why),
                None => self.ordered(text),
            },
            _ => Ok(text.into()),
        }
    }

    /// What `order`, which `target`'s field sends, has before the words that were written.
    pub(crate) fn put_before(
        &self,
        target: ComposeTarget,
        order: &str,
        cx: &App,
    ) -> Option<SharedString> {
        let agent = (self.asks_agent()).filter(|_| target == ComposeTarget::Channel)?;
        let typed = self.composer.draft_text(cx);
        let before = order.strip_suffix(typed.trim())?;
        let names_it = before == format!("@{} ", agent.username);
        names_it.then(|| SharedString::from(before.to_owned()))
    }

    /// `text`, which was taken back, as it was written.
    pub(crate) fn as_written<'a>(&self, text: &'a str) -> &'a str {
        match self.asks_agent() {
            Some(agent) => written(&agent.username, text),
            None => text,
        }
    }

    /// ⌘J: from the chat to AI, or back.
    pub(crate) fn toggle_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.box_takes_keys(ComposeTarget::Channel) {
            return;
        }
        self.close_actions(window, cx);
        self.writing_in = ComposeTarget::Channel;
        self.bring_writing_back(window, cx);
        let asks = self.asks_agent().is_some();
        self.turn_to_ai(!asks, window, cx);
    }

    /// "Ask an agent" was picked in a list: the field does, if it didn't already.
    pub(crate) fn ask_an_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.asks_agent() {
            Some(_) => self.focus_composer_of(ComposeTarget::Channel, window, cx),
            None => self.toggle_ai(window, cx),
        }
    }

    /// The field of the open channel is for AI, or for the chat again. The keys are in it.
    pub(crate) fn turn_to_ai(&mut self, ai: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        self.look_at_agents(cx);
        if ai && let Some(why) = self.why_no_ai() {
            return self.show_toast(why, None, cx);
        }
        if ai && self.asks_agent().is_none() {
            let Some(agent) = self.whom_to_ask() else {
                return;
            };
            let now = cx.background_executor().now();
            self.ai_field.turned = (!cx.reduce_motion()).then_some(now);
            self.ask_this_one(agent, cx);
        } else if !ai {
            if self.asks_agent().is_some() {
                self.say("Writing to people", gpui::accesskit::Live::Polite, cx);
            }
            self.ai_field.told = None;
            self.ai_field.whom.back_to_chat(channel, &self.client);
            self.let_go(channel);
            self.close_ai_menus();
        }
        self.composer.stays_open = true;
        self.writing_in = ComposeTarget::Channel;
        self.focus_composer_of(ComposeTarget::Channel, window, cx);
        cx.notify();
    }

    /// Why no agent can be asked here, if none can.
    fn why_no_ai(&self) -> Option<String> {
        if self.holds_no_words() {
            return Some("Send or cancel what's in the message field first".to_owned());
        }
        if !self.agents_to_ask().is_empty() {
            return None;
        }
        Some(match self.client.server_has_agents() {
            true => format!("None of your agents reads {}", self.channel_as_said()),
            false => "This server has no agents".to_owned(),
        })
    }

    /// The open channel, in the middle of a sentence.
    fn channel_as_said(&self) -> String {
        match self.current_channel() {
            Some(channel) if self.client.room(channel.id).is_none() => format!("#{}", channel.name),
            Some(channel) => channel.name.clone(),
            None => self.current_title(),
        }
    }

    /// Another channel is open: its field is as it was left, at once.
    pub(crate) fn ai_field_elsewhere(&mut self, cx: &mut Context<Self>) {
        self.ai_field.turned = None;
        self.ai_field.told = None;
        self.ai_field.sent.forget();
        self.close_ai_menus();
        if let Some(channel) = self.channel {
            self.ai_field.whom.recall(channel, &self.client);
        }
        self.look_at_agents(cx);
    }

    fn close_ai_menus(&mut self) {
        self.ai_field.menu.dismiss();
        self.ai_field.speeds.dismiss();
    }

    /// Before each draw: a closed menu gives the keys back, and the empty field says whom it's
    /// for.
    pub(crate) fn settle_ai_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.asks_agent().map(|agent| agent.id);
        match asked {
            Some(agent) => self.recall_chosen(agent),
            None => self.close_ai_menus(),
        }
        self.settle_begun(cx);
        self.follow_asked(cx);
        self.settle_stops();
        self.ai_field.menu.settle(window, cx);
        self.ai_field.speeds.settle(window, cx);
        let now = (self.channel, asked);
        if self.ai_field.said != now && !self.has_form(ComposeTarget::Channel) {
            let is_here = self.ai_field.said.0 == now.0;
            self.ai_field.said = now;
            let says = self.placeholder_in(ComposeTarget::Channel);
            (self.composer.input).update(cx, |input, cx| {
                input.set_placeholder(says, cx);
                if is_here {
                    input.placeholder_comes(cx);
                }
            });
        }
    }

    /// What the empty field says while it asks an agent.
    pub(crate) fn ai_placeholder(&self) -> Option<String> {
        let agent = self.asks_agent()?;
        Some(format!("Ask {} anything", shown_name(agent)))
    }

    /// Chat and AI, the one it is lit.
    pub(crate) fn render_chat_or_ai(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let asks = self.asks_agent().is_some();
        let choice = |id: &'static str, label: &'static str, ai: bool, cx: &mut Context<Self>| {
            let wide = if ai { 36.0 } else { 46.0 };
            low_segment(id, label, wide, asks == ai, &t)
                .debug_selector(move || id.to_owned())
                // With the keys on it the resting field would open under the press.
                .map(keeps_focus)
                .tip(Tooltip::with_keys(
                    if ai {
                        "Ask an agent"
                    } else {
                        "Write to people"
                    },
                    Some(crate::keys::ASK_AI.shown()),
                    t,
                ))
                .on_click(cx.listener(move |this, _, window, cx| this.turn_to_ai(ai, window, cx)))
        };
        segmented_low("chat-or-ai", "Who it's for", &t)
            .flex_none()
            .child(choice("field-chat", "Chat", false, cx))
            .child(choice("field-ai", "AI", true, cx))
            .into_any_element()
    }

    /// The ball of `agent`, which does what it does in this channel.
    fn agents_ball(&self, place: &str, bot: UserId, side: f32) -> AnyElement {
        let is_done = self.asked_mood() == Mood::Done
            && self.asks_agent().is_some_and(|asked| asked.id == bot);
        let rests = if is_done { State::Done } else { State::Idle };
        let state = self.agent_does(bot).map_or(rests, |does| does.0);
        let id = SharedString::from(format!("{place}-{bot}"));
        ball(id, Pattern::of(bot), Some(state), side, &self.theme.colors).into_any_element()
    }

    /// Whether `user` is an agent of yours that reads the open channel.
    pub(crate) fn is_your_agent(&self, user: UserId) -> bool {
        (self.agents_to_ask().iter()).any(|agent| agent.bot.id == user)
    }

    /// Your agents that do something in this channel, each as its ball, its name and what. Of the
    /// one that the field asks its own line says it, and of one whose work is in sight that does.
    pub(crate) fn render_agents_at_work(&self) -> Vec<AnyElement> {
        let c = self.theme.colors;
        let line = |agent: &AgentDto| {
            let (_, does) = self.agent_does(agent.bot.id)?;
            let name = shown_name(&agent.bot).to_owned();
            let line = div()
                .id(SharedString::from(format!("at-work-{}", agent.bot.id)))
                .role(Role::Label)
                .aria_value(SharedString::from(format!("{name}: {does}")))
                .flex_none()
                .max_w(px(300.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(self.agents_ball("at-work", agent.bot.id, BALL))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_none().text_color(c.muted).child(does));
            Some(line.into_any_element())
        };
        let asked = self.asks_agent().map(|agent| agent.id);
        let others = self.agents_to_ask().into_iter();
        let others = others.filter(|agent| {
            let id = agent.bot.id;
            Some(id) != asked && self.ai_field.out_of_sight.contains(&id)
        });
        others.filter_map(line).collect()
    }

    /// Before each draw: once it's done, whose work can't be seen in it is known.
    pub(crate) fn settle_at_work(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.forget_works_in_sight();
        cx.defer_in(window, |this, _, cx| {
            let works = this.agents_to_ask().into_iter().map(|agent| agent.bot.id);
            let works = works.filter(|agent| this.agent_does(*agent).is_some());
            // Of the job that the line would speak of.
            let job = |agent| {
                this.client
                    .agent_doing(this.channel?, agent)
                    .first()
                    .map(|one| one.order)
            };
            let out: HashSet<UserId> = works
                .filter(|agent| !this.is_work_in_sight(*agent, job(*agent)))
                .collect();
            if this.ai_field.out_of_sight != out {
                this.ai_field.out_of_sight = out;
                cx.notify();
            }
        });
    }

    /// What `agent` does in this channel, as its ball shows it and in words: for the job it was
    /// asked first. One that says nothing of it shows itself as typing from its owner's word
    /// until its answer, and is just working.
    fn agent_does(&self, agent: UserId) -> Option<(State, SharedString)> {
        #[cfg(feature = "drawing-bench")]
        if self.ai_field.works_on {
            return Some((State::Working, "Working".into()));
        }
        let channel = self.channel?;
        match self.client.agent_doing(channel, agent).first() {
            Some(doing) => {
                let word = agent_word::word(doing, Whose::Yours);
                Some((agent_word::state(doing, Whose::Yours), word.into()))
            }
            None => (self.client.typing_in(channel).contains(&agent))
                .then(|| (State::Working, "Working".into())),
        }
    }

    /// What the light round the field is told, on a `dark` ground.
    pub(crate) fn told_light(&self, dark: bool, cx: &App) -> Told {
        let asked = self.asks_agent();
        let whose = asked.or_else(|| self.ai_field.whom.before(self.channel?));
        Told {
            dark,
            lit: asked.is_some(),
            mood: self.asked_mood(),
            tint: whose.map_or(0, |agent| light::tint_of(agent.id)),
            home: self.ai_field.home.clone(),
            caret: self.composer.input.read(cx).caret_at(),
            typed: self.ai_field.typed,
            you: self.ai_field.you,
        }
    }
}
