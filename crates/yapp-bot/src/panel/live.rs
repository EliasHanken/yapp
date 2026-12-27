//! Lines that come live: a log that people follow on a panel as your bot writes it.
//!
//! ```no_run
//! use yapp_bot::{Bot, Client, LiveLines, Panel, PanelPage, Result, Sheet};
//!
//! # async fn run() -> Result<()> {
//! // On the page: a sheet without lines of its own.
//! let panel = Panel::new("server", |_, _| async {
//!     Ok(PanelPage::new().lines([Sheet::live("log", "Game log")]))
//! });
//! // And what's written on it, in each channel that has the panel.
//! let log = LiveLines::new("server", "log").while_watched(|to| async move {
//!     // Runs while somebody looks there, and is dropped when nobody does any more.
//!     to.write("Reading the log");
//! });
//! Bot::new(Client::from_env()?).panel(&panel).live_lines(&log).run().await
//! # }
//! ```
//!
//! **Nothing is kept.** Live lines never stand on the page and are stored nowhere: the server
//! holds the newest 500 in memory while somebody looks, and lets go of them soon after. This
//! library keeps the last 200 you wrote, in memory too, for whoever looks next.
//!
//! **Who reads them.** At first only people who may manage channels. One of them can open a
//! sheet to everyone who reads the channel. Your bot hears *that* somebody looks, never who.
//! Nothing looks for passwords, keys or addresses on the way: leave them out before you
//! [write](LiveLines::write).
//!
//! **What you don't have to do.** While nobody looks, nothing is sent. When somebody does, the
//! last lines go first and then each new one, a few times a second at most. A log that writes
//! faster than the server takes loses its oldest lines, and people see how many. If the
//! connection drops, it begins again by itself.
//!
//! A bot behind webhooks can't hear that somebody looks, so it has no live lines: the server
//! refuses its page.

mod feed;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tokio::sync::Notify;
use yapp_domain::ChannelId;
use yapp_protocol::lines as wire;
use yapp_protocol::live_lines::{LINES_SENT_BYTES, SendLinesRequest};

pub(crate) use feed::keep;

use super::Line;

/// How many lines are remembered for whoever looks next.
const LAST: usize = 200;
/// What the lines of one post may weigh: the server's most, less what stands around them.
const POST_BYTES: usize = LINES_SENT_BYTES - 64;

type Following = Pin<Box<dyn Future<Output = ()> + Send>>;
type Follow = dyn Fn(LinesWriter) -> Following + Send + Sync;

/// The lines of a [live sheet](super::Sheet::live), in every channel that has its panel. Give
/// it to [`crate::Bot::live_lines`] and keep a clone: all clones are the same lines. See
/// [the module](self).
#[derive(Clone)]
pub struct LiveLines {
    panel: Arc<str>,
    sheet: Arc<str>,
    follow: Option<Arc<Follow>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    places: Mutex<HashMap<ChannelId, Place>>,
    /// Wakes what sends a bot's lines. Set once they are a bot's.
    bell: OnceLock<Arc<Notify>>,
}

/// The lines in one channel.
#[derive(Default)]
struct Place {
    /// The last ones written, for whoever looks next.
    last: VecDeque<wire::Line>,
    /// The server said that somebody looks.
    watched: bool,
    /// Something sends for it ([`feed`]).
    kept: bool,
    /// What goes next begins anew: somebody came to look, or the program started again.
    start: bool,
    /// And it was there when they came: nothing to gather.
    at_once: bool,
    /// What's to be sent, each with its weight as JSON.
    waiting: VecDeque<(wire::Line, usize)>,
    bytes: usize,
    /// How many were left out before those, to keep up.
    skipped: u32,
    /// Wakes whatever sends for it.
    wake: Arc<Notify>,
}

/// What's to be done for a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Nobody looks any more.
    Stop,
    /// Nothing to send yet.
    Wait,
    /// Lines came: more may follow them in a moment.
    Gather,
    /// Somebody just came to look, and the last lines were there for them.
    Send,
}

