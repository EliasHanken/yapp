//! Lines that come live (`lines.live.v1`, docs/plans/2026-12-25-lines-and-charts.md, section 3):
//! following a sheet of a panel while it's shown. [`ClientHandle::follow_lines`] begins it, and
//! dropping what that gives ends it: the server hears at once that nobody looks here any more.
//!
//! - Asked when it begins, every minute while it goes on, once the connection is back, and
//!   whenever the numbers show that something is missing ([`sheet`]). A server that says to wait
//!   is waited for; whoever follows stays among those who do.
//! - Everything is in memory only, the newest [`ROWS`](sheet::ROWS) lines at most, and gone with
//!   the [`Following`]. Whoever may not see the lines any more has none of them left here either.
//! - Lines are never logged.

mod sheet;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::lines::Line;
use yapp_protocol::live_lines::{LinesAnswer, LinesPart};
use yapp_protocol::panels::PanelDto;

use self::sheet::{Ask, Sheet};
use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::Result;
use crate::panels::{PanelKey, a_moment};

/// How often it's asked while all is well: the server forgets who didn't for 90 s.
const EVERY: Duration = Duration::from_secs(60);
/// As many look as may: maybe somebody leaves.
const WHILE_FULL: Duration = Duration::from_secs(20);
/// Between two questions about one sheet, at least.
const APART: Duration = Duration::from_millis(500);
/// How long something that's missing may still be on its way.
const SOON: Duration = Duration::from_secs(1);
/// Waits after no answer came, doubling up to the longest.
const AGAIN_FIRST: Duration = Duration::from_secs(1);
const AGAIN_LONGEST: Duration = Duration::from_secs(30);

/// Which live sheet: of which panel, in which channel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinesPlace {
    pub channel: ChannelId,
    pub panel: PanelKey,
    /// Its id on the panel's page.
    pub sheet: String,
}

impl LinesPlace {
    pub(crate) fn of(
        channel: ChannelId,
        installation: InstallationId,
        panel: String,
        sheet: String,
    ) -> LinesPlace {
        let panel = PanelKey {
            installation,
            panel,
        };
        LinesPlace {
            channel,
            panel,
            sheet,
        }
    }
}

/// How it goes with following a sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowState {
    /// Asked, or about to: on beginning, and whenever the connection was gone. What's here
    /// already may be behind.
    Asking,
    /// New lines come as they're written.
    Live,
    /// Only those who may manage channels see it.
    NotForYou,
    /// As many look as may.
    Full,
    /// It isn't there, or you don't see it.
    Gone,
    /// This app is too old for what the server says.
    NeedsNewer,
}

/// One row of a sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveRow {
    Line(Arc<Line>),
    /// So many lines are missing here: too many came at once.
    Skipped(u64),
}

/// A sheet as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinesNow {
    /// Goes up with every change.
    pub changes: u64,
    pub state: FollowState,
    /// The server didn't answer the last time; it's asked again.
    pub trouble: bool,
    /// Another one means that the lines began anew.
    pub run: u64,
    /// So many rows of this run were here before the first one, and are gone.
    pub gone: u64,
    /// The newest last.
    pub rows: Vec<LiveRow>,
    /// Who looks at it, you too.
    pub watching: Vec<UserId>,
}

/// A sheet that's followed for as long as this is held.
pub struct Following {
    follow: Arc<Follow>,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Following {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (f.debug_tuple("Following").field(&self.follow.at)).finish()
    }
}

impl Following {
    pub fn place(&self) -> &LinesPlace {
        &self.follow.at
    }

    pub fn now(&self) -> LinesNow {
        self.follow.lock().sheet.now()
    }

    /// [`LinesNow::changes`], to see whether there's anything new.
    pub fn changes(&self) -> u64 {
        self.follow.lock().sheet.changes()
    }

    /// Something changed that the answer may depend on, like your role.
    pub fn ask_again(&self) {
        self.follow.ask_in(Duration::ZERO);
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.shared.live_lines.let_go(&self.follow);
        self.follow.over.cancel();
    }
}

