//! Settings › Account › These bots can still sign in: the bots, agents and webhooks that work
//! with what you made, each with what it is, where, and since when. End takes that away from one
//! of them, End all from all, after a question; neither asks for your password, as they only
//! take away. Your AI tools' tokens have a page of their own ([`super::ai_tools`]).

use gpui::{Context, EventEmitter, Task, Window};
use jiff::tz::TimeZone;
use tokio::sync::broadcast::error::RecvError;
use yapp_client_core::keys::KeysResponse;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{InstallationId, WebhookId};

use crate::confirm::{Ask, Confirmation, asks};
use crate::errors;
use crate::remote::Remote;
use crate::theme::Theme;

mod view;

#[cfg(test)]
mod tests;

/// What the section is called.
pub(crate) const NAME: &str = "These bots can still sign in";

pub(super) enum StillEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
}

impl EventEmitter<StillEvent> for StillSignIn {}

pub(super) struct StillSignIn {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    list: Remote<KeysResponse>,
    /// How the last End went.
    notice: Option<String>,
    /// What couldn't be ended, and why.
    failed: Option<(Which, String)>,
    /// Why the list couldn't be read again, while an older one shows.
    stale: Option<String>,
    /// What End all says while something is under way.
    busy: Option<&'static str>,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    _tasks: Vec<Task<()>>,
}

/// What End takes it from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    All,
    Bot(InstallationId),
    Webhook(WebhookId),
}

impl StillSignIn {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut section = StillSignIn {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            list: Remote::Loading,
            notice: None,
            failed: None,
            stale: None,
            busy: None,
            reloads: 0,
            _tasks: Vec::new(),
        };
        section.listen(cx);
        section.reload(cx);
        section
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Read the list again once the server is back, and when it's first known to have one.
    fn listen(&mut self, cx: &mut Context<Self>) {
        let mut events = self.client.events();
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                match events.recv().await {
                    Ok(ClientEvent::Renewed | ClientEvent::Connection(ConnectionState::Online))
                    | Err(RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(RecvError::Closed) => return,
                }
                if this.update(cx, |this, cx| this.reload(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// Read the list, where the server has one. One read before shows meanwhile.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_keys() {
            return;
        }
        self.reloads += 1;
        let this_reload = self.reloads;
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.keys().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let list = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                if this_reload != this.reloads {
                    return;
                }
                match list {
                    // What was read before still helps; it may be old.
                    Remote::Failed(why) if this.list.loaded().is_some() => {
                        this.stale = Some(format!("This may be out of date. {why}"));
                    }
                    list => {
                        this.list = list;
                        this.stale = None;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.list.retry() {
            self.reload(cx);
        }
    }

    /// How many there are, as far as it's known.
    fn count(&self) -> usize {
        (self.list.loaded()).map_or(0, |list| list.bots.len() + list.webhooks.len())
    }

    /// How many go on after a new password: all but agents, whose computers it unlinks.
    pub(super) fn going_on(&self) -> usize {
        self.list.loaded().map_or(0, |list| {
            list.bots.iter().filter(|b| !b.agent).count() + list.webhooks.len()
        })
    }

    /// Whether what couldn't be ended is on the page, with why beside it.
    fn failure_shows(&self) -> bool {
        let (Some((which, _)), Some(list)) = (&self.failed, self.list.loaded()) else {
            return false;
        };
        match which {
            Which::All => self.count() > 1,
            Which::Bot(id) => list.bots.iter().any(|b| b.installation_id == *id),
            Which::Webhook(id) => list.webhooks.iter().any(|w| w.webhook_id == *id),
        }
    }

    /// Ask `ask`, and on yes end `which`; `ended` is what's said then.
    fn ask_to_end(&mut self, which: Which, ask: Ask, ended: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let confirmation =
            Confirmation::new(ask, cx, move |this: &mut Self, _: &mut Window, cx| {
                this.end(which, ended.clone(), cx)
            });
        // Many at once: Enter keeps them.
        cx.emit(StillEvent::Confirm(match which {
            Which::All => confirmation.or_stay("Cancel"),
            Which::Bot(_) | Which::Webhook(_) => confirmation,
        }));
    }

    /// End all ends what the server has, so the list is read again before it says how many.
    fn ask_to_end_all(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Checking…");
        self.notice = None;
        self.failed = None;
        // This answer replaces those on their way.
        self.reloads += 1;
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.keys().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let list = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if let Remote::Failed(why) = list {
                    this.failed = Some((Which::All, format!("Nothing was ended. {why}")));
                    return cx.notify();
                }
                this.list = list;
                this.stale = None;
                match this.count() {
                    // The list says so.
                    0 => {}
                    1 => this.notice = Some("The others are ended already.".into()),
                    count => {
                        let ask = asks::end_all_keys(count);
                        this.ask_to_end(Which::All, ask, "They're all ended.".into(), cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn end(&mut self, which: Which, ended: String, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Ending…");
        self.notice = None;
        self.failed = None;
        let maybe = match which {
            Which::All => "Some may not have ended.",
            Which::Bot(_) | Which::Webhook(_) => "It may not have ended.",
        };
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match which {
                Which::All => client.end_all_keys().await,
                Which::Bot(id) => client.end_bot_key(id).await,
                Which::Webhook(id) => client.end_webhook_key(id).await,
            }
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                let why = match done {
                    // Gone already: there's nothing of yours left to end.
                    Ok(Ok(()) | Err(ClientError::NotFound)) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(e.to_string()),
                };
                match why {
                    None => this.notice = Some(ended),
                    Some(why) => this.failed = Some((which, format!("{maybe} {why}"))),
                }
                // Also when it failed: the answer may have got lost after it was done.
                this.reload(cx);
            });
        }));
        cx.notify();
    }
}
