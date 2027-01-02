//! The Webhooks page (docs/plans/2026-12-19-webhooks.md), for those who manage a
//! workspace's apps: a secret URL per webhook that GitHub, CI or a script
//! posts to, each posting into one channel as its own bot. New webhook (a name and a
//! channel) shows its URL and GitHub secret once, to copy; the list says where each
//! posts and when it was last used, and offers New URL and Delete.
//!
//! The secrets live only in [`WebhooksPage::shown`] while the box is open: never drawn,
//! only copied, and dropped on Done or when the page closes. The server checks every
//! step again; what the page offers is only a convenience.

use std::collections::HashMap;

use gpui::{AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Subscription, Task};
use jiff::tz::TimeZone;
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::ChannelSummary;
use yapp_client_core::webhooks::NewWebhook;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, DisplayName, DisplayNameError, MAX_DISPLAY_NAME_CHARS,
    UserId, WebhookId, WorkspaceId,
};
use yapp_protocol::webhooks::WebhookDto;

use crate::confirm::{Confirmation, asks, first_prove};
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::password_sheet::Given;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;

#[cfg(test)]
mod tests;
mod view;

/// What the page asks of the settings panel around it.
pub enum WebhooksEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
}

impl EventEmitter<WebhooksEvent> for WebhooksPage {}

pub struct WebhooksPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    workspace: WorkspaceId,
    workspace_name: String,
    webhooks: Remote<Vec<WebhookDto>>,
    /// Everyone here, and whether they may still make webhooks, where you may know that.
    /// `None` until it's known who is here.
    makers: Option<HashMap<UserId, Option<bool>>>,
    /// The channels a webhook may post into: the text channels you can read here.
    channels: Vec<(ChannelId, String)>,
    name: Entity<TextInput>,
    channel_picker: Entity<Dropdown>,
    /// The channel picked for a new webhook.
    channel: Option<ChannelId>,
    /// A webhook just made or renewed: its URL and secret, to copy, this once.
    shown: Option<Shown>,
    /// The outcome of the last action: a confirmation or what went wrong.
    notice: Option<Result<String, String>>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// The channels a webhook may post into: `channels`' text channels (public, and private
/// ones you're in), by name.
pub fn channel_choices(channels: &[ChannelSummary]) -> Vec<(ChannelId, String)> {
    let mut out: Vec<_> = channels
        .iter()
        .filter(|c| {
            matches!(c.kind, ChannelKind::Public | ChannelKind::Private)
                && c.medium == ChannelMedium::Text
        })
        .map(|c| (c.id, c.name.clone()))
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// What New webhook sends, or why it can't: a name by the server's rules, and a channel.
pub fn new_webhook(name: &str, channel: Option<ChannelId>) -> Result<(String, ChannelId), String> {
    let name = DisplayName::parse(name).map_err(|e| match e {
        DisplayNameError::Empty => "Give the webhook a name.".to_owned(),
        DisplayNameError::TooLong => {
            format!("Keep the name to {MAX_DISPLAY_NAME_CHARS} characters.")
        }
        DisplayNameError::Control => "The name can't hold hidden characters.".to_owned(),
    })?;
    let channel = channel.ok_or_else(|| "Pick the channel it posts in.".to_owned())?;
    Ok((name.as_str().to_owned(), channel))
}

/// What to know about a webhook whose maker, `by`, couldn't make it now: it goes on
/// posting for whoever has its URL.
pub fn outlived(by: UserId, makers: &HashMap<UserId, Option<bool>>) -> Option<&'static str> {
    match makers.get(&by) {
        None => Some("Whoever made it has left. New URL if they shouldn't use it any more."),
        Some(Some(false)) => Some(
            "Whoever made it can't make webhooks now. New URL if they shouldn't use it any more.",
        ),
        Some(_) => None,
    }
}

impl WebhooksPage {
    /// Who is here, and whether each may still make webhooks, as far as you may know.
    pub fn set_makers(&mut self, makers: HashMap<UserId, Option<bool>>, cx: &mut Context<Self>) {
        self.makers = Some(makers);
        cx.notify();
    }

