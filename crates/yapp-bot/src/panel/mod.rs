//! Panels: a page your bot keeps in a channel, on a tab beside its chat. Say once how the
//! page is drawn; the bot keeps every channel that has the panel up to date.
//!
//! ```no_run
//! use std::collections::BTreeMap;
//! use yapp_bot::types::{ChannelId, UserId};
//! use yapp_bot::{Bot, Client, Panel, PanelPage, Result, Row};
//!
//! /// Who brings what.
//! type Brings = BTreeMap<String, UserId>;
//!
//! /// The page as it is now, for one channel.
//! async fn page(bot: Client, channel: ChannelId) -> Result<PanelPage> {
//!     let brings: Brings = bot.stored(&channel.to_string()).await?.unwrap_or_default();
//!     let rows = ["Snacks", "Cards", "Music"].map(|thing| {
//!         let row = Row::new(thing).title(thing);
//!         match brings.get(thing) {
//!             Some(who) => row.person(*who).value("Got it"),
//!             None => row.primary("bring", "I'll bring it"),
//!         }
//!     });
//!     Ok(PanelPage::new().heading("What we need").rows(rows))
//! }
//!
//! # async fn run() -> Result<()> {
//! let list = Panel::new("list", page);
//! Bot::new(Client::from_env()?)
//!     .panel(&list)
//!     .button("bring", move |i| {
//!         let list = list.clone();
//!         async move {
//!             let (key, who) = (i.channel_id().to_string(), i.user().id);
//!             let thing = i.row().unwrap_or_default().to_owned();
//!             // Whoever pressed first has it, also when two press at once.
//!             let has = |brings: &mut Brings| *brings.entry(thing).or_insert(who);
//!             let first = i.client().update(&key, has).await?;
//!             list.changed(i.channel_id());
//!             let quicker = "Somebody was quicker. Thank you all the same!";
//!             i.reply_private(if first == who { "Thanks!" } else { quicker }).await
//!         }
//!     })
//!     .run()
//!     .await
//! # }
//! ```
//!
//! With this in `yapp-app.toml`, and `widgets` among its `scopes`:
//!
//! ```toml
//! [[widgets]]
//! id = "list"
//! slot = "channel.panel"
//! title = "What we need"
//! ```
//!
//! Someone who manages the channel then adds it under Details, Panels, Add a panel.
//!
//! **What you don't have to do.** The bot finds out where people added the panel and where
//! they took it away. It sends a page only when it changed, a few seconds apart, and never
//! faster than the server allows. If the server is away it tries again. A page the server
//! would refuse isn't sent: the log says where, what's wrong and what to do
//! ([`PanelPage::problems`]), and people keep seeing the last good one.
//!
//! **When a page is drawn again:** when you say so ([`Panel::changed`]), every so often if
//! you like ([`Panel::every`]), and in good time before its [`PanelPage::fresh_for`] is
//! over.
//!
//! **With many channels** a page's [`PanelPage::fresh_for`] costs: every channel's page is sent
//! again each time half of it is over, and the bot sends 50 pages a minute in all. So give it
//! at least a minute for every 25 channels: 20 minutes for 500. New pages go out at 18 a
//! minute; whoever waited longest is next.
//!
//! **Presses** come to [`crate::Bot::button`], like any other. [`crate::Interaction::row`]
//! says which row it was, and [`crate::Interaction::reply_and_show`] answers in the chat
//! and takes the person there. Where only some roles may use commands, a press by anybody
//! else can't have you post: [`crate::Interaction::private_only`].

mod chart;
mod check;
pub(crate) mod keeper;
mod lines;
pub(crate) mod live;
mod page;
mod runs;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use yapp_domain::ChannelId;

pub use chart::{Chart, Point};
pub use lines::{Line, Sheet};
pub use live::{LinesWriter, LiveLines};
pub use page::{PanelPage, Row};

use crate::api::Client;
use crate::error::Result;

type Drawn = Pin<Box<dyn Future<Output = Result<Option<PanelPage>>> + Send>>;
type Draw = dyn Fn(Client, ChannelId) -> Drawn + Send + Sync;

/// A panel of your bot's, in every channel people added it to. Give it to
/// [`crate::Bot::panel`] and keep a clone: all clones are the same panel. See
/// [the module](self).
#[derive(Clone)]
pub struct Panel {
    id: Arc<str>,
    draw: Arc<Draw>,
    every: Option<Duration>,
    due: Arc<Due>,
}

/// Where a panel is to be drawn again.
#[derive(Default)]
struct Due {
    channels: Mutex<Channels>,
    /// Set once the panel is a bot's.
    bell: OnceLock<Arc<Bell>>,
}

#[derive(Default)]
struct Channels {
    all: bool,
    some: BTreeSet<ChannelId>,
}

/// Wakes what keeps a bot's panels.
#[derive(Default)]
pub(crate) struct Bell {
    rung: Notify,
    /// Where the panels are changed.
    moved: AtomicBool,
    /// The server is there again.
    back: AtomicBool,
}

impl Bell {
    /// People added a panel somewhere, or took one away.
    pub(crate) fn moved(&self) {
        self.moved.store(true, Ordering::Relaxed);
        self.rung.notify_one();
    }

    /// The bot is connected: what went wrong with the server before is over.
    pub(crate) fn connected(&self) {
        self.back.store(true, Ordering::Relaxed);
        self.rung.notify_one();
    }
}

impl Panel {
    /// The panel `id`, as the manifest calls it. `draw` makes its page for a channel: a
    /// [`PanelPage`], or `None` for nothing at all, which takes the last one back.
    pub fn new<F, Fut, P>(id: &str, draw: F) -> Panel
    where
        F: Fn(Client, ChannelId) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<P>> + Send + 'static,
        P: Into<Option<PanelPage>>,
    {
        Panel {
            id: id.into(),
            draw: Arc::new(move |client, channel| {
                let page = draw(client, channel);
                Box::pin(async move { Ok(page.await?.into()) })
            }),
            every: None,
            due: Arc::default(),
        }
    }

    /// Draw it again this often, also when nobody said it changed: for something you can
    /// only ask about. It's sent only if it's another page then.
    pub fn every(mut self, time: Duration) -> Panel {
        self.every = Some(time);
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// What the page shows changed in `channel`: it's drawn again soon. Returns at once, and
    /// does nothing where the panel isn't.
    pub fn changed(&self, channel: ChannelId) {
        self.channels().some.insert(channel);
        self.ring();
    }

    /// The same, in every channel that has the panel.
    pub fn changed_everywhere(&self) {
        self.channels().all = true;
        self.ring();
    }

    pub(crate) fn belongs_to(&self, bell: &Arc<Bell>) {
        // A second bot with the same panel hears of its changes only when it draws by itself.
        let _ = self.due.bell.set(Arc::clone(bell));
    }

    fn channels(&self) -> MutexGuard<'_, Channels> {
        (self.due.channels.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    fn ring(&self) {
        if let Some(bell) = self.due.bell.get() {
            bell.rung.notify_one();
        }
    }
}

impl std::fmt::Debug for Panel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Panel")
            .field("id", &self.id)
            .field("every", &self.every)
            .finish_non_exhaustive()
    }
}
