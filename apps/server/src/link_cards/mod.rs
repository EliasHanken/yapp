//! Link cards (`link_cards.v1`, docs/plans/2026-12-22-github-cards.md, slices 1 and 2): a
//! link to a public pull request, issue, workflow run, commit, release or to lines of a file
//! on GitHub, in someone's message in a workspace's channel, gets a card with what it is.
//!
//! A message is never held up by its cards. Once it's posted or changed,
//! [`noticed`] hands it to a task that reads its links ([`links`]) and holds them
//! ([`store`]); another asks GitHub about one item at a time ([`github`]) as far as
//! GitHub's hourly count allows ([`budget`]); and each message's cards go out to its
//! channel's readers with the message's next revision, as a poll's counts do. A card isn't
//! part of its message: it's read by whoever may read the message, each time, and bots,
//! AI tools, search and notifications don't get it.
//!
//! A link to a video on YouTube gets one too, with its picture, title and channel ([`youtube`]):
//! asked for by this server as well, with limits of its own.
//!
//! In a channel with a repository ([`repository`]), `#123` is a link too. The app makes it;
//! this server is asked for its title only when someone wants to see it.
//!
//! Without credentials GitHub answers 60 requests an hour for the whole server, so a
//! workspace's items are asked about once however many messages there link to them, again
//! only when someone opens a channel that shows them, and each person and workspace may
//! cause a share of them only: one for new links, and a smaller one for opening channels.
//! Once it's used up, a new link stays a link until the next hour, and a card stays as it
//! was, with its time.

mod budget;
mod github;
mod http;
mod links;
mod repository;
mod store;
mod youtube;

use std::sync::Mutex;
use std::time::Duration;

use sqlx::PgConnection;
use time::OffsetDateTime;
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::MessageDto;
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardsChange};

pub use github::API_URL;
pub use http::{hide, refresh, set_enabled, set_youtube_enabled};
pub use repository::{choose as choose_repository, number};
pub use youtube::{YouTubeConfig, picture};

use self::budget::Budget;
use self::github::{GitHub, Said};
use self::youtube::YouTube;
use crate::app::AppState;
use crate::auth::LoginLimiter;
use crate::error::AppError;
use crate::hub::Audience;
use crate::messaging;

/// Messages waiting for their links to be read. Past it they're passed over: they keep
/// their links, and get cards when they're next changed.
const WAITING: usize = 1024;
/// How often items nothing links to any more are forgotten.
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// How links get their cards.
#[derive(Debug, Clone)]
pub struct LinkCardsConfig {
    /// [`API_URL`], or a stand-in on this machine.
    pub api_url: String,
    /// Requests GitHub answers this server in an hour; its own count corrects it.
    pub per_hour: u32,
    /// Requests to GitHub one person's links may cause.
    pub looks_per_person: (usize, Duration),
    /// And those of everyone in a workspace together.
    pub looks_per_workspace: (usize, Duration),
    /// Requests the channels one person opens may cause, to look again at what's old.
    /// Apart from their links' share, which opening channels must never use up.
    pub visits_per_person: (usize, Duration),
    /// And those of everyone in a workspace together.
    pub visits_per_workspace: (usize, Duration),
    /// Requests the numbers one person looks at may cause. Apart from the others, too.
    pub numbers_per_person: (usize, Duration),
    /// And those of everyone in a workspace together.
    pub numbers_per_workspace: (usize, Duration),
    /// How often what waits is looked at, besides when something new does.
    pub every: Duration,
    pub youtube: YouTubeConfig,
}

impl Default for LinkCardsConfig {
    fn default() -> Self {
        let hour = Duration::from_secs(60 * 60);
        LinkCardsConfig {
            api_url: API_URL.to_owned(),
            per_hour: 60,
            // A share of the 60, so nobody can use up everyone's.
            looks_per_person: (15, hour),
            looks_per_workspace: (30, hour),
            visits_per_person: (5, hour),
            visits_per_workspace: (10, hour),
            numbers_per_person: (10, hour),
            numbers_per_workspace: (20, hour),
            every: Duration::from_secs(30),
            youtube: YouTubeConfig::default(),
        }
    }
}

