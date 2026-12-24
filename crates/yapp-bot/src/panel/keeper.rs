//! Keeps a bot's panels up to date, one page after another.
//!
//! Which channels have them comes from the server's list, asked at the start, when an event
//! says it changed, and now and then. Its `rev` tells whether a page is still the one sent
//! here: if the panel was added again, or another program wrote on it, it's drawn anew.

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};
use yapp_domain::ChannelId;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::panels::{BotPanelDto, SetPanelResponse};
use yapp_protocol::version::PANELS;

use super::{Bell, Panel, PanelPage};
use crate::api::Client;
use crate::error::{Error, Result};

/// How long drawing one page may take.
const DRAWING: Duration = Duration::from_secs(20);
/// Between two pages for the same place: the server takes one every 2 seconds.
const APART: Duration = Duration::from_millis(2_100);
/// Pages sent in a minute, and those of them that are new: a little under the server's 60
/// and 20.
const SENT: usize = 50;
const NEW: usize = 18;
const MINUTE: Duration = Duration::from_secs(60);
/// After something went wrong.
const TRY_AGAIN: Duration = Duration::from_secs(30);
/// How often to ask where the panels are, in case an event was lost.
const LOOK: Duration = Duration::from_secs(10 * 60);

/// What keeping panels takes of the server.
pub(crate) trait Server: Sync {
    /// Whether it knows panels, and the bot may have them.
    fn takes_panels(&self) -> impl Future<Output = Result<bool>> + Send;
    fn panels(&self) -> impl Future<Output = Result<Vec<BotPanelDto>>> + Send;
    fn set(
        &self,
        channel: ChannelId,
        panel: &str,
        page: PanelPage,
    ) -> impl Future<Output = Result<SetPanelResponse>> + Send;
    /// Answers the panel's new `rev`.
    fn clear(&self, channel: ChannelId, panel: &str) -> impl Future<Output = Result<u64>> + Send;
}

impl Server for Client {
    async fn takes_panels(&self) -> Result<bool> {
        let me = self.me().await?;
        Ok(me.features.iter().any(|f| f == PANELS) && me.scopes.iter().any(|s| s == "widgets"))
    }

    async fn panels(&self) -> Result<Vec<BotPanelDto>> {
        Client::panels(self).await
    }

    async fn set(
        &self,
        channel: ChannelId,
        panel: &str,
        page: PanelPage,
    ) -> Result<SetPanelResponse> {
        self.set_panel(channel, panel, page).await
    }

    async fn clear(&self, channel: ChannelId, panel: &str) -> Result<u64> {
        self.clear_panel(channel, panel).await
    }
}

/// Which of the bot's panels, and where.
type Key = (usize, ChannelId);

/// A place a panel is in.
struct Place {
    /// The page's `rev`, as the server said last.
    rev: u64,
    /// When to draw it again.
    due: Option<Instant>,
    /// When it was last drawn.
    drawn: Option<Instant>,
    /// What's on it, if that was sent here; `None` inside for nothing.
    shows: Option<Option<PanelPage>>,
    /// When that must be sent again to stay true.
    renew: Option<Instant>,
    /// What the server wouldn't have: not sent twice.
    refused: Option<PanelPage>,
}

impl Place {
    fn new(rev: u64, now: Instant) -> Place {
        Place {
            rev,
            due: Some(now),
            drawn: None,
            shows: None,
            renew: None,
            refused: None,
        }
    }

    /// When it may be drawn, if it's due.
    fn next(&self) -> Option<Instant> {
        let may = self.drawn.map(|at| at + APART);
        self.due.map(|due| may.map_or(due, |may| may.max(due)))
    }
}

pub(crate) struct Keeper<'a, S> {
    panels: &'a [Panel],
    bell: &'a Bell,
    /// For the pages.
    client: &'a Client,
    server: &'a S,
    /// The server said that the bot may have panels.
    may: bool,
    places: BTreeMap<Key, Place>,
    look: Instant,
    /// Nothing is sent before: the server said so.
    pause: Instant,
    sent: VecDeque<Instant>,
    new: VecDeque<Instant>,
}

