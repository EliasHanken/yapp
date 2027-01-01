//! The tabs that agents make for their jobs (`agents.tab.v1`, ADR-0022, 14): who may, which whoever
//! manages the channel says once for each agent, the way from the chat to a job's tab, and keeping one
//! that's over.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientError;
use yapp_client_core::cache::MessageView;
use yapp_client_core::cards;
use yapp_client_core::panels::{PanelKey, PanelPage};
use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::agent_tabs::TabAgentDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::PanelDto;
use yapp_protocol::widgets::WidgetNode;

use super::managing::why;
use crate::beside_chat::{Card, Face, Left, Line};
use crate::blocking::shown_name;
use crate::composer::ComposeTarget;
use crate::confirm::{Confirmation, asks};
use crate::settings::helper_text;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{button_over, secondary_button};
use crate::ui::press::ROUND;
use crate::ui::section_label::section_label;
use crate::ui::switch::switch_row;

/// The agents of the channel whose details are open, and whether each may make tabs there.
#[derive(Default)]
pub(super) struct TabAgents {
    channel: Option<ChannelId>,
    agents: Vec<TabAgentDto>,
    /// Counts the times they were asked for, so only the newest answer counts.
    asks: u64,
    old: bool,
    /// Those whose switch waits for the server.
    turning: HashSet<InstallationId>,
}

impl TabAgents {
    pub(super) fn may_be_old(&mut self) {
        self.old = true;
    }
}

/// `at` as a day here, like "7 Jan".
fn day(at: time::OffsetDateTime, tz: &jiff::tz::TimeZone) -> String {
    let at = jiff::Timestamp::from_second(at.unix_timestamp()).ok();
    at.map_or_else(String::new, |at| {
        at.to_zoned(tz.clone()).strftime("%-d %b").to_string()
    })
}

/// A job's `page` begins with what the tab is called, which our own line right above it says too. So
/// it begins with who asked for it.
pub(super) fn without_its_name(mut page: PanelPage, panel: &PanelDto) -> PanelPage {
    if panel.job.is_some()
        && let Some(WidgetNode::Rows { rows }) = page.content.first_mut()
        && let Some(top) = rows.first_mut()
        && top.title.as_ref() == Some(&panel.title)
        && top.note.is_some()
    {
        top.title = top.note.take();
    }
    page
}

impl Shell {
    /// Whether `panel` is the job of an agent of yours.
    pub(super) fn is_your_job(&self, panel: &PanelDto) -> bool {
        let owner = panel.job.as_ref().map(|job| job.owner);
        owner == Some(self.client.user_id())
    }