/// Link cards, switched on ([`crate::app::Config::link_cards`]).
pub struct LinkCards {
    config: LinkCardsConfig,
    github: GitHub,
    for_links: Shares,
    for_visits: Shares,
    for_numbers: Shares,
    noticed: mpsc::Sender<Noticed>,
    /// Taken by the task that reads links when the server starts.
    to_read: Mutex<Option<mpsc::Receiver<Noticed>>>,
    /// Rung when an item starts waiting to be looked at.
    wanted: Notify,
    /// Rung after each item that was looked at, or given up.
    looked: Notify,
    youtube: YouTube,
}

impl std::fmt::Debug for LinkCards {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkCards")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Why an item is looked at. Each has shares of its own ([`LinkCardsConfig`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// Someone linked to it.
    Link,
    /// Someone wants to know what its number means, and waits for it.
    Number,
    /// Someone opened a channel that shows it.
    Visit,
}

impl Cause {
    /// As stored.
    fn as_str(self) -> &'static str {
        match self {
            Cause::Link => "link",
            Cause::Number => "number",
            Cause::Visit => "visit",
        }
    }

    fn parse(stored: &str) -> Option<Cause> {
        [Cause::Link, Cause::Number, Cause::Visit]
            .into_iter()
            .find(|c| c.as_str() == stored)
    }
}

/// How many requests each person and each workspace may cause.
struct Shares {
    per_person: LoginLimiter,
    per_workspace: LoginLimiter,
}

impl Shares {
    fn new(per_person: (usize, Duration), per_workspace: (usize, Duration)) -> Self {
        Shares {
            per_person: LoginLimiter::new(per_person.0, per_person.1),
            per_workspace: LoginLimiter::new(per_workspace.0, per_workspace.1),
        }
    }

    /// Whether `person`, in `workspace`, may cause one more request now; it counts if so.
    fn take(&self, person: UserId, workspace: WorkspaceId) -> bool {
        let person = person.to_string();
        let Ok(at) = self.per_person.check_at(&person) else {
            return false;
        };
        // One the workspace refuses isn't held against the person.
        let allowed = self.per_workspace.check(&workspace.to_string()).is_ok();
        if !allowed {
            self.per_person.forgive(&person, at);
        }
        allowed
    }
}

/// A message whose links may have changed.
#[derive(Debug, Clone, Copy)]
struct Noticed {
    channel: ChannelId,
    message: MessageId,
}

impl LinkCards {
    pub fn new(config: LinkCardsConfig) -> anyhow::Result<Self> {
        let (noticed, to_read) = mpsc::channel(WAITING);
        Ok(LinkCards {
            github: GitHub::new(&config.api_url)?,
            for_links: Shares::new(config.looks_per_person, config.looks_per_workspace),
            for_visits: Shares::new(config.visits_per_person, config.visits_per_workspace),
            for_numbers: Shares::new(config.numbers_per_person, config.numbers_per_workspace),
            noticed,
            to_read: Mutex::new(Some(to_read)),
            wanted: Notify::new(),
            looked: Notify::new(),
            youtube: YouTube::new(&config.youtube)?,
            config,
        })
    }

    /// Whether whoever asked for `wanted` may cause one more request now.
    fn may_ask(&self, wanted: &store::Wanted) -> bool {
        let shares = match wanted.cause {
            Cause::Link => &self.for_links,
            Cause::Number => &self.for_numbers,
            Cause::Visit => &self.for_visits,
        };
        shares.take(wanted.person, wanted.workspace)
    }
}

/// `message`, new, was committed: read its links, if it can have any.
pub(crate) fn posted(state: &AppState, message: &MessageDto) {
    if links::may_hold_links(&message.body) {
        noticed(state, message);
    }
}