impl<'a, S: Server> Keeper<'a, S> {
    pub(crate) fn new(
        panels: &'a [Panel],
        bell: &'a Bell,
        client: &'a Client,
        server: &'a S,
    ) -> Self {
        let now = Instant::now();
        Keeper {
            panels,
            bell,
            client,
            server,
            may: false,
            places: BTreeMap::new(),
            look: now,
            pause: now,
            sent: VecDeque::new(),
            new: VecDeque::new(),
        }
    }

    /// For as long as it's polled.
    pub(crate) async fn run(mut self) -> Infallible {
        loop {
            self.hear();
            let now = Instant::now();
            if self.look <= now {
                self.look_where().await;
                continue;
            }
            let room = self.pause.max(free_at(&mut self.sent, SENT));
            let next = self.places.iter();
            let next = next.filter_map(|(key, place)| Some((place.next()?.max(room), *key)));
            match next.min() {
                Some((at, key)) if at <= now => self.draw(key).await,
                next => {
                    let until = next.map_or(self.look, |(at, _)| at.min(self.look));
                    tokio::select! {
                        () = sleep_until(until) => {}
                        () = self.bell.rung.notified() => {}
                    }
                }
            }
        }
    }

    /// Take in what changed since.
    fn hear(&mut self) {
        let now = Instant::now();
        if self.bell.moved.swap(false, Ordering::Relaxed) {
            self.look = now;
        }
        for (i, panel) in self.panels.iter().enumerate() {
            let changed = std::mem::take(&mut *panel.channels());
            for ((of, channel), place) in &mut self.places {
                if *of == i && (changed.all || changed.some.contains(channel)) {
                    place.due = Some(now);
                }
            }
        }
    }

    /// Ask where the panels are.
    async fn look_where(&mut self) {
        self.look = Instant::now() + LOOK;
        match self.list().await {
            Ok(Some(list)) => self.found(list),
            Ok(None) => self.places.clear(),
            Err(e) => {
                tracing::warn!(error = %e, "can't ask where the bot's panels are");
                self.look = Instant::now() + waiting(&e);
                // What it may do is asked again.
                self.may &= !e.is(ErrorCode::MissingScope);
            }
        }
    }

    /// Where the bot's panels are; none if it can't have any here. That's no mistake: a
    /// newer version may wait for an admin's yes, and an older server knows no panels.
    async fn list(&mut self) -> Result<Option<Vec<BotPanelDto>>> {
        if !self.may {
            self.may = self.server.takes_panels().await?;
        }
        match self.may {
            true => self.server.panels().await.map(Some),
            false => Ok(None),
        }
    }

    fn found(&mut self, list: Vec<BotPanelDto>) {
        let now = Instant::now();
        let mut before = std::mem::take(&mut self.places);
        for BotPanelDto {
            channel_id,
            panel_id,
            rev,
            ..
        } in list
        {
            let Some(i) = self.panels.iter().position(|p| p.id() == panel_id) else {
                tracing::debug!(
                    panel = panel_id,
                    "a panel of the manifest that no `Bot::panel` keeps"
                );
                continue;
            };
            let key = (i, channel_id);
            let same = before.remove(&key).filter(|place| place.rev == rev);
            let place = same.unwrap_or_else(|| Place::new(rev, now));
            self.places.insert(key, place);
        }
    }