struct Follow {
    at: LinesPlace,
    state: Mutex<Going>,
    /// There's something to ask, sooner than it was.
    wake: Notify,
    over: CancellationToken,
}

struct Going {
    sheet: Sheet,
    connected: bool,
    /// When to ask next.
    next: Option<Instant>,
    /// When it was last asked.
    asked: Option<Instant>,
    /// How many in a row got no answer.
    unanswered: u32,
}

impl Going {
    /// Ask `after` so long, unless it's asked sooner.
    fn ask_in(&mut self, after: Duration) {
        let now = Instant::now();
        let then = (now + after).max(self.asked.map_or(now, |asked| asked + APART));
        self.next = Some(self.next.map_or(then, |next| next.min(then)));
    }

    fn needs(&mut self, ask: Ask) {
        match ask {
            Ask::No => {}
            Ask::Soon => self.ask_in(SOON),
            Ask::Now => self.ask_in(Duration::ZERO),
        }
    }

    fn answered(&mut self, answer: std::result::Result<LinesAnswer, ApiError>) {
        let error = match answer {
            Ok(answer) => {
                self.unanswered = 0;
                let ask = self.sheet.answered(answer);
                self.needs(ask);
                return self.ask_in(match self.sheet.state() {
                    FollowState::Full => WHILE_FULL,
                    _ => EVERY,
                });
            }
            Err(e) => e,
        };
        match error {
            ApiError::Status {
                code: ErrorCode::RateLimited,
                retry_after_s,
                ..
            } => self.ask_in(Duration::from_secs(
                retry_after_s.unwrap_or(60).clamp(1, 600),
            )),
            // Another question of this device's was overtaken by turning away.
            ApiError::Status {
                code: ErrorCode::Conflict,
                ..
            } => self.ask_in(APART),
            e if e.is_refusal() => {
                self.unanswered = 0;
                self.sheet.not_there();
                self.ask_in(EVERY);
            }
            _ => {
                self.sheet.unanswered();
                let longer = AGAIN_FIRST.saturating_mul(1 << self.unanswered.min(8));
                self.unanswered += 1;
                self.ask_in(longer.min(AGAIN_LONGEST));
            }
        }
    }
}

