//! Keeps a bot's panels up to date, a few pages at a time.
//!
//! The rules:
//! 1. **A page is drawn when it's due:** the panel is new there, something changed, `every` is
//!    over, or half of `fresh_for` is. Whoever has been due longest is next; four are drawn at
//!    once.
//! 2. **Nothing is drawn that couldn't be sent:** the server takes so many pages a minute,
//!    fewer new ones, and one every 2 seconds for a place. A page that can't be sent after all
//!    keeps its turn.
//! 3. **What goes wrong with one page is its own affair,** and nobody else waits: it isn't
//!    drawn, or the server won't have it. It waits 30 seconds, twice as long each time more, 8
//!    minutes at most; only 30 each time if the drawing couldn't reach the server. A page that
//!    breaks the server's rules is drawn when it's due, but not sent twice. If the panel is
//!    gone, the keeper looks anew where they are.
//! 4. **When the server fails at a page, everyone waits 15 seconds.** But it may be that page's
//!    fault. So it's drawn alone, when nothing else is due or being drawn; or after a minute,
//!    when nothing new is begun until it had its turn. If any other got through since it
//!    failed, it's drawn like the others, and failing again is its own affair.
//! 5. **Once the bot is connected again,** nobody waits for what went wrong before, and the
//!    keeper looks anew where the panels are.
//!
//! Pages are sent one after another. So while the server doesn't answer one, the others wait
//! until the client gives up, 10 seconds, and then the 15 of rule 4.
//!
//! Which channels have them comes from the server's list, asked at the start, when an event
//! says it changed, and now and then. Its `rev` tells whether a page is still the one sent
//! here: if the panel was added again, or another program wrote on it, it's drawn anew.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, sleep_until, timeout};
use yapp_domain::ChannelId;
use yapp_protocol::http::ErrorCode;
use yapp_protocol::panels::{BotPanelDto, SetPanelResponse};
use yapp_protocol::version::PANELS;

use super::newer::Newer;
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
/// Pages drawn at once.
const AT_ONCE: usize = 4;
const MINUTE: Duration = Duration::from_secs(60);
/// After something went wrong; twice as long after each time more, up to the longest.
const TRY_AGAIN: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(8 * 60);
/// For everyone when the server fails. Not longer: it's back any moment, and then everything
/// is due.
const AWAY: Duration = Duration::from_secs(15);
/// How long a page the server failed at lets the others go first.
const ASIDE: Duration = MINUTE;
/// A panel that's gone may be back: somebody took it away and added it again, say.
const LOOK_SOON: Duration = Duration::from_secs(60);
/// How often to ask where the panels are, in case an event was lost.
const LOOK: Duration = Duration::from_secs(10 * 60);

/// Whether a bot may have panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum May {
    /// And what it may show.
    Yes(Newer),
    /// Its scope `widgets` isn't approved, or not asked for.
    NoScope,
    /// The server is from before panels.
    OldServer,
}

/// What keeping panels takes of the server.
pub(crate) trait Server: Sync {
    /// Whether the bot may have panels there.
    fn takes_panels(&self) -> impl Future<Output = Result<May>> + Send;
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
    async fn takes_panels(&self) -> Result<May> {
        let me = self.me().await?;
        let has = |list: &[String], one: &str| list.iter().any(|s| s == one);
        Ok(if !has(&me.features, PANELS) {
            May::OldServer
        } else if has(&me.scopes, "widgets") {
            May::Yes(Newer::of(&me.features))
        } else {
            May::NoScope
        })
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

/// A page as it was drawn, or why it wasn't.
type Drawn = std::result::Result<Option<PanelPage>, NotDrawn>;

/// Why there's no page.
enum NotDrawn {
    /// The bot's own code said so; or the server, which it asked for something.
    Failed(Error),
    /// It hung or panicked.
    Broke(String),
}

impl std::fmt::Display for NotDrawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotDrawn::Failed(e) => e.fmt(f),
            NotDrawn::Broke(why) => f.write_str(why),
        }
    }
}

/// A page being drawn.
#[derive(Clone, Copy)]
struct Draw {
    /// What an earlier one made is for a panel that was taken away since.
    number: u64,
    /// Since when it was due: its turn, if it can't be sent now.
    since: Instant,
    /// It may be sent as a new page: there's a slot kept for it.
    as_new: bool,
}

/// When a page is drawn that's due. One the server failed at is drawn alone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// It was set aside, and has waited long enough.
    Before,
    Among,
    /// It's set aside.
    After,
}