    /// Draw the page at `key`, and send it if there's something new to it.
    async fn draw(&mut self, key: Key) {
        let (i, channel) = key;
        let panel = &self.panels[i];
        let drawn = drawn(panel, self.client.clone(), channel).await;
        let new_at = free_at(&mut self.new, NEW);
        let now = Instant::now();
        let Some(place) = self.places.get_mut(&key) else {
            return;
        };
        place.drawn = Some(now);
        place.due = earlier(panel.every.map(|every| now + every), place.renew);
        let page = match drawn {
            Ok(page) => page,
            Err(why) => {
                tracing::warn!(panel = panel.id(), %channel, why, "a panel's page wasn't drawn");
                place.due = Some(now + TRY_AGAIN);
                return;
            }
        };
        let known = place.shows.as_ref() == Some(&page);
        if known && place.renew.is_none_or(|renew| renew > now) {
            return;
        }
        if page.is_some() && place.refused == page {
            return;
        }
        if !known && new_at > now {
            place.due = Some(new_at);
            return;
        }

        let sent = match page.clone() {
            Some(page) => self.server.set(channel, panel.id(), page).await,
            None => {
                let rev = self.server.clear(channel, panel.id()).await;
                rev.map(|rev| SetPanelResponse {
                    rev,
                    changed: true,
                    mended: Vec::new(),
                })
            }
        };
        let now = Instant::now();
        place.drawn = Some(now);
        self.sent.push_back(now);
        if !known {
            self.new.push_back(now);
        }
        match sent {
            Ok(answer) => {
                for mended in answer.mended {
                    tracing::info!(
                        panel = panel.id(), %channel, at = mended.at,
                        "{} {}", mended.what, mended.fix
                    );
                }
                let holds = page.as_ref().and_then(|page| page.fresh_for);
                place.rev = answer.rev;
                place.renew = holds.map(|s| now + Duration::from_secs(s.into()) / 2);
                place.due = earlier(panel.every.map(|every| now + every), place.renew);
                place.shows = Some(page);
                place.refused = None;
            }
            Err(e) => {
                tracing::warn!(panel = panel.id(), %channel, error = %e, "a panel's page wasn't sent");
                match e {
                    Error::Page(_) => {
                        place.refused = page;
                        // The last good one stays, and fades when it isn't true any more.
                        place.renew = None;
                        place.due = panel.every.map(|every| now + every);
                    }
                    // Somebody took the panel away, or the bot may have none now.
                    Error::Api {
                        status: 403 | 404, ..
                    } => {
                        self.places.remove(&key);
                        self.may = false;
                    }
                    Error::Api {
                        code: ErrorCode::RateLimited,
                        ..
                    } => {
                        self.pause = now + waiting(&e);
                        place.due = Some(now);
                    }
                    e => place.due = Some(now + waiting(&e)),
                }
            }
        }
    }
}

/// `panel`'s page for `channel`, or why there's none. On a task of its own: a page that
/// panics or never ends stops nothing else.
async fn drawn(
    panel: &Panel,
    client: Client,
    channel: ChannelId,
) -> std::result::Result<Option<PanelPage>, String> {
    let mut task = JoinSet::new();
    task.spawn((panel.draw)(client, channel));
    match timeout(DRAWING, task.join_next()).await {
        Ok(Some(Ok(page))) => page.map_err(|e| e.to_string()),
        Ok(Some(Err(e))) => Err(e.to_string()),
        Ok(None) => Err("nothing drew it".into()),
        Err(_) => Err(format!("it took more than {} seconds", DRAWING.as_secs())),
    }
}

/// How long to wait after `e`.
fn waiting(e: &Error) -> Duration {
    match e {
        Error::Api {
            retry_after: Some(wait),
            ..
        } => (*wait).max(Duration::from_secs(1)),
        _ => TRY_AGAIN,
    }
}

fn earlier(one: Option<Instant>, other: Option<Instant>) -> Option<Instant> {
    one.into_iter().chain(other).min()
}

/// When there may be one more, of `most` a minute.
fn free_at(uses: &mut VecDeque<Instant>, most: usize) -> Instant {
    let now = Instant::now();
    while uses
        .front()
        .is_some_and(|at| now.duration_since(*at) >= MINUTE)
    {
        uses.pop_front();
    }
    match uses.len().checked_sub(most) {
        Some(over) => uses[over] + MINUTE,
        None => now,
    }
}
