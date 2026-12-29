//! The GitHub page: for those who manage the workspace, whether links to GitHub get cards
//! here, and in plain words what that means for whom; for those who manage webhooks, which
//! repository `#123` means in a channel ([`ChannelRepositories`]). Which channels hear of a
//! repository's news will be here too, once the server can connect to one.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{Power, Standing, WorkspaceId};

use crate::errors;
use crate::settings::ai_tools::notice_line;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::check_box::check_row;

mod repositories;
#[cfg(test)]
mod tests;

pub(crate) use repositories::ChannelRepositories;

/// What the switch does, said once on the page.
pub const WHAT_IT_DOES: &str = "A link to a public pull request, issue, workflow run, \
    commit, release or to lines of a file on GitHub shows a small card with what it is. This \
    server asks GitHub for it: your members' devices don't, and GitHub isn't told who asks \
    or where the link was.";

/// What happens past GitHub's limit.
pub const THE_LIMIT: &str = "GitHub answers this server about 60 times an hour. After that, \
    new links stay plain links until the next hour, and cards keep the time they're from.";

pub struct GitHubPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    workspace_name: String,
    me: Standing,
    repositories: Entity<ChannelRepositories>,
    /// Why the last change failed.
    failed: Option<String>,
    /// A change is under way: another waits for it.
    busy: bool,
}

impl GitHubPage {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        (workspace, workspace_name): (WorkspaceId, String),
        me: Standing,
        cx: &mut Context<Self>,
    ) -> Self {
        let repositories =
            cx.new(|cx| ChannelRepositories::new(rt.clone(), client.clone(), theme, workspace, cx));
        GitHubPage {
            theme,
            rt,
            client,
            workspace,
            workspace_name,
            me,
            repositories,
            failed: None,
            busy: false,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.repositories.update(cx, |r, cx| r.set_theme(theme, cx));
        cx.notify();
    }

    /// Where you stand changed, and with it which parts are yours.
    pub fn set_standing(&mut self, me: Standing, cx: &mut Context<Self>) {
        if self.me != me {
            self.me = me;
            cx.notify();
        }
    }

    /// Read the channels again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.repositories.update(cx, |r, cx| r.reload(cx));
    }

    /// Whether someone who stands at `me` turns the cards on and off, on this server.
    pub(super) fn has_cards(me: Standing, client: &ClientHandle) -> bool {
        me.may(Power::ManageSettings) && client.server_has_link_cards()
    }

    /// Whether they choose the channels' repositories, on this server.
    pub(super) fn has_repositories(me: Standing, client: &ClientHandle) -> bool {
        me.may(Power::ManageWebhooks) && client.server_has_repositories()
    }

    fn flip(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        self.failed = None;
        let (client, workspace) = (self.client.clone(), self.workspace);
        let on = !client.link_cards_show_in(workspace);
        let job = self
            .rt
            .spawn(async move { client.set_link_cards(workspace, on).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.failed = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl GitHubPage {
    fn render_cards(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let on = self.client.link_cards_show_in(self.workspace);
        let label = format!("Show cards for GitHub links in {}", self.workspace_name);
        let state = match on {
            true => "On. Whoever posted a link can still show only the link.",
            false => "Off: links stay links, and GitHub isn't asked about them.",
        };
        let note = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .role(Role::Note)
                .aria_label(text)
                .text_color(t.colors.muted)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(note("github-what", WHAT_IT_DOES))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(
                        check_row("github-cards-switch", label, on, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.flip(cx))),
                    )
                    .child(helper_text(state, &t)),
            )
            .children(notice_line(
                "github-notice",
                self.failed.clone().map(Err),
                &t,
            ))
            .child(note("github-limit", THE_LIMIT))
            .into_any_element()
    }
}

impl Render for GitHubPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cards = Self::has_cards(self.me, &self.client).then(|| self.render_cards(cx));
        let repositories = Self::has_repositories(self.me, &self.client);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(6))
            .children(cards)
            .children(repositories.then(|| self.repositories.clone()))
    }
}
