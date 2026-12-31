//! The handler API: a [`Bot`] is a client and a table of handlers, one per command,
//! button route and select route, plus one for every other event.
//!
//! ```no_run
//! use yapp_bot::{Bot, Client, Message};
//!
//! # async fn run() -> yapp_bot::Result<()> {
//! Bot::new(Client::from_env()?)
//!     .command("hello", |i| async move {
//!         let name = i.user().display_name.clone();
//!         i.reply(Message::text(format!("Hello, {name}!")).button("wave", "Wave back"))
//!             .await?;
//!         Ok(())
//!     })
//!     .button("wave", |i| async move { i.reply_private("👋").await })
//!     .run()
//!     .await
//! # }
//! ```
//!
//! Events arrive at least once, so [`Bot::dispatch`] runs each `delivery_id` once
//! (remembered for ten minutes) and forgets it again if its handler fails, so the
//! server's retry runs it. A handler that takes more than two seconds to answer an
//! interaction goes on by itself, with two minutes from the use: see [`crate::interaction`].
//! An interaction nothing handles is answered privately with a
//! short notice, so the person isn't left waiting for nothing.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tokio::sync::Notify;
use yapp_domain::ChannelId;
use yapp_protocol::events::{Event, EventEnvelope};
use yapp_protocol::interactions::InteractionAction;

use crate::api::Client;
use crate::dedup::Seen;
use crate::error::{Error, Result};
use crate::interaction::Interaction;
use crate::message::split_custom_id;
use crate::panel::keeper::{Keeper, NOT_KEPT};
use crate::panel::{Bell, LiveLines, Panel};
use crate::voice::{HearsVoice, VoiceNews};
use crate::webhook::{WebhookRequest, WebhookVerifier};

pub(crate) type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
type InteractionHandler = Arc<dyn Fn(Interaction) -> BoxFuture + Send + Sync>;
type EventHandler = Arc<dyn Fn(Client, EventEnvelope) -> BoxFuture + Send + Sync>;

/// What the bot answers to an interaction no handler takes.
pub const UNHANDLED: &str = "Sorry, this bot doesn't know how to do that.";

/// A bot: its client and its handlers.
pub struct Bot {
    client: Client,
    commands: HashMap<String, InteractionHandler>,
    other_commands: Option<InteractionHandler>,
    buttons: HashMap<String, InteractionHandler>,
    other_buttons: Option<InteractionHandler>,
    selects: HashMap<String, InteractionHandler>,
    events: Option<EventHandler>,
    panels: Vec<Panel>,
    bell: Arc<Bell>,
    live_lines: Vec<LiveLines>,
    voice: Option<Arc<dyn HearsVoice>>,
    /// Rings when the server said where somebody looks at them.
    looked_at: Arc<Notify>,
    /// Something keeps the panels, or the log said that nothing does.
    kept: AtomicBool,
    seen: Mutex<Seen>,
}

/// What [`Bot::dispatch`] did with an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatched {
    /// A handler ran (or the default answer was sent).
    Handled,
    /// Its `delivery_id` was handled already: a retry or a re-send after a reconnect.
    Duplicate,
    /// No handler wanted it.
    Ignored,
}

impl Bot {
    /// A bot with no handlers yet.
    pub fn new(client: Client) -> Bot {
        Bot {
            client,
            commands: HashMap::new(),
            other_commands: None,
            buttons: HashMap::new(),
            other_buttons: None,
            selects: HashMap::new(),
            events: None,
            panels: Vec::new(),
            bell: Arc::default(),
            live_lines: Vec::new(),
            voice: None,
            looked_at: Arc::default(),
            kept: AtomicBool::new(false),
            seen: Mutex::new(Seen::default()),
        }
    }