/// `message` was committed with a change, or deleted: its links may have come or gone.
pub(crate) fn noticed(state: &AppState, message: &MessageDto) {
    let Some(cards) = &state.config.link_cards else {
        return;
    };
    if message.author.bot {
        return;
    }
    let noticed = Noticed {
        channel: message.channel_id,
        message: message.id,
    };
    if cards.noticed.try_send(noticed).is_err() {
        tracing::debug!("a message's links are passed over: too many wait");
    }
}

/// Fill in the cards of `messages`, for someone who may read them. An empty list says a
/// message shows none; nothing is said in a conversation, or without link cards. Those for
/// videos only if the reader's app knows `videos` (`link_cards.youtube.v1`).
pub(crate) async fn attach(
    state: &AppState,
    messages: &mut [MessageDto],
    videos: bool,
) -> Result<(), AppError> {
    if state.config.link_cards.is_none() || messages.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = messages.iter().map(|m| m.id.as_uuid()).collect();
    let mut conn = state.pool.acquire().await?;
    let mut shown = store::cards(&mut conn, &ids).await?;
    for m in messages {
        m.link_cards = shown.remove(&m.id.as_uuid());
        if let (Some(cards), false) = (&mut m.link_cards, videos) {
            leave_out_videos(cards);
        }
    }
    Ok(())
}

/// As an app gets `cards` that doesn't know those for videos. It would keep them for good,
/// which YouTube doesn't allow.
fn leave_out_videos(cards: &mut Vec<LinkCardDto>) {
    cards.retain(|card| card.kind != LinkCardKind::YouTube);
}

/// Send `frame`, with a message's cards in it, to those of `channel`'s readers that
/// `audience` admits. Apps that don't know cards for videos get it without them.
pub(crate) fn publish(
    state: &AppState,
    channel: ChannelId,
    frame: &ServerFrame,
    audience: Audience,
) {
    let mut older = frame.clone();
    let cards = match &mut older {
        ServerFrame::LinkCardChanged(change) => Some(&mut change.cards),
        ServerFrame::MessageUpdated { message } | ServerFrame::ThreadReplyUpdated { message } => {
            message.link_cards.as_mut()
        }
        _ => None,
    };
    if let Some(cards) = cards {
        leave_out_videos(cards);
    }
    match older == *frame {
        true => {
            state.hub.publish_to(channel, frame, audience);
        }
        false => state.hub.publish_cards(channel, frame, &older, audience),
    }
}

/// `message`, just edited, for its channel's readers: with the cards its text still has,
/// so one whose link went goes with the edit. To be sent with [`publish`].
pub(crate) async fn with_cards(state: &AppState, message: &MessageDto) -> MessageDto {
    let mut message = message.clone();
    if message.author.bot {
        return message;
    }
    if let Err(e) = attach(state, std::slice::from_mut(&mut message), true).await {
        tracing::warn!(error = %e, "an edited message goes out without its cards");
    }
    message
}

/// Read links and look at GitHub, until shutdown. Nothing without link cards.
pub(crate) fn spawn(state: AppState) {
    let Some(cards) = state.config.link_cards.clone() else {
        return;
    };
    let to_read = cards
        .to_read
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    let Some(mut to_read) = to_read else {
        return;
    };
    let reading = state.clone();
    tokio::spawn(async move {
        loop {
            let noticed = tokio::select! {
                () = reading.shutdown.cancelled() => return,
                noticed = to_read.recv() => noticed,
            };
            let Some(noticed) = noticed else {
                return;
            };
            if let Err(e) = read_links(&reading, noticed).await {
                tracing::warn!(error = %e, "reading a message's links failed");
            }
        }
    });
    let sweeping = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = sweeping.shutdown.cancelled() => return,
                _ = every.tick() => {}
            }
            match store::sweep(&sweeping.pool).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(forgotten = n, "forgot items nothing links to"),
                Err(e) => tracing::warn!(error = %e, "forgetting unlinked items failed"),
            }
        }
    });
    let (watching, on_youtube) = (state.clone(), cards.clone());
    tokio::spawn(async move {
        tokio::select! {
            () = watching.shutdown.cancelled() => {}
            () = on_youtube.youtube.run(&watching, on_youtube.config.every) => {}
        }
    });
    tokio::spawn(async move {
        let mut budget = Budget::new(cards.config.per_hour, OffsetDateTime::now_utc());
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = cards.wanted.notified() => {}
                () = tokio::time::sleep(cards.config.every) => {}
            }
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                looked = look_at_wanted(&state, &cards, &mut budget) => {
                    if let Err(e) = looked {
                        tracing::warn!(error = %e, "looking at GitHub's items failed");
                    }
                }
            }
        }
    });
}

