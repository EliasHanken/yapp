//! The GitHub page: which repository `#123` means in a channel, for those who manage
//! webhooks: a channel and a repository to set, and the channels that have one, each to
//! take away again. The server checks every step again. Which channels hear of a
//! repository's news will be here too, once the server can connect to one.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, Power, Repository, Standing, WorkspaceId};

use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::running::webhooks::channel_choices;
use crate::settings::ai_tools::notice_line;
use crate::settings::helper_text;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::empty_state::empty_state;
use crate::ui::section_label::section_label;

#[cfg(test)]
mod tests;

/// What a repository does for a channel, and who sees what of it.
pub const WHAT_IT_DOES: &str = "Set a repository for a channel, and a number like #123 in its \
    messages becomes a link to that issue or pull request. Everyone who can read the channel \
    sees the repository's name. Titles show only for public repositories.";

/// What to write for a repository.
const HOW: &str = "Write it as owner/name, or paste the address of its page on GitHub.";

pub struct ChannelRepositories {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    /// The text channels you can read here.
    channels: Vec<(ChannelId, String)>,
    channel_picker: Entity<Dropdown>,
    channel: Option<ChannelId>,
    repository: Entity<TextInput>,
    /// How the last change went.
    notice: Option<Result<String, String>>,
    /// A change is under way: another waits for it.
    busy: bool,
    _subs: Vec<Subscription>,
}

impl ChannelRepositories {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let repository = cx.new(|cx| TextInput::new("owner/name", input_colors(&theme), cx));
        let channel_picker = cx.new(|cx| Dropdown::new("repository-channel", "Channel", theme, cx));
        let subs = vec![
            cx.subscribe(&repository, |this, _, _: &Submit, cx| this.set(cx)),
            cx.subscribe(&repository, |this, _, _: &Changed, cx| {
                if matches!(this.notice, Some(Err(_))) {
                    this.notice = None;
                    cx.notify();
                }
            }),
            cx.subscribe(&channel_picker, |this, _, Picked(i): &Picked, cx| {
                this.channel = this.channels.get(*i).map(|(id, _)| *id);
                cx.notify();
            }),
        ];
        ChannelRepositories {
            theme,
            rt,
            client,
            workspace,
            channels: Vec::new(),
            channel_picker,
            channel: None,
            repository,
            notice: None,
            busy: false,
            _subs: subs,
        }
    }

    /// Whether someone who stands at `me` chooses the channels' repositories, on this server.
    pub(super) fn is_for(me: Standing, client: &ClientHandle) -> bool {
        me.may(Power::ManageWebhooks) && client.server_has_repositories()
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        self.repository.update(cx, |i, cx| i.set_colors(colors, cx));
        self.channel_picker
            .update(cx, |d, cx| d.set_theme(theme, cx));
        cx.notify();
    }

    /// Read the channels again; the pick stays if it's still there, else the first.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let workspaces = self.client.workspaces().unwrap_or_default();
        let here = workspaces.into_iter().find(|w| w.id == self.workspace);
        let channels = here.map(|w| channel_choices(&w.channels));
        self.set_channels(channels.unwrap_or_default(), cx);
    }

    fn set_channels(&mut self, channels: Vec<(ChannelId, String)>, cx: &mut Context<Self>) {
        let at = (self.channel)
            .and_then(|c| channels.iter().position(|(id, _)| *id == c))
            .or((!channels.is_empty()).then_some(0));
        self.channel = at.map(|i| channels[i].0);
        self.channels = channels;
        let options = (self.channels.iter())
            .map(|(_, name)| DropdownOption::new(format!("#{name}")))
            .collect();
        self.channel_picker
            .update(cx, |d, cx| d.set_options(options, at, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn pretend_channels(
        &mut self,
        channels: Vec<(ChannelId, String)>,
        cx: &mut Context<Self>,
    ) {
        self.set_channels(channels, cx);
    }

    #[cfg(test)]
    pub(super) fn pretend_written(&mut self, text: &str, cx: &mut Context<Self>) {
        self.repository.update(cx, |i, cx| i.set_text(text, cx));
    }

    /// Set what's written for the picked channel.
    pub(super) fn set(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        match Repository::parse(self.repository.read(cx).text()) {
            Some(repository) => self.change(channel, Some(repository), cx),
            None => {
                self.notice = Some(Err(format!("That isn't a repository on GitHub. {HOW}")));
                cx.notify();
            }
        }
    }

    fn change(
        &mut self,
        channel: ChannelId,
        repository: Option<Repository>,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.busy, true) {
            return;
        }
        self.notice = None;
        let named = self.channels.iter().find(|(id, _)| *id == channel);
        let name = named.map_or_else(|| "The channel".to_owned(), |(_, name)| format!("#{name}"));
        let done = match &repository {
            Some(repository) => format!("Numbers in {name} now lead to {repository}."),
            None => format!("Numbers in {name} are plain text again."),
        };
        let was_set = repository.is_some();
        let client = self.client.clone();
        let job = (self.rt)
            .spawn(async move { client.choose_repository(channel, repository.as_ref()).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.notice = Some(match result {
                    Ok(Ok(())) => Ok(done),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                if was_set && matches!(this.notice, Some(Ok(_))) {
                    this.repository.update(cx, |i, cx| i.set_text("", cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_new(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        if self.channels.is_empty() {
            return helper_text("There's no text channel here yet.", &t).into_any_element();
        }
        let label = match self.busy {
            true => "Working…",
            false => "Set repository",
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(1))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Channel"))
                    .child(self.channel_picker.clone()),
            )
            .child(form::field("Repository", &self.repository, &t, window, cx))
            .child(helper_text(HOW, &t))
            .child(
                div().flex().child(
                    primary_button("repository-set", label, !self.busy, &t)
                        .on_click(cx.listener(|this, _, _, cx| this.set(cx))),
                ),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let rows: Vec<_> = (self.channels.iter())
            .filter_map(|(id, name)| {
                Some((*id, name.clone(), self.client.channel_repository(*id)?))
            })
            .enumerate()
            .map(|(ix, (id, name, repository))| self.render_row(ix, id, &name, &repository, cx))
            .collect();
        if rows.is_empty() {
            return empty_state(Icon::Link, "No channel has a repository yet", None, &t)
                .into_any_element();
        }
        div()
            .id("repositories-list")
            .role(Role::List)
            .aria_label("Channels with a repository")
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }

    fn render_row(
        &self,
        ix: usize,
        channel: ChannelId,
        name: &str,
        repository: &Repository,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        div()
            .id(("repository-row", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!("#{name}: {repository}")))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .py(Theme::space(2))
            .border_b_1()
            .border_color(t.colors.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("#{name}")),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(t.colors.muted)
                            .child(repository.to_string()),
                    ),
            )
            .child(
                secondary_button(("repository-remove", ix), "Remove", &t)
                    .aria_label(SharedString::from(format!(
                        "Remove {repository} from #{name}"
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| this.change(channel, None, cx))),
            )
            .into_any_element()
    }
}

impl Render for ChannelRepositories {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .text_size(px(t.size.small))
            .child(section_label("Numbers like #123", &t))
            .child(
                div()
                    .id("repositories-what")
                    .role(Role::Note)
                    .aria_label(WHAT_IT_DOES)
                    .text_color(t.colors.muted)
                    .child(WHAT_IT_DOES),
            )
            .child(self.render_new(window, cx))
            .children(notice_line("repositories-notice", self.notice.clone(), &t))
            .child(self.render_list(cx))
    }
}