impl Follow {
    fn new(at: LinesPlace, me: UserId, connected: bool) -> Follow {
        Follow {
            at,
            state: Mutex::new(Going {
                sheet: Sheet::new(me),
                connected,
                next: Some(Instant::now()),
                asked: None,
                unanswered: 0,
            }),
            wake: Notify::new(),
            over: CancellationToken::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Going> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask_in(&self, after: Duration) {
        self.lock().ask_in(after);
        self.wake.notify_one();
    }

    /// When to ask next; not while there's no connection.
    async fn due(&self) {
        let next = {
            let going = self.lock();
            going.next.filter(|_| going.connected)
        };
        match next {
            Some(next) => tokio::time::sleep_until(next).await,
            None => std::future::pending().await,
        }
    }
}

const WATCHES: &str = "watches_lines";

impl ClientHandle {
    /// Whether whoever uses this device said that they'll watch live lines, knowing that the
    /// others who do see it. Not until they have.
    pub fn watches_lines(&self) -> bool {
        let stored = self.shared.cache.pref(WATCHES).ok().flatten();
        stored.as_deref() == Some("yes")
    }

    pub async fn set_watches_lines(&self, on: bool) -> Result<()> {
        let stored = if on { "yes" } else { "no" };
        self.shared.cache.set_pref(WATCHES, stored).await
    }
}

/// The sheets this app follows.
#[derive(Default)]
pub(crate) struct LiveLines(Mutex<Followed>);

#[derive(Default)]
struct Followed {
    connected: bool,
    places: HashMap<LinesPlace, Place>,
}

#[derive(Default)]
struct Place {
    follows: Vec<Arc<Follow>>,
    /// Those and the ones still saying that they left.
    jobs: usize,
    /// Asking and leaving take turns, so that leaving never ends what began after it.
    turn: Arc<tokio::sync::Mutex<()>>,
}

/// What the server told of a sheet.
#[derive(Clone)]
pub(crate) enum Heard {
    Lines {
        run: u64,
        part: LinesPart,
        watching_rev: u64,
    },
    Watching {
        people: Vec<UserId>,
        rev: u64,
    },
}

impl LiveLines {
    fn lock(&self) -> MutexGuard<'_, Followed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&self, at: LinesPlace, me: UserId) -> Arc<Follow> {
        let mut followed = self.lock();
        let follow = Arc::new(Follow::new(at.clone(), me, followed.connected));
        let place = followed.places.entry(at).or_default();
        place.follows.push(follow.clone());
        place.jobs += 1;
        follow
    }

    /// `follow` isn't held any more: nothing is told to it from now on.
    fn let_go(&self, follow: &Arc<Follow>) {
        if let Some(place) = self.lock().places.get_mut(&follow.at) {
            place.follows.retain(|one| !Arc::ptr_eq(one, follow));
        }
    }

    /// The job of a [`Follow`] at `at` is done.
    fn done(&self, at: &LinesPlace) {
        let mut followed = self.lock();
        if let Some(place) = followed.places.get_mut(at) {
            place.jobs -= 1;
            if place.jobs == 0 {
                followed.places.remove(at);
            }
        }
    }

    fn turn(&self, at: &LinesPlace) -> Arc<tokio::sync::Mutex<()>> {
        let followed = self.lock();
        let place = followed.places.get(at);
        place.map(|place| place.turn.clone()).unwrap_or_default()
    }

    fn is_followed(&self, at: &LinesPlace) -> bool {
        let followed = self.lock();
        (followed.places.get(at)).is_some_and(|place| !place.follows.is_empty())
    }

    fn at(&self, at: &LinesPlace) -> Vec<Arc<Follow>> {
        let followed = self.lock();
        (followed.places.get(at)).map_or_else(Vec::new, |place| place.follows.clone())
    }

    fn each(&self, which: impl Fn(&LinesPlace) -> bool) -> Vec<Arc<Follow>> {
        let followed = self.lock();
        let picked = followed.places.iter().filter(|(at, _)| which(at));
        picked
            .flat_map(|(_, place)| place.follows.clone())
            .collect()
    }

    /// Off the gateway, nothing is told.
    pub(crate) fn disconnected(sh: &Shared) {
        sh.live_lines.lock().connected = false;
        for follow in sh.live_lines.each(|_| true) {
            {
                let mut going = follow.lock();
                going.connected = false;
                going.sheet.cut_off();
            }
            follow.wake.notify_one();
            changed(sh, &follow.at);
        }
    }

    /// There's a new connection: each is asked for anew, at its own moment, as everyone
    /// connects again after the server restarted.
    pub(crate) fn connected(sh: &Shared) {
        sh.live_lines.lock().connected = true;
        for follow in sh.live_lines.each(|_| true) {
            {
                let mut going = follow.lock();
                going.connected = true;
                going.sheet.cut_off();
                going.next = None;
                going.unanswered = 0;
                going.ask_in(a_moment());
            }
            follow.wake.notify_one();
            changed(sh, &follow.at);
        }
    }

    /// The panels of `channel` changed, or one's page did: a sheet that wasn't there, or
    /// wasn't for you, may be now.
    pub(crate) fn may_be_there(&self, channel: ChannelId, panel: Option<&PanelKey>) {
        let here =
            |at: &LinesPlace| at.channel == channel && panel.is_none_or(|panel| *panel == at.panel);
        for follow in self.each(here) {
            let state = follow.lock().sheet.state();
            if !matches!(state, FollowState::Live | FollowState::Asking) {
                follow.ask_in(a_moment());
            }
        }
    }

    /// This person doesn't see `channel` any more: nothing of its sheets stays here, though
    /// nobody may say that they're out of each.
    pub(crate) fn lost(sh: &Shared, channel: ChannelId) {
        for follow in sh.live_lines.each(|at| at.channel == channel) {
            follow.lock().sheet.not_there();
            changed(sh, &follow.at);
        }
    }

    pub(crate) fn hear(sh: &Shared, at: &LinesPlace, heard: Heard) {
        let follows = sh.live_lines.at(at);
        let Some((last, others)) = follows.split_last() else {
            return;
        };
        for follow in others {
            follow.hear(heard.clone());
        }
        last.hear(heard);
        changed(sh, at);
    }
}

impl Follow {
    fn hear(&self, heard: Heard) {
        let ask = {
            let mut going = self.lock();
            let ask = match heard {
                Heard::Lines {
                    run,
                    part,
                    watching_rev,
                } => going.sheet.lines(run, part, watching_rev),
                Heard::Watching { people, rev } => going.sheet.watching(people, rev),
            };
            going.needs(ask);
            ask
        };
        if ask != Ask::No {
            self.wake.notify_one();
        }
    }
}

fn changed(sh: &Shared, at: &LinesPlace) {
    let at = Box::new(at.clone());
    let _ = sh.events.send(ClientEvent::LiveLinesChanged(at));
}

/// Ask for `follow` whenever it's due, and once it's let go tell the server.
async fn run(sh: Arc<Shared>, follow: Arc<Follow>) {
    let mut asked = false;
    loop {
        tokio::select! {
            () = sh.cancel.cancelled() => return sh.live_lines.done(&follow.at),
            () = follow.over.cancelled() => break,
            () = follow.wake.notified() => continue,
            () = follow.due() => {}
        }
        // Not given up halfway: the server could still let this device in after it left.
        asked = true;
        ask(&sh, &follow).await;
    }
    if asked {
        leave(&sh, &follow.at).await;
    }
    sh.live_lines.done(&follow.at);
}

async fn ask(sh: &Shared, follow: &Follow) {
    let turn = sh.live_lines.turn(&follow.at);
    let _turn = turn.lock().await;
    let has = {
        let mut going = follow.lock();
        going.next = None;
        going.asked = Some(Instant::now());
        going.sheet.asks()
    };
    let answer = tokio::select! {
        answer = sh.api.live_lines(&follow.at, has) => answer,
        () = sh.cancel.cancelled() => return,
    };
    follow.lock().answered(answer);
    changed(sh, &follow.at);
}

async fn leave(sh: &Shared, at: &LinesPlace) {
    let turn = sh.live_lines.turn(at);
    let _turn = turn.lock().await;
    if sh.live_lines.is_followed(at) {
        return;
    }
    // One that gets lost is forgotten by the server after 90 s.
    tokio::select! {
        left = sh.api.leave_lines(at) => {
            if let Err(e) = left {
                tracing::debug!("turning away from live lines: {e}");
            }
        }
        () = sh.cancel.cancelled() => {}
    }
}

impl ClientHandle {
    /// Follow the live sheet `at` for as long as the answer is held. You're among those who look
    /// from now on, and they see that: say so before calling this. Needs a tokio runtime.
    pub fn follow_lines(&self, at: LinesPlace) -> Following {
        let shared = self.shared.clone();
        let follow = shared.live_lines.begin(at, shared.user.id);
        if !shared.offline {
            crate::spawning::spawn(run(shared.clone(), follow.clone()));
        }
        Following { follow, shared }
    }

    /// Have everyone who reads the channel look at the live sheet `at`, or only those who may
    /// manage channels. The server takes it only from one of those.
    pub async fn open_lines(&self, at: &LinesPlace, everyone: bool) -> Result<PanelDto> {
        Ok(self.shared.api.open_lines(at, everyone).await?)
    }

    /// `answer`, as if the server had just given it on what `at` shows.
    #[cfg(feature = "testing")]
    pub fn pretend_lines(&self, at: &LinesPlace, answer: LinesAnswer) {
        for follow in self.shared.live_lines.at(at) {
            follow.lock().answered(Ok(answer.clone()));
        }
        changed(&self.shared, at);
    }

    /// Whether anything here follows `at`.
    #[cfg(feature = "testing")]
    pub fn follows_lines(&self, at: &LinesPlace) -> bool {
        self.shared.live_lines.is_followed(at)
    }
}