    /// What's said of a webhook `by` made.
    #[cfg(test)]
    pub(super) fn marks_for_tests(&self, by: UserId) -> Option<&'static str> {
        self.makers.as_ref().and_then(|makers| outlived(by, makers))
    }

    /// The page for `workspace`. Nothing is fetched until it's shown ([`Self::reload`]).
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        workspace: (WorkspaceId, String),
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| TextInput::new("GitHub, Deploys…", input_colors(&theme), cx));
        let channel_picker = cx.new(|cx| Dropdown::new("webhook-channel", "Channel", theme, cx));
        let subs = vec![
            cx.subscribe(&name, |this, _, _: &Submit, cx| this.create(cx)),
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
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
        WebhooksPage {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            workspace: workspace.0,
            workspace_name: workspace.1,
            makers: None,
            webhooks: Remote::Loading,
            channels: Vec::new(),
            name,
            channel_picker,
            channel: None,
            shown: None,
            notice: None,
            busy: false,
            reloads: 0,
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        self.name.update(cx, |i, cx| i.set_colors(colors, cx));
        self.channel_picker
            .update(cx, |d, cx| d.set_theme(theme, cx));
        cx.notify();
    }

    /// Read the channels again, and fetch the webhooks.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.refresh_channels(cx);
        let client = self.client.clone();
        let workspace = self.workspace;
        self.reloads += 1;
        let this_reload = self.reloads;
        let job = self
            .rt
            .spawn(async move { client.webhooks(workspace).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let list = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_reload != this.reloads {
                    return;
                }
                this.webhooks = match list {
                    Ok(Err(e)) => Remote::Failed(errors::user_message(&e, "the server")),
                    other => Remote::from_result(other),
                };
                cx.notify();
            });
        }));
    }

    /// The channel choices, from what this app knows of the workspace; the pick stays if
    /// it's still there, else the first.
    fn refresh_channels(&mut self, cx: &mut Context<Self>) {
        let channels = self
            .client
            .workspaces()
            .ok()
            .and_then(|all| all.into_iter().find(|w| w.id == self.workspace))
            .map(|w| w.channels)
            .unwrap_or_default();
        self.set_channels(channel_choices(&channels), cx);
    }

    fn set_channels(&mut self, channels: Vec<(ChannelId, String)>, cx: &mut Context<Self>) {
        self.channels = channels;
        let at = self
            .channel
            .and_then(|c| self.channels.iter().position(|(id, _)| *id == c))
            .or((!self.channels.is_empty()).then_some(0));
        self.channel = at.map(|i| self.channels[i].0);
        let options = self
            .channels
            .iter()
            .map(|(_, name)| DropdownOption::new(format!("#{name}")))
            .collect();
        self.channel_picker
            .update(cx, |d, cx| d.set_options(options, at, cx));
    }

    /// The name of `channel`, as `#name`.
    fn channel_name(&self, channel: ChannelId) -> String {
        self.channels
            .iter()
            .find(|(id, _)| *id == channel)
            .map_or_else(|| "a channel".to_owned(), |(_, n)| format!("#{n}"))
    }

    // ---- making one ----------------------------------------------------------------

    fn create(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (name, channel) = match new_webhook(self.name.read(cx).text(), self.channel) {
            Ok(ok) => ok,
            Err(why) => return self.fail(why, cx),
        };
        let ask = asks::make_webhook(&name, &self.workspace_name, &self.channel_name(channel));
        let client = self.client.clone();
        let asks = first_prove(ask, &client, self, cx, move |this: &mut Self, given, cx| {
            this.make(name.clone(), channel, given, cx)
        });
        if let Some(asks) = asks {
            self.notice = None;
            cx.emit(WebhooksEvent::Confirm(asks));
            cx.notify();
        }
    }

    fn make(&mut self, name: String, channel: ChannelId, mut given: Given, cx: &mut Context<Self>) {
        if self.busy {
            return given.over(cx);
        }
        let (client, workspace, proof) = (self.client.clone(), self.workspace, given.proof());
        let job = (self.rt).spawn(async move {
            client
                .create_webhook(workspace, channel, &name, proof)
                .await
        });
        self.busy = true;
        self.notice = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if given.asks_again(&made, cx) {
                    return cx.notify();
                }
                match made {
                    Ok(Ok(new)) => {
                        this.name.update(cx, |i, cx| i.set_text("", cx));
                        this.notice = Some(Ok(format!(
                            "{} is ready. Copy its URL now: it's shown only once.",
                            new.webhook.name
                        )));
                        this.shown = Some(Shown::new(new));
                    }
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                this.reload(cx);
            });
        }));
        cx.notify();
    }

    // ---- managing ------------------------------------------------------------------

    fn ask_for_new_url(&mut self, webhook: &WebhookDto, cx: &mut Context<Self>) {
        let id = webhook.id;
        let ask = match webhook.needs_address {
            true => asks::url_it_lacks(&webhook.name, &self.workspace_name),
            false => asks::new_webhook_url(&webhook.name, &self.workspace_name),
        };
        let confirmation =
            Confirmation::for_a_key(ask, &self.client, cx, move |this: &mut Self, given, cx| {
                this.new_url(id, given, cx)
            });
        cx.emit(WebhooksEvent::Confirm(confirmation));
    }

    fn new_url(&mut self, id: WebhookId, mut given: Given, cx: &mut Context<Self>) {
        if self.busy {
            return given.over(cx);
        }
        self.busy = true;
        let (client, proof) = (self.client.clone(), given.proof());
        let job = self
            .rt
            .spawn(async move { client.regenerate_webhook(id, proof).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if given.asks_again(&done, cx) {
                    return cx.notify();
                }
                match done {
                    Ok(Ok(new)) => {
                        // Its card says how it is now.
                        this.reload(cx);
                        this.notice = Some(Ok(format!(
                            "{} has a new URL; the old one no longer works. Copy it now: it's \
                             shown only once.",
                            new.webhook.name
                        )));
                        this.shown = Some(Shown::new(new));
                    }
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
    }

    fn ask_to_delete(&mut self, webhook: &WebhookDto, cx: &mut Context<Self>) {
        let (id, name) = (webhook.id, webhook.name.clone());
        let ask = asks::delete_webhook(&name, &self.channel_name(webhook.channel_id));
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.delete(id, name.clone(), cx)
        });
        cx.emit(WebhooksEvent::Confirm(confirmation));
    }

    fn delete(&mut self, id: WebhookId, name: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.delete_webhook(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                // Its secrets, if still on screen, are no use now.
                if this.shown.as_ref().is_some_and(|s| s.new.webhook.id == id) {
                    this.shown = None;
                }
                this.notice = Some(match done {
                    Ok(Ok(())) => Ok(format!("{name} is deleted.")),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.reload(cx);
            });
        }));
    }

    // ---- the secrets -----------------------------------------------------------------

    fn copy(&mut self, what: Copyable, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        shown.copied.push(what);
        let new = &shown.new;
        let (text, said) = match what {
            Copyable::Url => (&new.url, "URL copied."),
            Copyable::GithubUrl => (&new.github_url, "GitHub's Payload URL copied."),
            Copyable::GithubSecret => (&new.github_secret, "GitHub secret copied."),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.notice = Some(Ok(said.into()));
        cx.notify();
    }

    /// Whether a URL is on screen that would be lost by leaving: it hasn't been copied.
    pub(super) fn has_uncopied(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| !shown.is_copied())
    }

    pub(super) fn forget_shown(&mut self, cx: &mut Context<Self>) {
        self.shown = None;
        self.notice = None;
        cx.notify();
    }

    // ---- helpers ---------------------------------------------------------------------

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.notice = Some(Err(why));
        cx.notify();
    }

    /// `unix_seconds` as a date and time in the system time zone.
    fn local_time(&self, unix_seconds: i64) -> String {
        jiff::Timestamp::from_second(unix_seconds)
            .map(|ts| {
                ts.to_zoned(self.tz.clone())
                    .strftime("%-d %b, %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    }
}

/// A webhook's secrets while they can be copied, and which have been.
struct Shown {
    new: NewWebhook,
    copied: Vec<Copyable>,
}

impl Shown {
    fn new(new: NewWebhook) -> Self {
        Shown {
            new,
            copied: Vec::new(),
        }
    }

    /// Whether you have what one use of it takes: its URL, or both that GitHub asks for.
    fn is_copied(&self) -> bool {
        let has = |what| self.copied.contains(&what);
        has(Copyable::Url) || (has(Copyable::GithubUrl) && has(Copyable::GithubSecret))
    }
}

/// What a Copy button copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copyable {
    Url,
    GithubUrl,
    GithubSecret,
}
