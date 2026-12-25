//! Keeps a bot's panels up to date, a few pages at a time.
//!
//! Whoever waited longest is next, and a page is drawn only when it could also be sent. So
//! one busy channel takes no more than its turn, and one that hangs holds up nobody for long.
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
/// A panel that's gone may be back: somebody took it away and added it again, say.
const LOOK_SOON: Duration = Duration::from_secs(60);
/// How often to ask where the panels are, in case an event was lost.
const LOOK: Duration = Duration::from_secs(10 * 60);

/// Whether a bot may have panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum May {
    Yes,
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
            May::Yes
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
type Drawn = std::result::Result<Option<PanelPage>, String>;

/// A place a panel is in.
struct Place {
    /// The page's `rev`, as the server said last.
    rev: u64,
    /// Since when, or from when, it's to be drawn again.
    due: Option<Instant>,
    /// It's being drawn.
    drawing: bool,
    /// Not before: a page was just drawn here, or something went wrong.
    rest: Option<Instant>,
    /// How often in a row something went wrong.
    failed: u32,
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
            drawing: false,
            rest: None,
            failed: 0,
            shows: None,
            renew: None,
            refused: None,
        }
    }

    /// When it's due and may be drawn, if it is.
    fn next(&self) -> Option<Instant> {
        let due = self.due.filter(|_| !self.drawing)?;
        Some(self.rest.map_or(due, |rest| rest.max(due)))
    }

    /// What it shows is about to be too old.
    fn must_renew(&self, now: Instant) -> bool {
        self.renew.is_some_and(|renew| renew <= now)
    }

    /// Something went wrong at `now`: wait, longer each time.
    fn wait(&mut self, now: Instant) {
        let longer = TRY_AGAIN * 2_u32.saturating_pow(self.failed.min(8));
        self.failed += 1;
        let until = now + longer.min(LONGEST_WAIT);
        (self.rest, self.due) = (Some(until), Some(until));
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
    drawing: JoinSet<(Key, Drawn)>,
    look: Instant,
    /// Nothing is sent before: the server said so.
    pause: Instant,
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
            places: BTreeMap::new(),
            drawing: JoinSet::new(),
            look: now,
            pause: now,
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
                self.look = Instant::now() + told_to_wait(&e).unwrap_or(TRY_AGAIN);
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
            self.may = may == May::Yes;
            match may {
                May::Yes => {}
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
            // What's being drawn may all have to be sent.
            let busy = self.drawing.len();
            let sent = self.pause.max(free_at(&mut self.sent, SENT - busy, now));
            let new = sent.max(free_at(&mut self.new, NEW - busy, now));
            let next = self.places.iter().filter_map(|(key, place)| {
                // The same page once more isn't a new one.
                let room = if place.must_renew(now) { sent } else { new };
                Some((place.next()?.max(room), place.due, *key))
            });
            let next: Vec<_> = next.collect();
            let may = next.iter().filter(|(at, ..)| *at <= now);
            let Some((_, _, key)) = may.min_by_key(|(_, due, _)| *due) else {
                return next.iter().map(|(at, ..)| *at).min();
            };
            self.draw(*key);
        }
        None
    }

    /// Draw the page at `key`, on a task of its own.
    fn draw(&mut self, key: Key) {
        let Some(place) = self.places.get_mut(&key) else {
            return;
        };
        (place.drawing, place.due) = (true, None);
        let page = (self.panels[key.0].draw)(self.client.clone(), key.1);
        self.drawing.spawn(async move {
            // On one more: a page that panics takes nothing with it, not even its place.
            let mut task = JoinSet::new();
            task.spawn(page);
            let page = match timeout(DRAWING, task.join_next()).await {
                Ok(Some(Ok(page))) => page.map_err(|e| e.to_string()),
                Ok(Some(Err(e))) => Err(e.to_string()),
                Ok(None) => Err("nothing drew it".into()),
                Err(_) => Err(format!("it took more than {} seconds", DRAWING.as_secs())),
            };
            (key, page)
        });
    }

    /// A page was drawn: send it, if there's something new to it.
    async fn drawn(&mut self, drawn: std::result::Result<(Key, Drawn), JoinError>) {
        // The task above can't panic, and nobody aborts it.
        let Ok((key, drawn)) = drawn else { return };
        let (i, channel) = key;
        let panel = &self.panels[i];
        let now = Instant::now();
        let new_at = free_at(&mut self.new, NEW, now);
        // The panel may be gone meanwhile.
        let Some(place) = self.places.get_mut(&key) else {
            return;
        };
        place.drawing = false;
        place.rest = Some(now + APART);
        let page = match drawn {
            Ok(page) => page,
            Err(why) => {
                tracing::warn!(panel = panel.id(), %channel, why, "a panel's page wasn't drawn");
                place.wait(now);
                return;
            }
        };
        // It may have changed again while it was drawn: then it's due already.
        let every = |now: Instant| panel.every.map(|every| now + every);
        place.due = earlier(place.due, earlier(every(now), place.renew));
        let known = place.shows.as_ref() == Some(&page);
        if (known && !place.must_renew(now)) || (page.is_some() && place.refused == page) {
            place.failed = 0;
            return;
        }
        // Only what was drawn to be renewed, and turned out to be another page.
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
                    changed: rev != place.rev,
                    mended: Vec::new(),
                })
            }
        };
        let now = Instant::now();
        place.rest = Some(now + APART);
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
                let again = place.due.filter(|due| *due <= now);
                place.rev = answer.rev;
                place.renew = holds.map(|s| now + Duration::from_secs(s.into()) / 2);
                place.due = earlier(again, earlier(every(now), place.renew));
                place.shows = Some(page);
                place.refused = None;
                place.failed = 0;
            }
            Err(e) => {
                tracing::warn!(panel = panel.id(), %channel, error = %e, "a panel's page wasn't sent");
                match e {
                    Error::Page(_) => {
                        place.refused = page;
                        // The last good one stays, and fades when it isn't true any more.
                        place.renew = None;
                        place.due = every(now);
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
            (Has(May::Yes, "list"), None),
            (Has(May::Yes, "lsit"), Some(["\"lsit\"", "only \"list\""])),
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