    /// Handle `/name` (declared in the manifest's `[[commands]]`).
    pub fn command<F, Fut>(mut self, name: &str, handler: F) -> Bot
    where
        F: Fn(Interaction) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.commands.insert(name.to_owned(), boxed(handler));
        self
    }

    /// Handle buttons whose `custom_id` is `route` or `route:data`, on the bot's messages,
    /// panels and widgets alike.
    pub fn button<F, Fut>(mut self, route: &str, handler: F) -> Bot
    where
        F: Fn(Interaction) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.buttons.insert(route.to_owned(), boxed(handler));
        self
    }

    /// Handle every command no [`Self::command`] takes: for a bot that doesn't know what its
    /// manifest calls them.
    pub fn other_commands<F, Fut>(mut self, handler: F) -> Bot
    where
        F: Fn(Interaction) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.other_commands = Some(boxed(handler));
        self
    }

    /// Handle every button no [`Self::button`] takes: for a bot that only learns what buttons
    /// there are while it runs.
    pub fn other_buttons<F, Fut>(mut self, handler: F) -> Bot
    where
        F: Fn(Interaction) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.other_buttons = Some(boxed(handler));
        self
    }

    /// Handle selects whose `custom_id` is `route` or `route:data`.
    pub fn select<F, Fut>(mut self, route: &str, handler: F) -> Bot
    where
        F: Fn(Interaction) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.selects.insert(route.to_owned(), boxed(handler));
        self
    }

    /// Keep `panel` wherever people add it ([`crate::panel`]). The bot keeps it by itself
    /// while it [runs](Self::run); behind webhooks, see [`Self::keep_panels`].
    pub fn panel(mut self, panel: &Panel) -> Bot {
        panel.belongs_to(&self.bell);
        self.panels.push(panel.clone());
        self
    }

    /// Send `lines` to whoever looks at their [live sheet](crate::Sheet::live), wherever its
    /// panel is ([`crate::panel::live`]). Only while the bot [runs](Self::run): behind webhooks
    /// it can't hear that somebody looks.
    pub fn live_lines(mut self, lines: &LiveLines) -> Bot {
        lines.belongs_to(&self.looked_at);
        self.live_lines.push(lines.clone());
        self
    }

    /// Tell `voice` (`yapp-bot-voice`'s `Voice`) what happens in the voice rooms the bot plays
    /// in: that somebody listens, or that it was sent out. Only while the bot
    /// [runs](Self::run): behind webhooks it hears none of it.
    pub fn voice(mut self, voice: &(impl HearsVoice + Clone + 'static)) -> Bot {
        self.voice = Some(Arc::new(voice.clone()));
        self
    }

    /// Handle every other event: messages, reactions, members joining, the app being
    /// installed, and interactions no route above takes (answer those through
    /// [`Client::answer`]).
    pub fn on_event<F, Fut>(mut self, handler: F) -> Bot
    where
        F: Fn(Client, EventEnvelope) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.events = Some(Arc::new(move |c, e| Box::pin(handler(c, e))));
        self
    }

    /// Keep the bot's panels up to date, for as long as this runs. [`Self::run`] does it
    /// already: a bot that gets its events as webhooks spawns it beside its HTTP server, or
    /// its panels stay empty.
    pub async fn keep_panels(&self) -> Infallible {
        self.kept.store(true, Ordering::Relaxed);
        if self.panels.is_empty() {
            std::future::pending::<()>().await;
        }
        Keeper::new(&self.panels, &self.bell, &self.client, &self.client)
            .run()
            .await
    }

    /// Send the bot's live lines wherever somebody looks, for as long as this runs.
    pub(crate) async fn keep_live_lines(&self) -> Infallible {
        if self.live_lines.is_empty() {
            std::future::pending::<()>().await;
        }
        crate::panel::live::keep(&self.live_lines, &self.client, &self.looked_at).await
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Run the bot on the bot gateway until its token stops working. See
    /// [`crate::gateway`].
    pub async fn run(self) -> Result<()> {
        crate::gateway::run(Arc::new(self), crate::gateway::Options::default()).await
    }

    /// The gateway is ready, for the first time or again.
    pub(crate) fn connected(&self) {
        self.bell.connected();
        // The server says anew where somebody looks, and only where.
        for lines in &self.live_lines {
            lines.heard_nothing();
        }
        self.heard(VoiceNews::Connected);
    }

    /// The server said that somebody looks at a live sheet of the bot's, or nobody any more.
    pub(crate) fn looked_at(&self, channel: ChannelId, panel: &str, sheet: &str, on: bool) {
        let its = |lines: &&LiveLines| lines.panel() == panel && lines.sheet() == sheet;
        match self.live_lines.iter().find(its) {
            Some(lines) => lines.heard(channel, on),
            None => tracing::debug!(panel, sheet, "somebody looks at a sheet nothing writes"),
        }
    }

    /// The server said something of a voice room.
    pub(crate) fn heard(&self, news: VoiceNews) {
        if let Some(voice) = &self.voice {
            voice.heard(news);
        }
    }

    /// Give `event` to its handler, once per `delivery_id`.
    pub async fn dispatch(&self, event: EventEnvelope) -> Result<Dispatched> {
        let id = event.delivery_id;
        if !self.seen().first_time(id, Instant::now()) {
            return Ok(Dispatched::Duplicate);
        }
        let result = match self.route(event).await {
            // They saw the answer: running it again would only repeat it.
            Err(Error::OnlyTried | Error::PrivateOnly) => Ok(Dispatched::Handled),
            result => result,
        };
        if result.is_err() {
            self.seen().forget(id);
        }
        result
    }

    /// Check a webhook, then dispatch its event. The answer is the HTTP status to reply
    /// with: `200` once handled (or a duplicate), `401` or `400` when it isn't genuine,
    /// `500` when its handler failed, so the server tries again later.
    pub async fn handle_webhook(
        &self,
        verifier: &WebhookVerifier,
        request: &WebhookRequest<'_>,
    ) -> u16 {
        let event = match verifier.verify(request) {
            Ok(event) => event,
            Err(e) => {
                tracing::warn!(error = %e, "refused a webhook");
                return e.status();
            }
        };
        if !self.panels.is_empty() && !self.kept.swap(true, Ordering::Relaxed) {
            tracing::warn!("{NOT_KEPT}");
        }
        let (id, kind) = (event.delivery_id, event.event.type_name());
        match self.dispatch(event).await {
            Ok(_) => 200,
            Err(e) => {
                tracing::warn!(delivery = %id, kind, error = %e, "a handler failed");
                500
            }
        }
    }

    async fn route(&self, event: EventEnvelope) -> Result<Dispatched> {
        let data = match &event.event {
            Event::Interaction(data) => data,
            Event::PanelAdded(_) | Event::PanelRemoved(_) if !self.panels.is_empty() => {
                self.bell.moved();
                return self.fallback(event).await.map(|_| Dispatched::Handled);
            }
            _ => return self.fallback(event).await,
        };
        let handler = match &data.action {
            InteractionAction::Command { name, .. } => {
                (self.commands.get(name)).or(self.other_commands.as_ref())
            }
            InteractionAction::Button { custom_id, .. }
            | InteractionAction::WidgetButton { custom_id, .. } => {
                let known = self.buttons.get(split_custom_id(custom_id).0);
                known.or(self.other_buttons.as_ref())
            }
            InteractionAction::Select { custom_id, .. } => {
                self.selects.get(split_custom_id(custom_id).0)
            }
            // Something a newer server lets people do: no handler knows it.
            InteractionAction::Unknown => None,
        };
        match handler {
            Some(handler) => {
                let Event::Interaction(data) = event.event else {
                    unreachable!("matched above")
                };
                let handler = Arc::clone(handler);
                let i = Interaction::new(data, self.client.clone());
                crate::later::run(move |i| handler(i), i).await?;
                Ok(Dispatched::Handled)
            }
            None if self.events.is_some() => self.fallback(event).await,
            None => {
                let Event::Interaction(data) = event.event else {
                    unreachable!("matched above")
                };
                Interaction::new(data, self.client.clone())
                    .reply_private(UNHANDLED)
                    .await?;
                Ok(Dispatched::Handled)
            }
        }
    }

    async fn fallback(&self, event: EventEnvelope) -> Result<Dispatched> {
        match &self.events {
            Some(handler) => {
                handler(self.client.clone(), event).await?;
                Ok(Dispatched::Handled)
            }
            None => Ok(Dispatched::Ignored),
        }
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for Bot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bot")
            .field("client", &self.client)
            .field("commands", &self.commands.keys().collect::<Vec<_>>())
            .field("buttons", &self.buttons.keys().collect::<Vec<_>>())
            .field("selects", &self.selects.keys().collect::<Vec<_>>())
            .field("panels", &self.panels)
            .field("live_lines", &self.live_lines)
            .finish_non_exhaustive()
    }
}

fn boxed<F, Fut>(handler: F) -> InteractionHandler
where
    F: Fn(Interaction) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    Arc::new(move |i| Box::pin(handler(i)))
}