/// A place a panel is in.
struct Place {
    /// The page's `rev`, as the server said last.
    rev: u64,
    /// Since when, or from when, it's to be drawn again.
    due: Option<Instant>,
    drawing: Option<Draw>,
    /// Not before: a page was just drawn here.
    apart: Option<Instant>,
    /// Nor before this: something went wrong with it.
    waits: Option<Instant>,
    /// How often in a row its page came to nothing.
    failed: u32,
    /// The server failed at it, when so many pages had got through. While none has since,
    /// it's set aside.
    server_failed: Option<u64>,
    /// What's on it, if that was sent here; `None` inside for nothing.
    shows: Option<Option<PanelPage>>,
    /// When that must be sent again to stay true.
    renew: Option<Instant>,
    /// It was up for that, and is another page by now: it waits for a new one's slot.
    turned_new: bool,
    /// What the server wouldn't have: not sent twice.
    refused: Option<PanelPage>,
}

impl Place {
    fn new(rev: u64, now: Instant) -> Place {
        Place {
            rev,
            due: Some(now),
            drawing: None,
            apart: None,
            waits: None,
            failed: 0,
            server_failed: None,
            shows: None,
            renew: None,
            turned_new: false,
            refused: None,
        }
    }

    /// When it's due and may be drawn, if it is.
    fn next(&self) -> Option<Instant> {
        let due = self.due.filter(|_| self.drawing.is_none())?;
        let rests = [self.apart, self.waits].into_iter().flatten();
        Some(rests.fold(due, Instant::max))
    }

    /// Whether it goes before the others, among them or after them at `now`, with `through`
    /// pages got through; and since when it waits.
    fn turn(&self, through: u64, now: Instant) -> (Rank, Option<Instant>) {
        let rank = match self.due {
            _ if self.server_failed != Some(through) => Rank::Among,
            Some(due) if due + ASIDE <= now => Rank::Before,
            _ => Rank::After,
        };
        (rank, self.due)
    }

    /// What it shows is about to be too old.
    fn must_renew(&self, now: Instant) -> bool {
        self.renew.is_some_and(|renew| renew <= now)
    }

    /// This page came to nothing at `now`: wait, longer each time.
    fn wait(&mut self, now: Instant) {
        let longer = TRY_AGAIN * 2_u32.saturating_pow(self.failed.min(8));
        self.failed += 1;
        self.wait_until(now + longer.min(LONGEST_WAIT));
    }

    fn wait_until(&mut self, until: Instant) {
        (self.waits, self.due) = (Some(until), Some(until));
    }

