//! The shell's side of app cards (`crate::app_card`): open one for an app pressed in
//! the Details panel, draw it from what the workspace's apps say, and run its buttons.
//! It opens, floats and closes like a profile card, Esc and the keys going back
//! included, so it shares that plumbing.

use std::rc::Rc;

use gpui::{ClickEvent, Context, Div, FocusHandle, Pixels, Point, Stateful, Window};
use yapp_protocol::apps::WorkspaceAppDto;

use super::OpenCard;
use crate::app_card::{self, AppCardAction, AppCardContent};
use crate::app_commands::Chosen;
use crate::composer::ComposeTarget;
use crate::profile_card::Opener;
use crate::remote::Known;
use crate::shell::Shell;

impl Shell {
    /// `app`'s card, from a click on its bot where `opener` says; a second click on it
    /// closes the card.
    pub(crate) fn toggle_app_card(
        &mut self,
        app: WorkspaceAppDto,
        opener: Opener,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.should_open_card(app.bot.id, click, window, cx) else {
            return;
        };
        self.open_app_card(app, opener, at, window, cx);
    }

    /// `app`'s card at `at`.
    pub(crate) fn open_app_card(
        &mut self,
        app: WorkspaceAppDto,
        opener: Opener,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (focus, return_focus) = self.take_keys_for_card(window, cx);
        self.profile_card.open = Some(OpenCard {
            user: app.bot.clone(),
            opener,
            at,
            // Everything an app card shows came with the workspace's apps.
            profile: Known::Unknown,
            not_refreshed: false,
            join: Default::default(),
            in_common: None,
            in_common_open: false,
            explained: None,
            setting_roles: None,
            focus,
            return_focus,
            status: None,
            app: Some(Box::new(app)),
            by_text: None,
        });
        cx.notify();
    }

    /// `app`'s card, tracking `focus`.
    pub(super) fn app_card(
        &mut self,
        app: WorkspaceAppDto,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let picture = app.bot.avatar.and_then(|id| {
            self.profile_images
                .picture(id, app_card::PICTURE, &self.client, &self.rt, cx, |s| {
                    &mut s.profile_images
                })
        });
        let content = AppCardContent {
            picture,
            server: self.client.server_host(),
            added: app_card::added_line(app.added_by.as_ref(), app.added_at, &self.tz),
            usable: app_card::usable_here(&app, self.commands_here().unwrap_or_default()),
            can_manage: self
                .standing_here()
                .is_some_and(|me| me.may(yapp_domain::Power::ManageApps)),
            app,
        };
        let shell = cx.entity().downgrade();
        let on = Rc::new(move |action, window: &mut Window, cx: &mut gpui::App| {
            let _ = shell.update(cx, |this, cx| this.app_card_action(action, window, cx));
        });
        app_card::card(content, focus, on, &self.theme)
    }

    fn app_card_action(
        &mut self,
        action: AppCardAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.profile_card.open.as_ref().map(|c| c.user.id) else {
            return;
        };
        self.close_profile_card(window, cx);
        match action {
            AppCardAction::UseCommand(name) => {
                let command = self
                    .commands_here()
                    .unwrap_or_default()
                    .iter()
                    .find(|c| c.bot.id == bot && c.name == name)
                    .cloned();
                if let Some(command) = command {
                    self.leave_panel(cx);
                    // As if picked from the composer's list: the draft's chip.
                    let chosen = Chosen::App(command);
                    self.use_command(ComposeTarget::Channel, chosen, window, cx);
                    self.focus_composer(window, cx);
                }
            }
            AppCardAction::Manage => self.open_app_settings(bot, window, cx),
        }
    }
}
