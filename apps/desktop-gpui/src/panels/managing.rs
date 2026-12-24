//! Adding a panel to a channel, showing it to everyone there, and taking it out: for whoever
//! may manage the channel. To anyone else nothing here shows. Whoever tries a panel may take
//! it out again, also when they may no longer manage the channel.

use std::time::Instant;

use gpui::{AppContext as _, Context, Window};
use yapp_client_core::ClientError;
use yapp_client_core::cards;
use yapp_client_core::panels::PanelKey;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Power};
use yapp_protocol::panels::{PanelDto, PanelState};

use super::adding::{AddPanel, AddPanelEvent, Place, WayIn};
use super::presses::A_PRESS_COUNTS;
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::running::RunPage;
use crate::shell::{ModalKind, Shell};

/// What you last did to a channel's panels: what the server tells of them next is likely that.
pub(super) struct Act {
    channel: ChannelId,
    at: Instant,
}

impl Act {
    fn on(channel: ChannelId) -> Self {
        Act {
            channel,
            at: Instant::now(),
        }
    }

    pub(super) fn counts(&self, channel: ChannelId) -> bool {
        self.channel == channel && self.at.elapsed() < A_PRESS_COUNTS
    }
}

impl Shell {
    /// Whether you may add panels to `channel` and take any out.
    pub(crate) fn manages_panels(&self, channel: ChannelId) -> bool {
        let summary = self.channel_summary(channel);
        let standing = self.standing_in_workspace_of(channel);
        summary.is_some_and(|summary| summary.medium == ChannelMedium::Text)
            && standing.is_some_and(|me| me.may(Power::ManageChannels))
            && self.client.server_has_panels()
            && !self.fixture
    }

    /// Whether `panel` is one you're trying: only you see its page.
    pub(crate) fn tries(&self, panel: &PanelDto) -> bool {
        panel.state == PanelState::Trying && panel.added_by == Some(self.client.user_id())
    }

    /// Whether you may take `panel` out of the open channel.
    pub(crate) fn may_remove_panel(&self, panel: &PanelDto) -> bool {
        self.tries(panel) || self.channel.is_some_and(|here| self.manages_panels(here))
    }

    /// Who sees `panel`, or why nobody does. None: everyone in the channel.
    pub(crate) fn seen_by(&self, panel: &PanelDto) -> Option<String> {
        if let Some(why) = panel.why {
            return Some(super::went(panel, why));
        }
        match panel.state {
            PanelState::Trying if self.tries(panel) => Some("Only you see it".to_owned()),
            PanelState::Trying => Some(match panel.added_by {
                Some(who) => {
                    let who = self.client.known_user(who);
                    let who = who.as_ref().map_or("Someone", shown_name);
                    format!("{who} is trying it")
                }
                None => "Someone who left was trying it".to_owned(),
            }),
            PanelState::Shown | PanelState::Unknown => None,
        }
    }

