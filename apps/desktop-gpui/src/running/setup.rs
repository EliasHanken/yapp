//! The pages of a workspace that are views of their own: its roles, look, apps, webhooks, AI
//! tools, link cards, GitHub and sounds. Each is there while it's yours to manage.

use gpui::{AnyElement, AppContext as _, Context, Entity, IntoElement as _, Window};

use yapp_client_core::role_rules;
use yapp_domain::{ChannelId, InstallationId, Power};
use yapp_protocol::http::MemberDto;

use super::apps::{AppsEvent, AppsPage};
use super::github::ChannelRepositories;
use super::link_cards::LinkCardsPage;
use super::look::LookPage;
use super::pages::RunPage;
use super::roles::{RolesEvent, RolesPage};
use super::sounds::{SoundsEvent, SoundsPage};
use super::webhooks::{WebhooksEvent, WebhooksPage};
use super::{RunEvent, RunPanel};
use crate::blocking::shown_name;
use crate::paged::Pinned;
use crate::settings::ai_tools::workspace::{WorkspaceAiToolsEvent, WorkspaceAiToolsPage};
use crate::theme::Theme;

#[derive(Default)]
pub(super) struct Setup {
    pub(super) roles: Option<Entity<RolesPage>>,
    pub(super) look: Option<Entity<LookPage>>,
    pub(super) apps: Option<Entity<AppsPage>>,
    pub(super) webhooks: Option<Entity<WebhooksPage>>,
    /// In the list once the server has something to show
    /// ([`WorkspaceAiToolsPage::offered`]).
    pub(super) ai_tools: Option<Entity<WorkspaceAiToolsPage>>,
    pub(super) link_cards: Option<Entity<LinkCardsPage>>,
    pub(super) github: Option<Entity<ChannelRepositories>>,
    pub(super) sounds: Option<Entity<SoundsPage>>,
}

/// Have `page` if you `may`: one that's there already stays, with what isn't saved.
pub(super) fn keep<V>(page: &mut Option<Entity<V>>, may: bool, make: impl FnOnce() -> Entity<V>) {
    match (may, &page) {
        (false, _) => *page = None,
        (true, None) => *page = Some(make()),
        (true, Some(_)) => {}
    }
}

impl RunPanel {
    /// Have the pages where you stand opens, and no others.
    pub(super) fn offer_setup(&mut self, cx: &mut Context<Self>) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let (me, id) = (self.target.standing, self.target.workspace);
        let ws = (id, self.target.workspace_name.clone());
        let is_yours = |page: RunPage| page.is_for(me, &client);

