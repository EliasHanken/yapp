//! Adding a panel to a channel, showing it to everyone there, and taking it out: for whoever
//! may manage the channel. To anyone else nothing here shows. Whoever tries a panel may take
//! it out again, also when they may no longer manage the channel.

use std::time::Instant;

use gpui::{AppContext as _, Context, Entity, FocusHandle, Window};
use yapp_client_core::cards;
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Power, UserId, WorkspaceId};
use yapp_protocol::panels::{PanelDto, PanelGone, PanelState};

use super::adding::{AddPanel, AddPanelEvent, Place, WayIn};
use super::presses::A_PRESS_COUNTS;
use crate::blocking::shown_name;
use crate::confirm::Confirmation;
use crate::confirm::asks::{self, BotInside, PanelGoes, SeenBy};
use crate::errors;
use crate::running::{RunPage, RunPanel};
use crate::shell::{ModalKind, Shell};

/// What you last did to a channel's panels: what the server tells of them next is likely that.
pub(super) struct Act {
    channel: ChannelId,
    at: Instant,
}

impl Act {
    pub(super) fn on(channel: ChannelId) -> Self {
        Act {
            channel,
            at: Instant::now(),
        }
    }

    pub(super) fn counts(&self, channel: ChannelId) -> bool {
        self.channel == channel && self.at.elapsed() < A_PRESS_COUNTS
    }
}

/// What came of asking the server to change a panel.
#[derive(Debug)]
pub(super) enum Came<T> {
    Done(T),
    /// The panel isn't in the channel any more.
    Gone,
    /// You can't see the channel any more.
    Lost,
    /// The server won't.
    No(ClientError),
    /// Its answer didn't come: it may have done it or not.
    Unclear(ClientError),
}

/// What came of `asked`, about a panel in `channel`. "Not found" may be the panel or the
/// channel: the server knows which.
pub(super) async fn came_of<T>(
    client: &ClientHandle,
    channel: ChannelId,
    asked: Result<T, ClientError>,
) -> Came<T> {
    use ClientError::{Closed, Network, NotFound, Server};
    match asked {
        Ok(now) => Came::Done(now),
        Err(NotFound) => match client.panels(channel).await {
            Ok(_) => Came::Gone,
            Err(NotFound) => Came::Lost,
            Err(e) => Came::Unclear(e),
        },
        Err(e @ (Network(_) | Closed | Server(_))) => Came::Unclear(e),
        Err(e) => Came::No(e),
    }
}