/// Hold what a message links to now, tell its readers of cards already known, and queue
/// the items that need looking at.
async fn read_links(state: &AppState, noticed: Noticed) -> Result<(), AppError> {
    let Noticed { channel, message } = noticed;
    let mut tx = state.pool.begin().await?;
    let links_now = store::linking(&mut tx, message).await?;
    let links_to_something = links_now.is_some_and(|l| !l.links.is_empty());
    if !links_to_something && !store::has_links(&mut tx, message).await? {
        return Ok(());
    }
    // Read again under the channel's lock, where the text can't change meanwhile.
    let rev = messaging::next_rev(&mut tx, channel).await?;
    let linking = store::linking(&mut tx, message).await?;
    let before = store::cards(&mut tx, &[message.as_uuid()]).await?;
    let held = match &linking {
        Some(l) => store::set_links(&mut tx, l.workspace, channel, message, &l.links).await?,
        None => {
            store::forget_links(&mut tx, message).await?;
            store::Held::default()
        }
    };
    // Cards that went did so with the edit itself ([`with_cards`]).
    let changed = before != store::cards(&mut tx, &[message.as_uuid()]).await?;
    if changed {
        messaging::take_rev(&mut tx, channel, message, rev).await?;
    }
    let due = due(&mut tx, &held).await?;
    tx.commit().await?;
    if changed {
        tell(state, channel, message).await?;
    }
    if let Some(linking) = linking {
        ask_for(state, linking.author, Cause::Link, &due.only(linking.on)).await?;
    }
    Ok(())
}

/// Those of `held` whose last answer is too old, or that have none.
async fn due(conn: &mut PgConnection, held: &store::Held) -> Result<store::Held, sqlx::Error> {
    let now = OffsetDateTime::now_utc();
    Ok(store::Held {
        items: store::due(conn, &held.items, now).await?,
        videos: youtube::store::due(conn, &held.videos, now).await?,
    })
}

/// Queue what's `due` to be looked at, for what `person` did.
async fn ask_for(
    state: &AppState,
    person: UserId,
    cause: Cause,
    due: &store::Held,
) -> Result<(), AppError> {
    if let Some(cards) = &state.config.link_cards {
        (cards.youtube.ask(state, person, cause, &due.videos)).await?;
    }
    ask(state, person, cause, &due.items).await
}

/// Queue GitHub's `items` to be looked at, for what `person` did.
async fn ask(
    state: &AppState,
    person: UserId,
    cause: Cause,
    items: &[Uuid],
) -> Result<(), AppError> {
    let Some(cards) = &state.config.link_cards else {
        return Ok(());
    };
    if !items.is_empty() {
        let mut conn = state.pool.acquire().await?;
        store::want(&mut conn, items, person, cause).await?;
        cards.wanted.notify_one();
    }
    Ok(())
}

