//! "Games" on the Channels page: whether people are seen playing in this workspace's
//! channels, for those who manage its settings.

use gpui::{
    Context, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Window,
    prelude::FluentBuilder as _,
};
use yapp_client_core::ClientHandle;
use yapp_domain::WorkspaceId;

use super::card;
use super::pages::GAMES;
use crate::errors;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::problem::problem;
use crate::ui::switch::switch_row;

pub(super) struct GameSettings {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    /// A change is under way: another waits for it.
    busy: bool,
    /// Why the last change failed.
    failed: Option<String>,
}

impl GameSettings {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
    ) -> Self {
        GameSettings {
            theme,
            rt,
            client,
            workspace,
            busy: false,
            failed: None,
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn switch(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        self.failed = None;
        let (client, workspace) = (self.client.clone(), self.workspace);
        let on = !client.games_on_in(workspace);
        let job = (self.rt).spawn(async move { client.set_games(workspace, on).await });
        cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.failed = failed.map(|why| errors::sentence(&why));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for GameSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let on = self.client.games_on_in(self.workspace);
        let detail = match on {
            true => {
                "On: a line over the chat says who plays what there, for those who read it, and \
                 they can play too. Everyone chooses for themselves whether to be seen."
            }
            false => "Off: nobody is seen playing here. People can still play by themselves.",
        };
        card(GAMES, &t)
            .child(
                switch_row(
                    "games-switch",
                    icon(Icon::Game, 16.0, t.colors.muted),
                    "Play together in channels",
                    Some(detail.into()),
                    on,
                    true,
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.switch(cx))),
            )
            .when_some(self.failed.clone(), |d, e| d.child(problem(e, &t)))
    }
}