    /// The bot is connected again at `now`: what went wrong before counts for nothing.
    fn start_afresh(&mut self, now: Instant) {
        if self.waits.take().is_some() {
            self.due = Some(now);
        }
        (self.failed, self.server_failed) = (0, None);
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
    /// What it said they may show.
    newer: Newer,
    places: BTreeMap<Key, Place>,
    drawing: JoinSet<(Key, Draw, Drawn)>,
    /// How many were begun.
    draws: u64,
    /// How many of them had begun when the bot was connected last.
    draws_before: u64,
    /// How many pages the server took.
    through: u64,
    look: Instant,
    /// Nothing is sent before: the server said so.
    pause: Instant,
    /// Nor before this, since it failed; over once the bot is connected again.
    away: Option<Instant>,
    sent: VecDeque<Instant>,
    new: VecDeque<Instant>,
    /// What the log said already.
    said: BTreeSet<String>,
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
            newer: Newer::default(),
            places: BTreeMap::new(),
            drawing: JoinSet::new(),
            draws: 0,
            draws_before: 0,
            through: 0,
            look: now,
            pause: now,
            away: None,
            sent: VecDeque::new(),
            new: VecDeque::new(),
            said: BTreeSet::new(),
        }
    }

    /// For as long as it's polled.
    pub(crate) async fn run(mut self) -> Infallible {
        loop {
            self.hear();
            if self.look <= Instant::now() {
                self.look_where().await;
                continue;
            }
            let next = self.start_drawing();
            let until = next.map_or(self.look, |at| at.min(self.look));
            tokio::select! {
                Some(drawn) = self.drawing.join_next() => self.drawn(drawn).await,
                () = sleep_until(until) => {}
                () = self.bell.rung.notified() => {}
            }
        }
    }

    /// Take in what changed since.
    fn hear(&mut self) {
        let now = Instant::now();
        if self.bell.moved.swap(false, Ordering::Relaxed) {
            self.look = now;
        }
        if self.bell.back.swap(false, Ordering::Relaxed) {
            (self.look, self.away) = (now, None);
            // The server may be another version now.
            self.may = false;
            self.draws_before = self.draws;
            self.places.values_mut().for_each(|p| p.start_afresh(now));
        }
        for (i, panel) in self.panels.iter().enumerate() {
            let changed = std::mem::take(&mut *panel.channels());
            for ((of, channel), place) in &mut self.places {
                if *of == i && (changed.all || changed.some.contains(channel)) {
                    // Who waited already goes on waiting since then.
                    place.due = earlier(place.due, Some(now));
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
                let now = Instant::now();
                self.look = now + told_to_wait(&e).unwrap_or(TRY_AGAIN);
                // What it may do is asked again.
                self.may &= !e.is(ErrorCode::MissingScope);
            }
        }
    }

    /// Where the bot's panels are; none if it can't have any here. That may be no mistake: a
    /// newer version can wait for an admin's yes, and an older server knows no panels.
    async fn list(&mut self) -> Result<Option<Vec<BotPanelDto>>> {
        if !self.may {
            let may = self.server.takes_panels().await?;
            self.may = matches!(may, May::Yes(_));
            match may {
                May::Yes(newer) => self.newer = newer,
                May::NoScope => self.say_once(NO_SCOPE.to_owned()),
                May::OldServer => self.say_once(OLD_SERVER.to_owned()),
            }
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
                self.say_once(unknown_panel(&panel_id, self.panels));
                continue;
            };
            let key = (i, channel_id);
            let place = match before.remove(&key) {
                Some(same) if same.rev == rev => same,
                // Being drawn for how it was: that page is as good for how it is.
                Some(other) => Place {
                    drawing: other.drawing,
                    ..Place::new(rev, now)
                },
                None => Place::new(rev, now),
            };
            self.places.insert(key, place);
        }
    }

    fn say_once(&mut self, what: String) {
        if !self.said.contains(&what) {
            tracing::warn!("{what}");
            self.said.insert(what);
        }
    }

    /// Start to draw what's due, as much as may be sent; and when there's more to do, if
    /// that isn't when one of these is done.
    fn start_drawing(&mut self) -> Option<Instant> {
        while self.drawing.len() < AT_ONCE {
            let now = Instant::now();
            if self.draws_alone() {
                return None;
            }
            // What's being drawn may all have to be sent.
            let busy = self.drawing.len();
            let sent = free_at(&mut self.sent, SENT - busy, now).max(self.not_before(now));
            let kept = self.slots_kept();
            let new = sent.max(free_at(&mut self.new, NEW - kept, now));
            let next = self.places.iter().filter_map(|(key, place)| {
                // The same page once more isn't a new one.
                let renews = place.must_renew(now) && !place.turned_new;
                let room = if renews { sent } else { new };
                Some((place.next()?.max(room), place.turn(self.through, now), *key))
            });
            let (may, later): (Vec<_>, Vec<_>) = next.partition(|(at, ..)| *at <= now);
            let first = may.into_iter().min_by_key(|(_, turn, _)| *turn);
            match first {
                Some((_, (rank, _), key)) if rank == Rank::Among || busy == 0 => {
                    self.draw(key, new <= now);
                }
                _ => return later.into_iter().map(|(at, ..)| at).min(),
            }
        }
        None
    }

    /// A page is being drawn that the server failed at.
    fn draws_alone(&self) -> bool {
        let mut drawing = self.places.values().filter(|p| p.drawing.is_some());
        drawing.any(|place| place.server_failed == Some(self.through))
    }

    /// How many pages being drawn may be sent as new ones.
    fn slots_kept(&self) -> usize {
        let drawing = self.places.values().filter_map(|place| place.drawing);
        drawing.filter(|draw| draw.as_new).count()
    }

    /// Draw the page at `key`, on a task of its own.
    fn draw(&mut self, key: Key, as_new: bool) {
        let Some(place) = self.places.get_mut(&key) else {
            return;
        };
        self.draws += 1;
        let draw = Draw {
            number: self.draws,
            since: place.due.unwrap_or_else(Instant::now),
            as_new,
        };
        (place.drawing, place.due, place.waits) = (Some(draw), None, None);
        let (panel, client) = (self.panels[key.0].clone(), self.client.clone());
        self.drawing.spawn(async move {
            // On one more: a page that panics takes nothing with it, not even its place. That
            // may be the bot's own code before it gets to its `async`.
            let mut task = JoinSet::new();
            task.spawn(async move { (panel.draw)(client, key.1).await });
            let page = match timeout(DRAWING, task.join_next()).await {
                Ok(Some(Ok(page))) => page.map_err(NotDrawn::Failed),
                Ok(Some(Err(e))) => Err(NotDrawn::Broke(e.to_string())),
                Ok(None) => Err(NotDrawn::Broke("nothing drew it".into())),
                Err(_) => {
                    let most = DRAWING.as_secs();
                    Err(NotDrawn::Broke(format!("it took more than {most} seconds")))
                }
            };
            (key, draw, page)
        });
    }

    /// Nothing is sent before this.
    fn not_before(&self, now: Instant) -> Instant {
        self.pause.max(self.away.unwrap_or(now))
    }

    /// A page was drawn: send it, if there's something new to it.
    async fn drawn(&mut self, drawn: std::result::Result<(Key, Draw, Drawn), JoinError>) {
        // The task above can't panic, and nobody aborts it.
        let Ok((key, draw, drawn)) = drawn else {
            return;
        };
        let (i, channel) = key;
        let panel = &self.panels[i];
        let now = Instant::now();
        let may_go = self.not_before(now) <= now;
        // The panel may be gone meanwhile, or gone and added again.
        let place = self.places.get_mut(&key);
        let Some(place) =
            place.filter(|place| place.drawing.is_some_and(|by| by.number == draw.number))
        else {
            return;
        };
        place.drawing = None;
        place.apart = Some(now + APART);
        let page = match drawn {
            Ok(page) => page,
            Err(why) => {
                tracing::warn!(panel = panel.id(), %channel, %why, "a panel's page wasn't drawn");
                match why {
                    NotDrawn::Failed(e) if e.is_trouble() => {
                        let before = draw.number <= self.draws_before;
                        place.wait_until(if before { now } else { now + TRY_AGAIN });
                    }
                    _ => place.wait(now),
                }
                return;
            }
        };
        let (page, less) = page.map_or((None, None), |page| {
            let (page, less) = self.newer.without(page);
            (Some(page), less)
        });
        if let Some(less) = less.filter(|less| !self.said.contains(*less)) {
            tracing::warn!("{less}");
            self.said.insert(less.to_owned());
        }
        // It may have changed again while it was drawn: then it's due already.
        let changed = place.due;
        let every = |now: Instant| panel.every.map(|every| now + every);
        place.due = earlier(changed, earlier(every(now), place.renew));
        let known = place.shows.as_ref() == Some(&page);
        if (known && !place.must_renew(now)) || (page.is_some() && place.refused == page) {
            (place.failed, place.turned_new) = (0, false);
            return;
        }
        place.turned_new = !known;
        // It can't go now: it was up for renewal and turned out to be another page, or the
        // server got into trouble meanwhile. It's drawn again when it can, in its turn.
        if !may_go || !(known || draw.as_new) {
            place.due = Some(draw.since);
            return;
        }

        let sent = match page.clone() {
            Some(page) => self.server.set(channel, panel.id(), page).await,
            None => {
                let rev = self.server.clear(channel, panel.id()).await;
                rev.map(|rev| SetPanelResponse {
                    rev,
                    changed: rev != place.rev,
                    mended: Vec::new(),
                })
            }
        };
        let now = Instant::now();
        place.apart = Some(now + APART);
        self.sent.push_back(now);
        // The server has the last word on what's new to it: it may have this page from before
        // the bot started again.
        if sent.as_ref().map_or(!known, |answer| answer.changed) {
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
                self.through += 1;
                place.rev = answer.rev;
                place.renew = holds.map(|s| now + Duration::from_secs(s.into()) / 2);
                place.due = earlier(changed, earlier(every(now), place.renew));
                place.shows = Some(page);
                place.refused = None;
                (place.failed, place.turned_new) = (0, false);
                place.server_failed = None;
            }
            Err(e) => {
                tracing::warn!(panel = panel.id(), %channel, error = %e, "a panel's page wasn't sent");
                match e {
                    Error::Page(_) => {
                        place.refused = page;
                        // The last good one stays, and fades when it isn't true any more.
                        place.renew = None;
                        place.due = earlier(changed, every(now));
                    }
                    // Somebody took the panel away, or the bot may have none now.
                    Error::Api {
                        status: 403 | 404, ..
                    } => {
                        self.places.remove(&key);
                        self.may = false;
                        self.look = self.look.min(now + LOOK_SOON);
                    }
                    e => match told_to_wait(&e) {
                        Some(wait) if e.is(ErrorCode::RateLimited) => {
                            self.pause = now + wait;
                            place.due = Some(draw.since);
                        }
                        // Others got through since the last time, so it's this page.
                        _ if place.server_failed.is_some_and(|then| then < self.through) => {
                            place.wait(now);
                        }
                        _ if e.is_trouble() => {
                            self.away = Some(now + AWAY);
                            place.server_failed = Some(self.through);
                            place.due = Some(now);
                        }
                        _ => place.wait(now),
                    },
                }
            }
        }
    }
}