/// Look at each item that waits, one after the other, as far as `budget` goes. Every
/// request counts against the share of whoever asked for it: retries, and the second one
/// to a repository that moved, too.
async fn look_at_wanted(
    state: &AppState,
    cards: &LinkCards,
    budget: &mut Budget,
) -> Result<(), AppError> {
    while let Some(wanted) = store::next_wanted(&state.pool).await? {
        // However this one ends, whoever waits for it hears of it.
        let _ring = Ring(&cards.looked);
        // New ones come first, so once one may not be asked about, none may.
        if !budget.allows(wanted.need(), OffsetDateTime::now_utc()) {
            store::give_up_numbers(&state.pool).await?;
            break;
        }
        if !cards.may_ask(&wanted) {
            tracing::debug!(person = %wanted.person, "a link isn't looked at: too many lately");
            store::give_up(&state.pool, &wanted).await?;
            continue;
        }
        budget.spend();
        let now = OffsetDateTime::now_utc();
        let once_more = || {
            let may = budget.allows(wanted.need(), now) && cards.may_ask(&wanted);
            if may {
                budget.spend();
            }
            may
        };
        let answer = cards.github.look(&wanted.item, now, once_more).await;
        if let Some(count) = answer.count {
            budget.learn(count, now);
        }
        let card = match answer.said {
            Said::Shows(card) => Some(card),
            Said::Nothing => None,
            Said::NoAnswer => {
                try_later(state, &wanted).await?;
                continue;
            }
            Said::TooMuch(until) => {
                tracing::info!("GitHub has had enough requests for now: cards wait");
                budget.pause(until, now);
                try_later(state, &wanted).await?;
                return Ok(());
            }
        };
        let news = store::answered(&state.pool, wanted.id, card.as_deref()).await?;
        if !news && card.is_none() {
            continue;
        }
        tell_all(state, wanted.id).await?;
    }
    Ok(())
}

/// Tell the readers of the newest messages showing `item` which cards those show now.
async fn tell_all(state: &AppState, item: Uuid) -> Result<(), AppError> {
    for (channel, message) in store::shown_on(&state.pool, item).await? {
        tell(state, channel, message).await?;
    }
    Ok(())
}

/// Rings when it's dropped.
struct Ring<'a>(&'a Notify);

impl Drop for Ring<'_> {
    fn drop(&mut self) {
        self.0.notify_waiters();
    }
}

/// GitHub didn't answer about `wanted`: try again by and by, but not for someone who wanted to
/// know a number, who won't wait for that.
async fn try_later(state: &AppState, wanted: &store::Wanted) -> Result<(), sqlx::Error> {
    match wanted.cause {
        Cause::Number => store::give_up(&state.pool, wanted).await,
        Cause::Link | Cause::Visit => store::unanswered(&state.pool, wanted.id).await,
    }
}

/// Tell `channel`'s readers which cards `message` shows now.
async fn tell(state: &AppState, channel: ChannelId, message: MessageId) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    if let Some((change, audience)) = shown_now(&mut conn, channel, message).await? {
        publish(
            state,
            channel,
            &ServerFrame::LinkCardChanged(change),
            audience,
        );
    }
    Ok(())
}

/// `message`'s cards as they are, and who may hear of them: a reply only in a thread is
/// known only to apps that speak threads (ADR-0015). None for one that's gone.
async fn shown_now(
    conn: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
) -> Result<Option<(LinkCardsChange, Audience)>, sqlx::Error> {
    // The revision first: cards newer than it only come again.
    let row: Option<(i64, bool)> = sqlx::query_as(
        "SELECT rev, seq IS NULL FROM messages WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(message.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let Some((rev, thread_only)) = row else {
        return Ok(None);
    };
    let mut shown = store::cards(conn, &[message.as_uuid()]).await?;
    let change = LinkCardsChange {
        channel_id: channel,
        message_id: message,
        rev: rev.max(0) as u64,
        cards: shown.remove(&message.as_uuid()).unwrap_or_default(),
    };
    let audience = match thread_only {
        true => Audience::Threads,
        false => Audience::Everyone,
    };
    Ok(Some((change, audience)))
}