impl LiveLines {
    /// The lines of sheet `sheet` on panel `panel`, as the page and the manifest call them.
    pub fn new(panel: &str, sheet: &str) -> LiveLines {
        LiveLines {
            panel: panel.into(),
            sheet: sheet.into(),
            follow: None,
            shared: Arc::default(),
        }
    }

    /// Run `follow` for a channel while somebody looks there: for a log that's only read on
    /// demand, like `tail -f`. It's started when the first one comes and dropped when the last
    /// one left, so whatever it holds should end with it. What it wrote the time before is
    /// forgotten: begin with the last lines there are.
    pub fn while_watched<F, Fut>(mut self, follow: F) -> LiveLines
    where
        F: Fn(LinesWriter) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.follow = Some(Arc::new(move |to| Box::pin(follow(to))));
        self
    }

    pub fn panel(&self) -> &str {
        &self.panel
    }

    pub fn sheet(&self) -> &str {
        &self.sheet
    }

    /// One more line in `channel`: words, or a [`Line`]. Returns at once. It's sent if somebody
    /// looks, and is one of the last 200 for whoever looks next.
    pub fn write(&self, channel: ChannelId, line: impl Into<Line>) {
        let line = line.into().0.mended().0;
        let mut places = self.places();
        let place = places.entry(channel).or_default();
        place.last.push_back(line.clone());
        if place.last.len() > LAST {
            place.last.pop_front();
        }
        if place.watched {
            place.queue(line);
            place.wake.notify_one();
        }
    }

    /// What wrote the lines in `channel` started again: the next line is the first, and what
    /// people had before it goes.
    pub fn begin_anew(&self, channel: ChannelId) {
        let mut places = self.places();
        let place = places.entry(channel).or_default();
        place.last.clear();
        if place.watched {
            place.begin();
        }
    }

    /// Whether somebody looks at them in `channel` now, as far as the server said.
    pub fn watched(&self, channel: ChannelId) -> bool {
        self.places().get(&channel).is_some_and(|p| p.watched)
    }

    pub(crate) fn belongs_to(&self, bell: &Arc<Notify>) {
        let _ = self.shared.bell.set(Arc::clone(bell));
    }

    /// The server said that somebody looks at them in `channel`, or nobody any more.
    pub(crate) fn heard(&self, channel: ChannelId, on: bool) {
        let mut places = self.places();
        let place = places.entry(channel).or_default();
        match on {
            true => {
                place.watched = true;
                place.begin();
            }
            false => place.stop(),
        }
        place.wake.notify_one();
        drop(places);
        self.ring();
    }

    /// The bot is connected anew: the server says again where somebody looks.
    pub(crate) fn heard_nothing(&self) {
        for place in self.places().values_mut() {
            place.stop();
            place.wake.notify_one();
        }
    }

    fn places(&self) -> MutexGuard<'_, HashMap<ChannelId, Place>> {
        (self.shared.places.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    fn ring(&self) {
        if let Some(bell) = self.shared.bell.get() {
            bell.notify_one();
        }
    }

    // ---- For what sends them ([`feed`]) ----

    /// The channels where somebody looks and nothing sends yet: something does from now on.
    fn to_keep(&self) -> Vec<ChannelId> {
        let mut places = self.places();
        let unkept = places.iter_mut().filter(|(_, p)| p.watched && !p.kept);
        unkept
            .map(|(channel, place)| {
                place.kept = true;
                *channel
            })
            .collect()
    }

    /// What sent for `channel` ended; `broke` if it didn't end by itself.
    fn kept_no_more(&self, channel: ChannelId, broke: bool) {
        if let Some(place) = self.places().get_mut(&channel) {
            place.kept = false;
            if broke {
                place.stop();
            }
        }
    }

    /// What's followed begins from nothing: it brings the last lines itself.
    fn forget(&self, channel: ChannelId) {
        if let Some(place) = self.places().get_mut(&channel) {
            place.last.clear();
            place.begin();
        }
    }

    fn wake(&self, channel: ChannelId) -> Arc<Notify> {
        Arc::clone(&self.places().entry(channel).or_default().wake)
    }

    fn next(&self, channel: ChannelId) -> Next {
        let places = self.places();
        match places.get(&channel) {
            Some(place) if place.watched => match (place.waiting.is_empty(), place.at_once) {
                (true, _) => Next::Wait,
                (false, true) => Next::Send,
                (false, false) => Next::Gather,
            },
            _ => Next::Stop,
        }
    }

    /// What's to be sent now, if somebody looks and there's anything.
    fn take(&self, channel: ChannelId) -> Option<SendLinesRequest> {
        let mut places = self.places();
        let place = places.get_mut(&channel).filter(|p| p.watched)?;
        if place.waiting.is_empty() {
            return None;
        }
        (place.bytes, place.at_once) = (0, false);
        Some(SendLinesRequest {
            start: std::mem::take(&mut place.start),
            skipped: std::mem::take(&mut place.skipped),
            lines: place.waiting.drain(..).map(|(line, _)| line).collect(),
        })
    }

    /// `sent` didn't get through, and is tried no more: those who look see that lines are
    /// missing, or get the last ones again if it was the beginning.
    fn lost(&self, channel: ChannelId, sent: &SendLinesRequest) {
        let mut places = self.places();
        let Some(place) = places.get_mut(&channel).filter(|p| p.watched) else {
            return;
        };
        match sent.start {
            true => place.begin(),
            false => {
                let lost = u32::try_from(sent.lines.len()).unwrap_or(u32::MAX);
                place.skipped = (place.skipped)
                    .saturating_add(sent.skipped)
                    .saturating_add(lost);
            }
        }
    }

    /// Nobody looks at them in `channel`, said the server to what was sent. Whether that still
    /// holds: somebody may have come back while the answer was on its way, and then a beginning
    /// is due.
    fn nobody_looks(&self, channel: ChannelId) -> bool {
        let mut places = self.places();
        let Some(place) = places.get_mut(&channel) else {
            return true;
        };
        if place.watched && place.start {
            return false;
        }
        place.stop();
        true
    }

    /// Nothing more is sent for `channel` until the server says anew that somebody looks.
    fn give_up(&self, channel: ChannelId) {
        if let Some(place) = self.places().get_mut(&channel) {
            place.stop();
        }
    }
}

