//! The Link cards page, for those who manage the workspace: which sites' links get cards
//! here, a switch for each, and in plain words who asks the site and what it learns. Which
//! repository `#123` means in a channel is on GitHub's page (`github.rs`).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::link_cards::Site;
use yapp_domain::{Power, Standing, WorkspaceId};

use crate::errors;
use crate::settings::ai_tools::notice_line;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::check_box::check_row;

/// Who asks, said once on the page.
pub const WHO_ASKS: &str = "A link to one of these sites shows a small card with what it \
    leads to. This server asks the site for it: your members' devices don't, and the site \
    isn't told who asks or where the link was. Whoever posted a link can still show only the \
    link.";

/// What GitHub's cards are for, and what happens past its limit.
pub const GITHUB: &str = "For public pull requests, issues, workflow runs, commits, releases \
    and lines of a file. GitHub answers this server about 60 times an hour. After that, new \
    links stay plain links until the next hour, and cards keep the time they're from.";

/// What YouTube's cards show, and what pressing one does.
pub const YOUTUBE: &str = "For videos: the picture, the title and the channel. Pressing a \
    card opens the video in the browser.";

pub struct LinkCardsPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    workspace_name: String,
    /// Why the last change failed.
    failed: Option<String>,
    /// A change is under way: another waits for it.
    busy: bool,
}

impl LinkCardsPage {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        (workspace, workspace_name): (WorkspaceId, String),
    ) -> Self {
        LinkCardsPage {
            theme,
            rt,
            client,
            workspace,
            workspace_name,
            failed: None,
            busy: false,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Whether someone who stands at `me` turns the cards on and off, on this server.
    pub(super) fn is_for(me: Standing, client: &ClientHandle) -> bool {
        me.may(Power::ManageSettings) && client.server_has_link_cards()
    }

    fn flip(&mut self, site: Site, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        self.failed = None;
        let (client, workspace) = (self.client.clone(), self.workspace);
        let on = !client.link_cards_on(workspace, site);
        let job = self
            .rt
            .spawn(async move { client.set_link_cards(workspace, site, on).await });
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

    /// `site`'s switch, and what its cards show.
    fn render_site(&self, site: Site, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let (id, note_id, name, what) = match site {
            Site::GitHub => ("github-cards-switch", "github-what", "GitHub", GITHUB),
            Site::YouTube => ("youtube-cards-switch", "youtube-what", "YouTube", YOUTUBE),
        };
        let on = self.client.link_cards_on(self.workspace, site);
        let label = format!("Show cards for {name} links in {}", self.workspace_name);
        let off =
            (!on).then(|| format!("Off: links stay links, and {name} isn't asked about them."));
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                check_row(id, label, on, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.flip(site, cx))),
            )
            .children(off.map(|off| helper_text(off, &t)))
            .child(note(note_id, what, &t))
            .into_any_element()
    }
}

fn note(id: &'static str, text: &'static str, t: &Theme) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Note)
        .aria_label(text)
        .text_color(t.colors.muted)
        .child(text)
}

impl Render for LinkCardsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let youtube = self.client.server_has_youtube_cards();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(note("link-cards-who", WHO_ASKS, &t))
            .child(self.render_site(Site::GitHub, cx))
            .children(youtube.then(|| self.render_site(Site::YouTube, cx)))
            .children(notice_line(
                "link-cards-notice",
                self.failed.clone().map(Err),
                &t,
            ))
    }
}