const NO_SCOPE: &str = "This bot has a panel, but it may not show it yet. Put \"widgets\" in \
    `scopes` in the manifest (yapp-app.toml) if it isn't there, and raise `version`. Then an \
    admin of the workspace has to approve the new version, in Settings, Apps.";
const OLD_SERVER: &str = "This bot has a panel, but this YAPP server is too old to show panels. \
    Everything else works. The panel comes once the server is updated and the bot started again.";
/// What a bot is told that gets its events as webhooks and forgot [`crate::Bot::keep_panels`].
pub(crate) const NOT_KEPT: &str = "This bot has a panel, but nothing keeps it up to date, so it \
    stays empty. A bot that gets webhooks has to do that itself: start `bot.keep_panels()` on a \
    task of its own (`tokio::spawn`) beside its web server.";

/// What the log says about a panel people added that the bot doesn't draw.
fn unknown_panel(id: &str, panels: &[Panel]) -> String {
    let drawn: Vec<String> = panels.iter().map(|p| format!("\"{}\"", p.id())).collect();
    format!(
        "Somebody added this bot's panel \"{id}\", but the bot draws only {}, so it stays \
         empty. The name in `Panel::new(…)` must be the `id` of the panel's [[widgets]] in the \
         manifest (yapp-app.toml).",
        drawn.join(" and ")
    )
}