impl Place {
    /// What goes next is a beginning: the last lines, and then each new one.
    fn begin(&mut self) {
        self.waiting.clear();
        (self.bytes, self.skipped, self.start) = (0, 0, true);
        for line in self.last.clone() {
            self.queue(line);
        }
        self.at_once = !self.waiting.is_empty();
    }

    fn stop(&mut self) {
        self.waiting.clear();
        (self.bytes, self.skipped) = (0, 0);
        (self.watched, self.start, self.at_once) = (false, false, false);
    }

    /// `line` waits to be sent. More than one post takes lets go of the oldest; they count as
    /// left out, unless what's sent is a beginning: that is the last few anyway.
    fn queue(&mut self, line: wire::Line) {
        let weight = serde_json::to_vec(&line).map_or(0, |json| json.len()) + 1;
        self.waiting.push_back((line, weight));
        self.bytes += weight;
        while self.bytes > POST_BYTES {
            let Some((_, weight)) = self.waiting.pop_front() else {
                break;
            };
            self.bytes -= weight;
            if !self.start {
                self.skipped = self.skipped.saturating_add(1);
            }
        }
    }
}

impl std::fmt::Debug for LiveLines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveLines")
            .field("panel", &self.panel)
            .field("sheet", &self.sheet)
            .finish_non_exhaustive()
    }
}

/// Where what's followed writes its lines ([`LiveLines::while_watched`]): one channel's.
#[derive(Debug, Clone)]
pub struct LinesWriter {
    lines: LiveLines,
    channel: ChannelId,
}

impl LinesWriter {
    /// The channel somebody looks in.
    pub fn channel(&self) -> ChannelId {
        self.channel
    }

    /// One more line: [`LiveLines::write`] there.
    pub fn write(&self, line: impl Into<Line>) {
        self.lines.write(self.channel, line);
    }

    /// What's followed started again: [`LiveLines::begin_anew`] there.
    pub fn begin_anew(&self) {
        self.lines.begin_anew(self.channel);
    }
}
