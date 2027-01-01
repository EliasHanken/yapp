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
//!
//! An agent doesn't read threads, and a command, a form or a voice message isn't an order. There
//! the field is for the chat.

mod light;
#[cfg(any(test, feature = "drawing-bench"))]
pub(crate) mod made_up;
#[cfg(test)]
mod tests;
mod whom;

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::agent_doing::AgentDoing;
use yapp_domain::{ChannelId, UserId, WorkspaceId, mentions_bot};
use yapp_protocol::agent_doing::{AgentDoingKind, MOST_HELPERS};
use yapp_protocol::agents::AgentDto;

use crate::ball::{Pattern, State, ball};
use crate::blocking::shown_name;
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::motion::{self, Moving};
use crate::segmented::{segment, segmented};
use crate::shell::Shell;
use crate::ui::focus::{keeps_focus, reachable};
use crate::ui::menu::{ContextMenu, Edge, Menu, MenuEvent, MenuItem};
use crate::ui::tooltip::Tooltip;
pub(crate) use light::light;

/// An agent's ball in the field, and in the menu of them.
const BALL: f32 = 20.0;

pub(crate) struct AiField {
    /// Whom each channel's field asks.
    whom: whom::Whom,
    /// Your agents in each workspace, as last fetched, those that are switched off too.
    yours: HashMap<WorkspaceId, Vec<AgentDto>>,
    /// Counts the times they were asked for: an older answer doesn't win.
    looks: u64,
    /// Whom to ask.
    menu: ContextMenu<()>,
    /// The field opens as it goes over to AI: it was one line.
    opens: Option<Moving>,
    /// The channel and the agent that the empty field's words are for.
    said: (Option<ChannelId>, Option<UserId>),
    /// Whoever is asked is at work for as long as it's measured.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) works_on: bool,
}