        keep(&mut self.setup.roles, is_yours(RunPage::Roles), || {
            let page = cx.new(|cx| RolesPage::new(rt.clone(), client.clone(), theme, id, me, cx));
            // The save bar under the page follows what's changed on it.
            cx.observe(&page, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&page, |this, _, event, cx| match event {
                RolesEvent::Confirm(c) => cx.emit(RunEvent::Confirm(c.clone())),
                RolesEvent::TryOut(trial) => cx.emit(RunEvent::TryOut(trial.clone())),
                RolesEvent::Opened => this.frame.inner.opened(),
            })
            .detach();
            page
        });
        keep(&mut self.setup.look, is_yours(RunPage::Look), || {
            let page =
                cx.new(|cx| LookPage::new(rt.clone(), client.clone(), theme, ws.clone(), me, cx));
            // The save bar under the page follows what's changed on it.
            cx.observe(&page, |_, _, cx| cx.notify()).detach();
            page
        });
        keep(&mut self.setup.apps, is_yours(RunPage::Apps), || {
            let page =
                cx.new(|cx| AppsPage::new(rt.clone(), client.clone(), theme, ws.clone(), cx));
            // The header follows the page open inside it.
            cx.observe(&page, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&page, |this, _, event, cx| match event {
                AppsEvent::Confirm(c) => cx.emit(RunEvent::Confirm(c.clone())),
                AppsEvent::Changed => cx.emit(RunEvent::AppsChanged),
                AppsEvent::Opened => this.frame.inner.opened(),
                AppsEvent::OpenPanel(channel, key) => {
                    cx.emit(RunEvent::OpenPanel(*channel, key.clone()))
                }
                AppsEvent::TryBot(channel, command) => {
                    cx.emit(RunEvent::TryBot(*channel, command.clone()))
                }
            })
            .detach();
            page
        });
        if let Some(page) = &self.setup.apps {
            let manages = me.may(Power::ManageChannels);
            let behind = (self.target.open_channel.as_ref()).map(|(channel, _)| *channel);
            page.update(cx, |page, _| {
                page.set_manages_channels(manages);
                page.set_channel_behind(behind);
            });
        }
        keep(
            &mut self.setup.webhooks,
            is_yours(RunPage::Webhooks),
            || {
                let page = cx
                    .new(|cx| WebhooksPage::new(rt.clone(), client.clone(), theme, ws.clone(), cx));
                cx.subscribe(&page, |_, _, event, cx| match event {
                    WebhooksEvent::Confirm(c) => cx.emit(RunEvent::Confirm(c.clone())),
                })
                .detach();
                page
            },
        );
        // Asked for whatever the server says it has: one that stopped offering AI tools
        // still lists the tokens there are, to turn off and revoke.
        let manages = crate::settings::ai_tools::workspace::manages(Some(me));
        let had = self.setup.ai_tools.is_some();
        keep(&mut self.setup.ai_tools, manages, || {
            let page = cx
                .new(|_| WorkspaceAiToolsPage::new(rt.clone(), client.clone(), theme, ws.clone()));
            // The list follows once the page knows there's something to show.
            cx.observe(&page, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&page, |_, _, event, cx| match event {
                WorkspaceAiToolsEvent::Confirm(c) => cx.emit(RunEvent::Confirm(c.clone())),
            })
            .detach();
            page
        });
        if let (false, Some(page)) = (had, &self.setup.ai_tools) {
            page.update(cx, |p, cx| p.reload(cx));
        }
        keep(&mut self.setup.github, is_yours(RunPage::GitHub), || {
            cx.new(|cx| ChannelRepositories::new(rt.clone(), client.clone(), theme, ws.0, cx))
        });
        keep(
            &mut self.setup.link_cards,
            is_yours(RunPage::LinkCards),
            || cx.new(|_| LinkCardsPage::new(rt.clone(), client.clone(), theme, ws.clone())),
        );
        keep(&mut self.setup.sounds, is_yours(RunPage::Sounds), || {
            let page = cx.new(|cx| SoundsPage::new(rt, client.clone(), theme, ws, me, cx));
            // The header follows the page open inside it.
            cx.observe(&page, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&page, |this, _, event, cx| match event {
                SoundsEvent::Confirm(c) => cx.emit(RunEvent::Confirm(c.clone())),
                SoundsEvent::Opened => this.frame.inner.opened(),
                SoundsEvent::Back => crate::paged::Paged::go_back(this, cx),
            })
            .detach();
            page
        });
        if let Some(page) = &self.setup.sounds {
            page.update(cx, |page, cx| page.set_standing(me, cx));
        }
    }

    /// Tell Webhooks who here may still make one, so those that outlived that are marked.
    pub(super) fn tell_makers(&self, cx: &mut Context<Self>) {
        let (Some(page), Some(people)) = (&self.setup.webhooks, self.members.loaded()) else {
            return;
        };
        // A server with roles always has some: they couldn't be fetched, and without them
        // anyone could look like someone who may not.
        if self.client.server_has_roles() && self.roles.is_empty() {
            return;
        }
        let may = |m: &MemberDto| role_rules::may(m, &self.roles, Power::ManageWebhooks);
        let makers = people.iter().map(|m| (m.user.id, may(m))).collect();
        page.update(cx, |page, cx| page.set_makers(makers, cx));
    }

    /// Tell Sounds who is here: who added each, and whose are yours to change.
    pub(super) fn tell_sounds(&self, cx: &mut Context<Self>) {
        if let (Some(page), Some(people)) = (&self.setup.sounds, self.members.loaded()) {
            let about = |m: &MemberDto| (shown_name(&m.user).to_owned(), m.stands_at());
            let people = people.iter().map(|m| (m.user.id, about(m))).collect();
            page.update(cx, |page, cx| page.set_people(people, cx));
        }
    }

    /// The sounds here changed.
    pub(crate) fn sounds_changed(&self, cx: &mut Context<Self>) {
        if let (RunPage::Sounds, Some(page)) = (self.frame.tab, &self.setup.sounds) {
            page.update(cx, |page, cx| page.reload(cx));
        }
    }

    /// The Sounds page, on adding one. Nothing changes for someone who may not.
    pub(crate) fn add_a_sound(&mut self, cx: &mut Context<Self>) {
        let Some(sounds) = self.setup.sounds.clone() else {
            return;
        };
        crate::paged::Paged::select_tab(self, RunPage::Sounds, cx);
        sounds.update(cx, |page, cx| page.add(cx));
    }

    /// Whether `page` is in the list now, as you stand here.
    pub(super) fn offers(&self, page: RunPage, cx: &gpui::App) -> bool {
        match page {
            RunPage::AiTools => {
                (self.setup.ai_tools.as_ref()).is_some_and(|page| page.read(cx).offered())
            }
            page => page.is_for(self.target.standing, &self.client),
        }
    }

    /// `page` comes on screen in place of `left`.
    pub(super) fn setup_turned(&mut self, left: RunPage, page: RunPage, cx: &mut Context<Self>) {
        let setup = &self.setup;
        if let (RunPage::AiTools, Some(ai_tools)) = (left, &setup.ai_tools) {
            ai_tools.update(cx, |p, _| p.left());
        }
        // A secret made there isn't kept behind another page.
        if left == RunPage::Apps && page != left {
            (setup.apps.iter()).for_each(|p| p.update(cx, |p, cx| p.left(cx)));
        }
        if left == RunPage::Webhooks && page != left {
            (setup.webhooks.iter()).for_each(|p| p.update(cx, |p, cx| p.forget_shown(cx)));
        }
        if left == RunPage::Sounds && page != left {
            (setup.sounds.iter()).for_each(|p| p.update(cx, |p, cx| p.left(cx)));
        }
        match page {
            RunPage::Sounds => {
                (setup.sounds.iter()).for_each(|p| p.update(cx, |p, cx| p.reload(cx)))
            }
            RunPage::Roles => (setup.roles.iter()).for_each(|p| p.update(cx, |p, cx| p.reload(cx))),
            RunPage::Look => (setup.look.iter()).for_each(|p| p.update(cx, |p, cx| p.reload(cx))),
            RunPage::Apps => {
                (setup.apps.iter()).for_each(|p| p.update(cx, |p, cx| p.came_on_screen(cx)))
            }
            RunPage::Webhooks => {
                (setup.webhooks.iter()).for_each(|p| p.update(cx, |p, cx| p.reload(cx)))
            }
            RunPage::AiTools => {
                (setup.ai_tools.iter()).for_each(|p| p.update(cx, |p, cx| p.reload(cx)))
            }
            RunPage::GitHub => {
                (setup.github.iter()).for_each(|p| p.update(cx, |p, cx| p.reload(cx)))
            }
            _ => {}
        }
    }

    /// The Apps page, on the app whose bot is `bot`. Nothing changes for someone who
    /// doesn't manage apps here.
    pub(crate) fn show_app(&mut self, bot: yapp_domain::UserId, cx: &mut Context<Self>) {
        let Some(apps) = self.setup.apps.clone() else {
            return;
        };
        apps.update(cx, |a, cx| a.point_at(bot, cx));
        crate::paged::Paged::select_tab(self, RunPage::Apps, cx);
    }

    /// The Apps page, on making a panel of your own for `channel`.
    pub(crate) fn make_a_panel(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.in_apps(cx, |apps, cx| apps.make(Some(channel), cx));
    }

    /// The Apps page, on how to start the panel you made, called `name`.
    pub(crate) fn start_an_app(
        &mut self,
        installation: InstallationId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        self.in_apps(cx, |apps, cx| apps.start_panel(installation, name, cx));
    }

    /// Nothing changes for someone who doesn't manage apps here.
    fn in_apps(
        &mut self,
        cx: &mut Context<Self>,
        show: impl FnOnce(&mut AppsPage, &mut Context<AppsPage>),
    ) {
        let Some(apps) = self.setup.apps.clone() else {
            return;
        };
        crate::paged::Paged::select_tab(self, RunPage::Apps, cx);
        apps.update(cx, show);
    }

    /// The view that is all of `page`, if one is.
    pub(super) fn setup_page(&self, page: RunPage) -> Option<AnyElement> {
        let setup = &self.setup;
        match page {
            RunPage::Roles => setup.roles.clone().map(|p| p.into_any_element()),
            RunPage::Look => setup.look.clone().map(|p| p.into_any_element()),
            RunPage::Apps => setup.apps.clone().map(|p| p.into_any_element()),
            RunPage::Webhooks => setup.webhooks.clone().map(|p| p.into_any_element()),
            RunPage::AiTools => setup.ai_tools.clone().map(|p| p.into_any_element()),
            RunPage::LinkCards => setup.link_cards.clone().map(|p| p.into_any_element()),
            RunPage::GitHub => setup.github.clone().map(|p| p.into_any_element()),
            RunPage::Sounds => setup.sounds.clone().map(|p| p.into_any_element()),
            _ => None,
        }
    }

    /// The line of the page on screen that stays on top of it, if it has one.
    pub(super) fn pinned(&self, cx: &mut Context<Self>) -> Option<Pinned> {
        let look = (self.setup.look.as_ref()).filter(|_| self.frame.tab == RunPage::Look)?;
        let scrolled = -self.frame.scroll.offset().y;
        Some(look.update(cx, |page, cx| page.pinned(scrolled, cx)))
    }

    /// The save bar of the page on screen, if it has one.
    pub(super) fn save_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.frame.tab {
            RunPage::Roles => (self.setup.roles.as_ref()?).update(cx, |page, cx| page.save_bar(cx)),
            RunPage::Look => (self.setup.look.as_ref()?).update(cx, |page, cx| page.save_bar(cx)),
            _ => None,
        }
    }

    /// ⌘S: what that save bar would do.
    pub(super) fn save_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.frame.tab, &self.setup) {
            (
                RunPage::Roles,
                Setup {
                    roles: Some(page), ..
                },
            ) => {
                page.update(cx, |page, cx| page.save_by_key(window, cx));
            }
            (
                RunPage::Look,
                Setup {
                    look: Some(page), ..
                },
            ) => {
                page.update(cx, |page, cx| page.save_by_key(cx));
            }
            _ => {}
        }
    }

    pub(super) fn retheme_setup(&self, theme: Theme, cx: &mut Context<Self>) {
        let setup = &self.setup;
        (setup.roles.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.look.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.apps.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.webhooks.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.ai_tools.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.link_cards.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.github.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
        (setup.sounds.iter()).for_each(|p| p.update(cx, |p, cx| p.set_theme(theme, cx)));
    }
}