pub(super) fn why(e: &ClientError) -> String {
    errors::sentence(&errors::user_message(e, "the server"))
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
        self.tries(panel)
            || self.is_your_job(panel)
            || self.channel.is_some_and(|here| self.manages_panels(here))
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

    /// `channel` as it's said about its panels: `#games`, or `plans` for a private one, whose
    /// sign is a lock everywhere else.
    pub(super) fn panel_place(&self, channel: ChannelId) -> Option<String> {
        let summary = self.channel_summary(channel)?;
        match summary.kind {
            ChannelKind::Private => Some(summary.name.clone()),
            _ => self.channel_in_words(channel),
        }
    }

    /// The channels whose panels are held here, and whether you manage each.
    pub(crate) fn panels_managed(&self) -> Vec<(ChannelId, bool)> {
        let held = self.panels.lists.keys();
        held.map(|here| (*here, self.manages_panels(*here)))
            .collect()
    }

    /// The channels are as the server has them now. Where you may manage them and couldn't
    /// `before`, or can't any more, you see other panels: those others try, and stopped ones.
    pub(crate) fn panels_follow_your_rights(
        &mut self,
        before: Vec<(ChannelId, bool)>,
        cx: &mut Context<Self>,
    ) {
        for (channel, managed) in before {
            if self.manages_panels(channel) == managed {
                continue;
            }
            match self.channel == Some(channel) {
                true => {
                    self.load_panels(channel, cx);
                    self.ask_live_lines_again(cx);
                }
                false => drop(self.panels.lists.remove(&channel)),
            }
        }
    }

    /// Call with each draw: the sheet closes once you may not add panels there any more.
    pub(crate) fn settle_panel_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.modal_view::<AddPanel>(ModalKind::AddPanel) else {
            return;
        };
        let (channel, name) = {
            let place = sheet.read(cx).place();
            (place.channel, place.name.clone())
        };
        if !self.manages_panels(channel) {
            self.close_modal(window, cx);
            self.show_toast(format!("You can't add panels to {name} any more"), None, cx);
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
            self.panel_place(channel),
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
            makes_apps: standing.may(Power::ManageApps) && self.client.server_makes_apps(),
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let sheet = cx.new(|cx| AddPanel::new(rt, client, theme, place, window, cx));
        let sub = cx.subscribe_in(&sheet, window, move |this, _, event, window, cx| {
            match event {
                AddPanelEvent::Dismiss => this.close_modal(window, cx),
                AddPanelEvent::Adding => this.panels.act = Some(Act::on(channel)),
                AddPanelEvent::Added(panel) => {
                    this.close_modal(window, cx);
                    this.panel_added(channel, PanelDto::clone(panel), window, cx);
                }
                AddPanelEvent::LetIn(installation) => {
                    this.panels.let_in.insert((channel, *installation));
                }
                // Both come back to the sheet.
                AddPanelEvent::KeptOut => this.open_from_modal(window, cx, |this, window, cx| {
                    this.open_kept_out(channel, window, cx)
                }),
                AddPanelEvent::Apps => this.open_from_modal(window, cx, |this, window, cx| {
                    this.open_apps_of(workspace, window, cx);
                }),
                AddPanelEvent::Make => this.open_from_modal(window, cx, |this, window, cx| {
                    if let Some(run) = this.open_apps_of(workspace, window, cx) {
                        run.update(cx, |run, cx| run.make_a_panel(channel, cx));
                    }
                }),
            }
        });
        self.open_modal(ModalKind::AddPanel, sheet, sub, window, cx);
    }

    fn open_apps_of(
        &mut self,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<RunPanel>> {
        let at = (self.workspaces.iter()).position(|w| w.id == workspace)?;
        self.open_run(at, RunPage::Apps, window, cx)
    }

    /// Whether `panel` of `channel` is of an app you had the server make, so that its computer
    /// is yours to link.
    pub(super) fn starts_it(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        cx: &mut Context<Self>,
    ) -> bool {
        let standing = self.standing_in_workspace_of(channel);
        let Some(workspace) = self.workspace_of(channel).filter(|_| {
            self.client.server_makes_apps() && standing.is_some_and(|s| s.may(Power::ManageApps))
        }) else {
            return false;
        };
        let (client, rt) = (self.client.clone(), self.rt.clone());
        self.workspace_apps
            .get(workspace, &client, &rt, cx, |s| &mut s.workspace_apps);
        (self.workspace_apps.of_bot(panel.bot.id)).is_some_and(|app| app.made_by_you)
    }

    /// How to start the app of `panel`, which is in `channel`.
    pub(super) fn how_to_start(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace_of(channel) else {
            return;
        };
        let (installation, name) = (panel.installation_id, panel.bot.display_name.clone());
        if let Some(run) = self.open_apps_of(workspace, window, cx) {
            run.update(cx, |run, cx| run.start_an_app(installation, name, cx));
        }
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
        let place = self.panel_place(channel).unwrap_or_default();
        self.panels.showing = Some(key.clone());
        self.panels.act = Some(Act::on(channel));
        let (client, which) = (self.client.clone(), key.clone());
        let job = (self.rt).spawn(async move {
            let shown = client.show_panel(channel, &which).await;
            came_of(&client, channel, shown).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let came = (job.await).unwrap_or(Came::Unclear(ClientError::Closed));
            let _ = this.update_in(cx, |this, window, cx| {
                this.panels.showing = None;
                let line = match came {
                    Came::Done(now) => {
                        this.panel_shown(channel, now, window, cx);
                        format!("Everyone in {place} sees {title} now")
                    }
                    Came::Gone => format!("{title} isn't in {place} any more"),
                    Came::Lost => format!("You can't see {place} any more"),
                    Came::No(e) => format!("Only you still see {title}. {}", why(&e)),
                    Came::Unclear(e) => {
                        let why = why(&e);
                        format!("It isn't clear whether everyone sees {title} now. {why}")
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
        // Its bot is here for everyone now.
        self.panels.let_in.remove(&(channel, key.installation));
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
        let place = self.panel_place(channel).unwrap_or_default();
        let bot = cards::name(&panel.bot);
        let inside = self.bot_inside(channel, panel);
        let ask = asks::remove_panel(PanelGoes {
            title: &panel.title,
            place: &place,
            bot,
            seen_by: match panel.state {
                PanelState::Trying if self.tries(panel) => SeenBy::You,
                PanelState::Trying => SeenBy::WhoTriesIt,
                PanelState::Shown | PanelState::Unknown => SeenBy::Everyone,
            },
            bot_inside: inside,
            is_job: panel.job.is_some(),
        });
        let out = (inside == Some(BotInside::LetInByYou)).then(|| (panel.bot.id, bot.to_owned()));
        let title = panel.title.clone();
        let going = move |out: Option<(UserId, String)>| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.remove_panel(channel, key.clone(), title.clone(), out.clone(), window, cx)
            }
        };
        let confirmation = match out {
            Some(bot) => Confirmation::new(ask, cx, going.clone()(Some(bot))).or(
                "Only the panel",
                cx,
                going(None),
            ),
            None => Confirmation::new(ask, cx, going(None)),
        };
        self.ask(confirmation, window, cx);
    }

    /// Whether the bot of `panel` stays in `channel` without it, where not everyone is: a
    /// private one.
    fn bot_inside(&self, channel: ChannelId, panel: &PanelDto) -> Option<BotInside> {
        let private = (self.channel_summary(channel))?.kind == ChannelKind::Private;
        if !private || panel.job.is_some() || panel.why == Some(PanelGone::BotLeft) {
            return None;
        }
        let manages = self.manages_panels(channel);
        let others = self.panels_here().iter();
        let alone = others
            .filter(|other| other.installation_id == panel.installation_id)
            .count()
            <= 1;
        let let_in = (self.panels.let_in).contains(&(channel, panel.installation_id));
        if manages && alone && let_in && self.tries(panel) {
            return Some(BotInside::LetInByYou);
        }
        let app = self.workspace_apps.of_bot(panel.bot.id);
        Some(BotInside::Stays {
            reads: app.map(|app| app.scopes.iter().any(|scope| scope == "messages:read")),
            may_take_out: manages,
        })
    }

    /// Take `key`, called `title`, out of `channel`, and `bot` too if it's given.
    fn remove_panel(
        &mut self,
        channel: ChannelId,
        key: PanelKey,
        title: String,
        bot: Option<(UserId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panels.act = Some(Act::on(channel));
        // Back on what asked, now that the question is answered.
        let keys = window.focused(cx);
        let place = self.panel_place(channel).unwrap_or_default();
        let (client, which) = (self.client.clone(), key.clone());
        let id = bot.as_ref().map(|(id, _)| *id);
        let job = (self.rt).spawn(async move {
            let removed = client.remove_panel(channel, &which).await;
            let came = came_of(&client, channel, removed).await;
            let out = match (&came, id) {
                (Came::Done(()) | Came::Gone, Some(bot)) => {
                    Some(client.remove_channel_member(channel, bot).await)
                }
                _ => None,
            };
            (came, out)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (came, out) = (job.await).unwrap_or((Came::Unclear(ClientError::Closed), None));
            let _ = this.update_in(cx, |this, window, cx| {
                let bot = bot.map(|(_, name)| name).unwrap_or_default();
                let line = match (came, out) {
                    // Someone else was quicker: it's as you want it.
                    (Came::Done(()) | Came::Gone, out) => {
                        this.panel_removed(channel, &key, keys, window, cx);
                        match out {
                            None => format!("Removed {title} from {place}"),
                            Some(Ok(()) | Err(ClientError::NotFound)) => {
                                this.panels.let_in.remove(&(channel, key.installation));
                                format!("Removed {title} from {place}, and {bot} with it")
                            }
                            Some(Err(e)) => format!(
                                "Removed {title}, but {bot} may still be in {place}. {}",
                                why(&e)
                            ),
                        }
                    }
                    (Came::Lost, _) => format!("You can't see {place} any more"),
                    (Came::No(e), _) => format!("{title} is still in {place}. {}", why(&e)),
                    (Came::Unclear(e), _) => {
                        format!(
                            "It isn't clear whether {title} is still in {place}. {}",
                            why(&e)
                        )
                    }
                };
                this.load_panels(channel, cx);
                this.show_toast(line, None, cx);
            });
        })
        .detach();
    }

    /// You took `key` out of `channel`, and had the `keys` there when you did.
    pub(super) fn panel_removed(
        &mut self,
        channel: ChannelId,
        key: &PanelKey,
        keys: Option<FocusHandle>,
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
        // What asked for it went with it. Went on to something else, you stay there.
        let still_there = window.focused(cx) == keys;
        if here
            && still_there
            && !self.window_covered()
            && (self.page_open() || !self.focus_panel(window, cx))
        {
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