impl AiField {
    pub(crate) fn new(cx: &mut App) -> Self {
        AiField {
            whom: whom::Whom::default(),
            yours: HashMap::new(),
            looks: 0,
            menu: ContextMenu::new(cx),
            opens: None,
            said: (None, None),
            #[cfg(any(test, feature = "drawing-bench"))]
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

/// A kind of work as the ball does it, and in words.
fn shown(doing: &AgentDoing) -> (State, SharedString) {
    use AgentDoingKind as Kind;
    let (state, words) = match doing.kind {
        Kind::Reading => (State::Reading, "Reading"),
        Kind::Editing => (State::Editing, "Editing"),
        Kind::Running => (State::Using, "Running a command"),
        Kind::Searching => (State::Searching, "Searching"),
        Kind::LookingUp => (State::Lighthouse, "Looking something up"),
        Kind::Thinking => (State::Reasoning, "Thinking"),
        Kind::Compacting => (State::Compacting, "Making room in its memory"),
        Kind::Helpers => {
            let words = match doing.helpers {
                Some(1) => "1 helper at work".into(),
                Some(n) if n >= MOST_HELPERS => format!("{n} or more helpers at work").into(),
                Some(n) => format!("{n} helpers at work").into(),
                None => "Helpers at work".into(),
            };
            return (State::Helpers, words);
        }
        Kind::WaitingForYes => (State::YourYes, "Waiting for your yes"),
        Kind::Working => (State::Working, "Working"),
    };
    (state, words.into())
}

impl Shell {
    /// Your agents that read the open channel, those that are connected first.
    fn agents_to_ask(&self) -> Vec<&AgentDto> {
        let found = || {
            let channel = self.channel.filter(|_| self.forum.is_none())?;
            let readers = self.channel_people.get(&channel)?;
            let yours = self.ai_field.yours.get(&self.workspace_of(channel)?)?;
            let reads =
                |agent: &&AgentDto| !agent.off && readers.iter().any(|one| one.id == agent.bot.id);
            Some(yours.iter().filter(reads).collect::<Vec<_>>())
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
        &self,
        target: ComposeTarget,
        text: String,
        files: bool,
    ) -> Result<String, String> {
        let to = self
            .asks_agent()
            .filter(|_| target == ComposeTarget::Channel);
        match to {
            Some(agent) if files || !text.trim().is_empty() => match self.why_cant_ask() {
                Some(why) => Err(why),
                None => Ok(order(&agent.username, &text)),
            },
            _ => Ok(text),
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
        self.look_at_your_agents(cx);
        if ai && let Some(why) = self.why_no_ai() {
            return self.show_toast(why, None, cx);
        }
        if ai && self.asks_agent().is_none() {
            let Some(agent) = self.whom_to_ask() else {
                return;
            };
            let rests = !self.is_opened(ComposeTarget::Channel, cx);
            if rests && !cx.reduce_motion() {
                let now = cx.background_executor().now();
                let mut opens = Moving::share(0.0, now);
                opens.go(1.0, motion::PAGE, now);
                self.ai_field.opens = Some(opens);
            }
            self.ask_this_one(agent, cx);
        } else if !ai {
            if self.asks_agent().is_some() {
                self.say("Writing to people", gpui::accesskit::Live::Polite, cx);
            }
            self.ai_field.whom.back_to_chat(channel, &self.client);
            self.ai_field.menu.dismiss();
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

    /// How far the field has opened on its way from one line to AI: 1 once it has.
    pub(crate) fn ai_opens(&self, cx: &App) -> f32 {
        let now = cx.background_executor().now();
        self.ai_field.opens.map_or(1.0, |opens| opens.at(now))
    }

    /// Another channel is open: its field is as it was left, at once.
    pub(crate) fn ai_field_elsewhere(&mut self, cx: &mut Context<Self>) {
        self.ai_field.opens = None;
        self.ai_field.menu.dismiss();
        if let Some(channel) = self.channel {
            self.ai_field.whom.recall(channel, &self.client);
        }
        self.look_at_your_agents(cx);
    }

    /// Ask the server for your agents where you are: who they are, and whether they're connected.
    pub(crate) fn look_at_your_agents(&mut self, cx: &mut Context<Self>) {
        let workspace = self.channel.and_then(|channel| self.workspace_of(channel));
        let Some(workspace) = workspace.filter(|_| self.client.server_has_agents()) else {
            return;
        };
        self.ai_field.looks += 1;
        let look = self.ai_field.looks;
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.agents(workspace).await });
        cx.spawn(async move |this, cx| {
            let agents = match job.await {
                Ok(Ok(agents)) => agents,
                Ok(Err(e)) => return log::info!("looking for your agents: {e}"),
                Err(e) => return log::warn!("looking for your agents: {e}"),
            };
            let _ = this.update(cx, |this, cx| {
                if this.ai_field.looks == look {
                    this.your_agents_are(workspace, agents, cx);
                }
            });
        })
        .detach();
    }

    /// `agents` are all there are in `workspace`.
    pub(crate) fn your_agents_are(
        &mut self,
        workspace: WorkspaceId,
        mut agents: Vec<AgentDto>,
        cx: &mut Context<Self>,
    ) {
        let me = self.client.user_id();
        agents.retain(|agent| agent.owner.id == me);
        if self.ai_field.yours.get(&workspace) != Some(&agents) {
            self.ai_field.yours.insert(workspace, agents);
            cx.notify();
        }
    }

    /// Before each draw: a closed menu gives the keys back, and the empty field says whom it's
    /// for.
    pub(crate) fn settle_ai_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = self.asks_agent().map(|agent| agent.id);
        if asked.is_none() {
            self.ai_field.menu.dismiss();
        }
        self.ai_field.menu.settle(window, cx);
        let now = (self.channel, asked);
        if self.ai_field.said != now && !self.has_form(ComposeTarget::Channel) {
            self.ai_field.said = now;
            let says = self.placeholder_in(ComposeTarget::Channel);
            (self.composer.input).update(cx, |input, cx| input.set_placeholder(says, cx));
        }
    }

    /// What the empty field says while it asks an agent.
    pub(crate) fn ai_placeholder(&self) -> Option<String> {
        let agent = self.asks_agent()?;
        Some(format!("Ask {} to do something", shown_name(agent)))
    }

    /// Chat and AI, the one it is lit. Tab finds it unless the field is `at_rest`: there it goes
    /// to the text first, and this comes after it.
    pub(crate) fn render_chat_or_ai(&self, at_rest: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let asks = self.asks_agent().is_some();
        let choice = |id: &'static str, label: &'static str, ai: bool, cx: &mut Context<Self>| {
            segment(id, label, asks == ai, &t)
                .debug_selector(move || id.to_owned())
                .flex_none()
                .w(px(44.0))
                .py(px(1.0))
                .px(px(0.0))
                .tab_stop(!at_rest)
                // With the keys on it the resting field would open under the press.
                .map(keeps_focus)
                .tooltip(Tooltip::with_keys(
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
        segmented("chat-or-ai", "Who it's for", &t)
            .flex_none()
            .child(choice("field-chat", "Chat", false, cx))
            .child(choice("field-ai", "AI", true, cx))
            .into_any_element()
    }

    /// The agent that's asked, as its ball and its name, and the menu of the others if you've
    /// more than one here.
    pub(crate) fn render_asked(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let agent = self.asks_agent()?;
        let name = shown_name(agent).to_owned();
        let chip = div()
            .id("ask-agent")
            .debug_selector(|| "ask-agent".to_owned())
            .min_w_0()
            .h(px(28.0))
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(t.size.small))
            .text_color(c.text)
            .child(self.agents_ball("asked", agent.id))
            .child(div().min_w_0().truncate().child(name.clone()));
        let others = self.agents_to_ask().into_iter();
        let others = others.filter(|other| other.bot.id != agent.id).count();
        let chip = match others > 0 {
            false => chip
                .role(Role::Label)
                .aria_value(SharedString::from(format!("Asks {name}"))),
            true => chip
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Ask {name}. Choose another")))
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .child(icon(Icon::Unfold, 12.0, c.muted))
                .on_click(cx.listener(|this, click, window, cx| {
                    this.ai_field.menu.button_clicked((), click, window, cx);
                    this.look_at_your_agents(cx);
                    cx.notify();
                })),
        };
        let menu = self.render_agents_menu(cx);
        let both = div().relative().min_w_0().child(chip).children(menu);
        Some(both.into_any_element())
    }

    /// The ball of `agent`, which does what it does in this channel.
    fn agents_ball(&self, place: &str, bot: UserId) -> AnyElement {
        let state = self.agent_does(bot).map_or(State::Idle, |does| does.0);
        let id = SharedString::from(format!("{place}-{bot}"));
        ball(id, Pattern::of(bot), Some(state), BALL, &self.theme.colors).into_any_element()
    }

    /// Whether `user` is an agent of yours that reads the open channel.
    pub(crate) fn is_your_agent(&self, user: UserId) -> bool {
        (self.agents_to_ask().iter()).any(|agent| agent.bot.id == user)
    }

    /// Your agents that do something in this channel, each as its ball, its name and what.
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
                .child(self.agents_ball("at-work", agent.bot.id))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_none().text_color(c.muted).child(does));
            Some(line.into_any_element())
        };
        self.agents_to_ask().into_iter().filter_map(line).collect()
    }

    /// What `agent` does in this channel, as its ball shows it and in words: for the job it was
    /// asked first. One that says nothing of it shows itself as typing from its owner's word
    /// until its answer, and is just working.
    fn agent_does(&self, agent: UserId) -> Option<(State, SharedString)> {
        #[cfg(any(test, feature = "drawing-bench"))]
        if self.ai_field.works_on {
            return Some((State::Working, "Working".into()));
        }
        let channel = self.channel?;
        match self.client.agent_doing(channel, agent).first() {
            Some(doing) => Some(shown(doing)),
            None => (self.client.typing_in(channel).contains(&agent))
                .then(|| (State::Working, "Working".into())),
        }
    }

    /// Whether the agent that the field asks is at work here, and not waiting for you.
    pub(crate) fn asked_is_at_work(&self) -> bool {
        let does = self
            .asks_agent()
            .and_then(|agent| self.agent_does(agent.id));
        does.is_some_and(|(state, _)| state != State::YourYes)
    }

    fn render_agents_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ai_field.menu.target()?;
        let asked = self.asks_agent()?.id;
        let mut menu = Menu::new("agents-menu", "Whom to ask");
        for agent in self.agents_to_ask() {
            let id = agent.bot.id;
            let mut item = MenuItem::new(id, shown_name(&agent.bot).to_owned())
                .lead(self.agents_ball("to-ask", id))
                .checked(id == asked);
            if !agent.connected {
                item = item.detail("Not connected");
            }
            menu = menu.item(item);
        }
        self.ai_field.menu.render_along(
            Edge::LeftAbove,
            menu,
            |this: &mut Self| &mut this.ai_field.menu,
            |this, event, window, cx| {
                cx.notify();
                this.ai_field.menu.close(window, cx);
                if let MenuEvent::Chose(agent) = event {
                    let mut here = this.agents_to_ask().into_iter();
                    let agent = here.find(|one| one.bot.id == agent);
                    if let Some(agent) = agent.map(|one| one.bot.clone()) {
                        this.chose_agent(agent, window, cx);
                    }
                }
            },
            &self.theme,
            cx,
        )
    }

    /// What's to know before you ask: that it isn't connected, or else who sees it. Without
    /// room for it `in_words` it's a sign that says it under the pointer and to a screen reader.
    pub(crate) fn render_who_sees(&self, in_words: bool) -> Option<AnyElement> {
        let t = self.theme;
        let agent = self.asks_agent()?;
        let connected = self.asked_here().is_none_or(|agent| agent.connected);
        let (says, more, color, sign) = match (self.why_cant_ask(), connected) {
            (Some(why), _) => {
                let more = "What you write stays here. Choose another, or Chat";
                (why, more, t.colors.warning, Icon::Offline)
            }
            (None, true) => {
                let says = format!("Everyone in {} sees it", self.channel_as_said());
                let more = "You ask in the channel, and it answers there";
                (says, more, t.colors.muted, Icon::Members)
            }
            (None, false) => {
                let says = format!("{} isn't connected", shown_name(agent));
                let more = "It takes what you ask if it's back within ten minutes";
                (says, more, t.colors.warning, Icon::Offline)
            }
        };
        let line = div()
            .id("who-sees")
            .debug_selector(|| "who-sees".to_owned())
            .flex_none()
            .text_size(px(t.size.caption))
            .text_color(color)
            .role(Role::Label)
            .aria_value(SharedString::from(says.clone()))
            .map(|line| match in_words {
                true => line.child(says).tooltip(Tooltip::builder(more, t)),
                false => line
                    .child(icon(sign, 14.0, color))
                    .tooltip(Tooltip::builder(format!("{says}. {more}"), t)),
            });
        Some(line.into_any_element())
    }
}