/// How long the server said to wait, if it did.
fn told_to_wait(e: &Error) -> Option<Duration> {
    match e {
        Error::Api {
            retry_after: Some(wait),
            ..
        } => Some((*wait).max(Duration::from_secs(1))),
        _ => None,
    }
}

fn earlier(one: Option<Instant>, other: Option<Instant>) -> Option<Instant> {
    one.into_iter().chain(other).min()
}

/// When there may be one more, of `most` a minute.
fn free_at(uses: &mut VecDeque<Instant>, most: usize, now: Instant) -> Instant {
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use yapp_protocol::panels::PanelState;

    use super::*;
    use crate::secret::BotToken;

    struct Has(May, &'static str);

    impl Server for Has {
        async fn takes_panels(&self) -> Result<May> {
            Ok(self.0)
        }

        async fn panels(&self) -> Result<Vec<BotPanelDto>> {
            Ok(vec![BotPanelDto {
                channel_id: ChannelId::new(),
                panel_id: self.1.into(),
                state: PanelState::Shown,
                rev: 1,
            }])
        }

        async fn set(&self, _: ChannelId, _: &str, _: PanelPage) -> Result<SetPanelResponse> {
            Err(Error::Expired)
        }

        async fn clear(&self, _: ChannelId, _: &str) -> Result<u64> {
            Err(Error::Expired)
        }
    }

    /// Each is a mistake that shows as an empty panel, or none, and nothing else.
    #[tokio::test]
    async fn what_keeps_a_panel_empty_is_said_once() {
        let token = BotToken::new("yapp_b_test-token").unwrap();
        let client = Client::new("http://127.0.0.1:7171", token).unwrap();
        let panels = [Panel::new("list", |_, _| async { Ok(PanelPage::new()) })];
        let bell = Bell::default();
        let cases = [
            (Has(May::Yes(Newer::default()), "list"), None),
            (
                Has(May::Yes(Newer::default()), "lsit"),
                Some(["\"lsit\"", "only \"list\""]),
            ),
            (Has(May::NoScope, ""), Some(["\"widgets\"", "`scopes`"])),
            (Has(May::OldServer, ""), Some(["too old", "updated"])),
        ];
        for (server, words) in cases {
            let mut keeper = Keeper::new(&panels, &bell, &client, &server);
            keeper.look_where().await;
            keeper.look_where().await;
            let said: Vec<&String> = keeper.said.iter().collect();
            match words {
                None => assert!(said.is_empty(), "{said:?}"),
                Some(words) => {
                    assert_eq!(said.len(), 1, "{said:?}");
                    assert!(words.iter().all(|word| said[0].contains(word)), "{said:?}");
                }
            }
        }
    }
}