    /// The way from `row`, the message that says how a job stands, to the job's tab.
    pub(crate) fn render_job_tab(
        &self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let order = row.reply_to.as_ref()?.id;
        // An agent answers more than once. The one that says where to look names the tab.
        let tab = self.panels_here().iter().find(|panel| {
            let is_its = panel.job.as_ref().is_some_and(|job| job.order == order);
            is_its
                && panel.bot.id == row.author.id
                && row.body.contains(&format!("**{}**", panel.title))
        })?;
        let (key, title) = (PanelKey::from(tab), tab.title.clone());
        let id = format!("open-job-tab-{}", row.local_id);
        let card = Card::Job(key.clone(), row.local_id);
        let t = self.theme;
        let is_open = self.beside.is_open(&card);
        let has_keys = self.beside.has_keys(&card);
        let from = row.local_id;
        let (words, does) = match is_open {
            true => ("Close it", format!("Close {title}")),
            false => ("Open it", format!("Open {title} beside the chat")),
        };
        let open = match self.beside.left_of(&card) {
            Left::All => secondary_button(id, words, &t),
            Left::Outline(shows) => {
                let open = button_over(id, words, gpui::transparent_black(), ROUND, &t);
                open.text_color(t.colors.soft.opacity(shows))
            }
        };
        let face = Face {
            fill: t.colors.fill,
            round: px(ROUND),
            picture: None,
            draws: Some(
                Line {
                    glyph: None,
                    words: "Open it".into(),
                    left: px(15.0),
                    between: px(0.0),
                    size: px(t.size.body),
                }
                .draws(&t),
            ),
        };
        let lies = self.beside.cards.lies(ComposeTarget::Channel, card, face);
        let open = open
            .relative()
            .debug_selector(|| "open-job-tab".into())
            .aria_label(does)
            .aria_expanded(is_open)
            .when(has_keys, |d| d.track_focus(&self.beside.card_keys))
            .child(lies)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                match is_open {
                    true => this.close_page_beside(window, cx),
                    false => this.open_panel_beside(key.clone(), from, window, cx),
                }
            }));
        let open = div().flex().pt(px(6.0)).pb(Theme::space(1)).child(open);
        Some(open.into_any_element())
    }

    /// What `panel` is, if it's a job, and until when it stays.
    pub(crate) fn about_the_job(&self, panel: &PanelDto) -> Option<String> {
        let job = panel.job.as_ref()?;
        let bot = cards::name(&panel.bot);
        Some(match job.goes_at {
            _ if job.kept => format!("A job of {bot}. Kept"),
            Some(at) => format!("A job of {bot}. Goes on {}", day(at, &self.tz)),
            None => format!("A job of {bot}"),
        })
    }

    /// Whether you may keep `panel`, a job, or let it go again.
    pub(super) fn may_keep(&self, panel: &PanelDto) -> bool {
        panel.job.is_some() && self.may_remove_panel(panel)
    }

    pub(super) fn keep_tab(
        &mut self,
        key: PanelKey,
        kept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(panel)) = (self.channel, self.panel_here(&key)) else {
            return;
        };
        let title = panel.title.clone();
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.keep_tab(channel, &key, kept).await });
        cx.spawn_in(window, async move |this, cx| {
            let kept = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update_in(cx, |this, window, cx| {
                let line = match kept {
                    Ok(panel) => {
                        let goes = panel.job.as_ref().and_then(|job| job.goes_at);
                        let goes = goes.map(|at| day(at, &this.tz));
                        let is_kept = panel.job.as_ref().is_some_and(|job| job.kept);
                        this.panel_shown(channel, panel, window, cx);
                        match (is_kept, goes) {
                            (true, _) => format!("{title} stays until somebody removes it"),
                            (false, Some(day)) => format!("{title} goes on {day}"),
                            (false, None) => format!("{title} goes a week after its job is over"),
                        }
                    }
                    Err(ClientError::NotFound) => format!("{title} isn't here any more"),
                    Err(e) => format!("{title} is as it was. {}", why(&e)),
                };
                this.load_panels(channel, cx);
                this.show_toast(line, None, cx);
            });
        })
        .detach();
    }

    /// "Tabs from agents" in Details, for whoever manages `channel`, if an agent is there.
    pub(crate) fn render_tab_agents(
        &mut self,
        channel: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.manages_panels(channel) || !self.client.server_agents_make_tabs() {
            return None;
        }
        self.ask_for_tab_agents(channel, cx);
        let t = self.theme;
        let held = &self.panels.agents;
        if held.agents.is_empty() {
            return None;
        }
        let rows: Vec<AnyElement> = (held.agents.iter().enumerate())
            .map(|(i, agent)| {
                let waits = held.turning.contains(&agent.installation_id);
                let whose = self.whose_agent(&agent.owner);
                let name = cards::name(&agent.bot).to_owned();
                let turn = agent.clone();
                let row = switch_row(
                    ("tab-agent", i),
                    // Nothing before the name, nor the gap that comes after it.
                    div().mr(-Theme::space(3)),
                    name.clone(),
                    Some(whose.into()),
                    agent.allowed,
                    !waits,
                    &t,
                );
                row.debug_selector(move || format!("tab-agent-{name}"))
                    // Its words stand under the list's.
                    .mx(-Theme::space(2))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !waits {
                            this.turn_tab_agent(channel, &turn, window, cx)
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        let about = "Each job gets a tab that everyone here can read: its plan, and the names of \
            the files it changes, with the agent's own words on why.";
        Some(
            div()
                .id("details-tab-agents")
                .debug_selector(|| "details-tab-agents".into())
                .role(Role::Group)
                .aria_label("Tabs from agents")
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(section_label("Tabs from agents", &t))
                .child(helper_text(about, &t))
                .children(rows)
                .into_any_element(),
        )
    }

    fn whose_agent(&self, owner: &UserDto) -> String {
        match owner.id == self.client.user_id() {
            true => "Your agent".to_owned(),
            false => format!("Agent of {}", shown_name(owner)),
        }
    }

    fn ask_for_tab_agents(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let held = &mut self.panels.agents;
        if held.channel != Some(channel) {
            *held = TabAgents {
                channel: Some(channel),
                asks: held.asks,
                old: true,
                ..TabAgents::default()
            };
        }
        if self.fixture || !std::mem::take(&mut held.old) {
            return;
        }
        held.asks += 1;
        let this_ask = held.asks;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.tab_agents(channel).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                if this_ask != this.panels.agents.asks {
                    return;
                }
                match answer {
                    Ok(agents) => this.panels.agents.agents = agents,
                    Err(e) => log::warn!("loading a channel's agents: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Say yes to the tabs of `agent` in `channel`, or take it back: with a question if some would go.
    fn turn_tab_agent(
        &mut self,
        channel: ChannelId,
        agent: &TabAgentDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, yes) = (agent.installation_id, !agent.allowed);
        let is_its = |panel: &&PanelDto| panel.installation_id == id && panel.job.is_some();
        let tabs = self.panels_here().iter().filter(is_its).count();
        if yes || tabs == 0 {
            return self.allow_tabs(channel, id, yes, window, cx);
        }
        let place = self.panel_place(channel).unwrap_or_default();
        let ask = asks::take_back_tabs(cards::name(&agent.bot), &place, tabs);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
            this.allow_tabs(channel, id, false, window, cx)
        });
        self.ask(confirmation, window, cx);
    }

    fn allow_tabs(
        &mut self,
        channel: ChannelId,
        agent: InstallationId,
        yes: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panels.agents.turning.insert(agent);
        // An answer from before doesn't say how it is after.
        self.panels.agents.asks += 1;
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.allow_tabs(channel, agent, yes).await });
        cx.spawn_in(window, async move |this, cx| {
            let turned = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update_in(cx, |this, _, cx| {
                let held = &mut this.panels.agents;
                held.turning.remove(&agent);
                match turned {
                    Ok(now) => {
                        let there = held.agents.iter_mut();
                        there
                            .filter(|there| there.installation_id == agent)
                            .for_each(|there| *there = now.clone());
                    }
                    Err(e) => {
                        held.may_be_old();
                        let line = format!("That didn't change. {}", why(&e));
                        this.show_toast(line, None, cx);
                    }
                }
                this.load_panels(channel, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn hold_tab_agents(&mut self, channel: ChannelId, agents: Vec<TabAgentDto>) {
        self.panels.agents = TabAgents {
            channel: Some(channel),
            agents,
            ..TabAgents::default()
        };
    }
}