    pub(crate) fn add_panel_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(channel) = self.channel {
            self.add_panel_to(channel, window, cx);
        }
    }

    /// Choose a panel for `channel`.
    pub(crate) fn add_panel_to(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.manages_panels(channel) {
            return;
        }
        let (Some(name), Some(workspace), Some(standing)) = (
            self.channel_in_words(channel),
            self.workspace_of(channel),
            self.standing_in_workspace_of(channel),
        ) else {
            return;
        };
        let private =
            (self.channel_summary(channel)).is_some_and(|s| s.kind == ChannelKind::Private);
        let place = Place {
            channel,
            name,
            workspace,
            way_in: match private {
                true => WayIn::Add,
                false if self.sees_kept_out(channel) => WayIn::KeptOut,
                false => WayIn::Ask,
            },
            manages_apps: standing.may(Power::ManageApps),
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let sheet = cx.new(|cx| AddPanel::new(rt, client, theme, place, window, cx));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, event, window, cx| {
            match event {
                AddPanelEvent::Dismiss => this.close_modal(window, cx),
                AddPanelEvent::Adding => this.panels.act = Some(Act::on(channel)),
                AddPanelEvent::Added(panel) => {
                    this.close_modal(window, cx);
                    this.panel_added(channel, panel.clone(), window, cx);
                }
                // Both come back to the sheet.
                AddPanelEvent::KeptOut => this.open_from_modal(window, cx, |this, window, cx| {
                    this.open_kept_out(channel, window, cx)
                }),
                AddPanelEvent::Apps => this.open_from_modal(window, cx, |this, window, cx| {
                    let at = this.workspaces.iter().position(|w| w.id == workspace);
                    if let Some(at) = at {
                        this.open_run(at, RunPage::Apps, window, cx);
                    }
                }),
            }
        });
        self.open_modal(ModalKind::AddPanel, sheet, sub, window, cx);
    }

    /// You added `panel` to `channel`: go to it.
    pub(super) fn panel_added(
        &mut self,
        channel: ChannelId,
        panel: PanelDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel != Some(channel) {
            self.select_channel(channel, cx);
        }
        let key = PanelKey::from(&panel);
        self.change_panels(channel, |panels| {
            panels.retain(|there| PanelKey::from(there) != key);
            panels.push(panel);
        });
        self.load_panels(channel, cx);
        self.go_to_panel(key, window, cx);
    }

    /// Show the panel you're trying in the open channel to everyone there.
    pub(crate) fn show_panel_to_everyone(
        &mut self,
        key: PanelKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(panel)) = (self.channel, self.panel_here(&key)) else {
            return;
        };
        if !self.tries(panel) || !self.manages_panels(channel) || self.panels.showing.is_some() {
            return;
        }
        let title = panel.title.clone();
        let place = self.channel_in_words(channel).unwrap_or_default();
        self.panels.showing = Some(key.clone());
        self.panels.act = Some(Act::on(channel));
        let (client, which) = (self.client.clone(), key.clone());
        let job = (self.rt).spawn(async move { client.show_panel(channel, &which).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update_in(cx, |this, window, cx| {
                this.panels.showing = None;
                let line = match result {
                    Ok(now) => {
                        this.panel_shown(channel, now, window, cx);
                        format!("Everyone in {place} sees {title} now")
                    }
                    Err(e) => {
                        let why = errors::user_message(&e, "the server");
                        format!("Only you still see {title}. {why}")
                    }
                };
                this.load_panels(channel, cx);
                this.show_toast(line, None, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Everyone in `channel` sees `panel` now.
    pub(super) fn panel_shown(
        &mut self,
        channel: ChannelId,
        panel: PanelDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = PanelKey::from(&panel);
        self.change_panels(channel, |panels| {
            for there in panels
                .iter_mut()
                .filter(|there| PanelKey::from(&**there) == key)
            {
                *there = panel.clone();
            }
        });
        // Its button goes: the keys go on to the page under it.
        if self.panels.show.is_focused(window) {
            self.focus_panel(window, cx);
        }
    }

    /// Ask before `key` is taken out of the open channel.
    pub(crate) fn ask_to_remove_panel(
        &mut self,
        key: PanelKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(panel)) = (self.channel, self.panel_here(&key)) else {
            return;
        };
        if !self.may_remove_panel(panel) {
            return;
        }
        let place = self.channel_in_words(channel).unwrap_or_default();
        let ask = asks::remove_panel(&panel.title, &place, cards::name(&panel.bot));
        let title = panel.title.clone();
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, window, cx| {
            this.remove_panel(channel, key.clone(), title.clone(), window, cx)
        });
        self.ask(confirmation, window, cx);
    }

    fn remove_panel(
        &mut self,
        channel: ChannelId,
        key: PanelKey,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panels.act = Some(Act::on(channel));
        let place = self.channel_in_words(channel).unwrap_or_default();
        let (client, which) = (self.client.clone(), key.clone());
        let job = (self.rt).spawn(async move { client.remove_panel(channel, &which).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update_in(cx, |this, window, cx| {
                let line = match result {
                    // Someone else was quicker: it's as you want it.
                    Ok(()) | Err(ClientError::NotFound) => {
                        this.panel_removed(channel, &key, window, cx);
                        format!("Removed {title} from {place}")
                    }
                    Err(e) => {
                        let why = errors::user_message(&e, "the server");
                        format!("{title} is still in {place}. {why}")
                    }
                };
                this.load_panels(channel, cx);
                this.show_toast(line, None, cx);
            });
        })
        .detach();
    }

    /// You took `key` out of `channel`.
    pub(super) fn panel_removed(
        &mut self,
        channel: ChannelId,
        key: &PanelKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.channel == Some(channel);
        if here
            && self
                .panels
                .open
                .as_ref()
                .is_some_and(|open| open.key == *key)
        {
            self.leave_panel(cx);
        }
        self.change_panels(channel, |panels| {
            panels.retain(|there| PanelKey::from(there) != *key);
        });
        // What asked for it went with it.
        if here && !self.window_covered() && !self.focus_panel(window, cx) {
            self.focus_where_you_were(window, cx);
        }
        cx.notify();
    }

    /// You changed `channel`'s panels: so does the list held of them, which no answer asked for
    /// before that undoes.
    fn change_panels(&mut self, channel: ChannelId, change: impl FnOnce(&mut Vec<PanelDto>)) {
        self.panels.lists_asked += 1;
        (self.panels.listed).insert(channel, self.panels.lists_asked);
        change(self.panels.lists.entry(channel).or_default());
    }
}
