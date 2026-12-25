//! Whose turn it is: the maker's program does one thing at a time, so it may keep its notes
//! in a plain file. People who pressed go first, in the order they did; a channel waits once,
//! however often its page came due.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use tokio::time::Instant;
use yapp_bot::PanelPage;
use yapp_domain::ChannelId;
use yapp_protocol::panels::{BotPanelDto, PanelState};

use super::contract::Why;

/// Between two pages for one channel: the server takes one every 2 seconds.
const APART: Duration = Duration::from_millis(2_100);
/// After this many failures in a row it waits longer each time.
const FAILURES: u32 = 3;
/// How long it waits at most then, unless `every` is longer.
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);
/// Between two tries of a program that names no `every`.
const TRY_AGAIN: Duration = Duration::from_secs(60);
/// How far the clock on the wall may get ahead before it's taken for a sleep.
const SLEPT: Duration = Duration::from_secs(20);

/// The panel in one channel.
#[derive(Debug)]
pub struct Place {
    pub panel: String,
    /// Only whoever added it sees it yet.
    pub trying: bool,
    rev: u64,
    /// When its program runs next, and why.
    due: Option<(Instant, Why)>,
    failed: u32,
    /// The program's last page, while it waits to be sent: not before this.
    waiting: Option<(Instant, PanelPage)>,
    /// What the server has, since when.
    shows: Option<(PanelPage, Instant)>,
}

/// What to do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    /// Send the page that waits.
    Send(ChannelId),
    Run(ChannelId, Why),
    /// Nothing until then.
    Wait(Option<Instant>),
}

/// Notices that the computer slept. [`Instant`] stands still meanwhile on some systems, so
/// what was due then would come hours late.
#[derive(Debug)]
pub struct Awake {
    since: (Instant, SystemTime),
}

impl Awake {
    pub fn new(now: Instant, wall: SystemTime) -> Awake {
        Awake { since: (now, wall) }
    }

    /// Whether it slept since this was asked last. Someone who sets the clock looks the same,
    /// which does no harm.
    pub fn slept(&mut self, now: Instant, wall: SystemTime) -> bool {
        let (then, wall_then) = std::mem::replace(&mut self.since, (now, wall));
        // One that was set back says nothing.
        let passed = wall.duration_since(wall_then).unwrap_or_default();
        passed > now.duration_since(then) + SLEPT
    }
}

/// The channels with the panel.
#[derive(Debug)]
pub struct Places {
    every: Option<Duration>,
    places: BTreeMap<ChannelId, Place>,
    /// They were asked for once: one that's new from now on was added meanwhile.
    known: bool,
}

impl Places {
    pub fn new(every: Option<Duration>) -> Places {
        Places {
            every,
            places: BTreeMap::new(),
            known: false,
        }
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn get(&self, channel: ChannelId) -> Option<&Place> {
        self.places.get(&channel)
    }

    /// The server's list, as it is `now`.
    pub fn found(&mut self, list: Vec<BotPanelDto>, now: Instant) {
        let mut before = std::mem::take(&mut self.places);
        let why = if self.known { Why::Added } else { Why::Time };
        self.known = true;
        for found in list {
            let trying = found.state != PanelState::Shown;
            let place = match before.remove(&found.channel_id) {
                Some(mut same) if same.panel == found.panel_id => {
                    if same.rev != found.rev {
                        // Added again, or something else wrote on it.
                        (same.rev, same.shows) = (found.rev, None);
                        same.due_by(now, Why::Time);
                    }
                    same.trying = trying;
                    same
                }
                _ => Place {
                    panel: found.panel_id,
                    trying,
                    rev: found.rev,
                    due: Some((now, why)),
                    failed: 0,
                    waiting: None,
                    shows: None,
                },
            };
            // An app may have several panels, this program makes one.
            self.places.entry(found.channel_id).or_insert(place);
        }
    }

    /// The computer slept: whatever was due by some time is due now.
    pub fn slept(&mut self, now: Instant) {
        for place in self.places.values_mut() {
            if let Some((at, _)) = &mut place.due {
                *at = now.min(*at);
            }
        }
    }

    /// Whoever pressed goes before a run, so ask for it when nobody waits.
    pub fn next(&self, now: Instant) -> Turn {
        let sends = (self.places.iter())
            .filter_map(|(channel, place)| Some((place.waiting.as_ref()?.0, *channel)))
            .min();
        let runs = (self.places.iter())
            .filter_map(|(channel, place)| place.due.map(|(at, why)| (at, *channel, why)))
            .min_by_key(|(at, channel, _)| (*at, *channel));
        match (sends, runs) {
            (Some((at, channel)), _) if at <= now => Turn::Send(channel),
            (_, Some((at, channel, why))) if at <= now => Turn::Run(channel, why),
            (sends, runs) => {
                let sends = sends.map(|(at, _)| at);
                Turn::Wait(sends.into_iter().chain(runs.map(|(at, ..)| at)).min())
            }
        }
    }

    /// The program was run for `channel` because it was due. It `failed`, or it didn't.
    pub fn ran(&mut self, channel: ChannelId, failed: bool, now: Instant) {
        let every = self.every;
        let Some(place) = self.places.get_mut(&channel) else {
            return;
        };
        place.failed = if failed { place.failed + 1 } else { 0 };
        let next = match failed {
            false => every,
            true => {
                let step = every.unwrap_or(TRY_AGAIN);
                let longer =
                    2_u32.saturating_pow(place.failed.saturating_sub(FAILURES - 1).min(16));
                Some(step.saturating_mul(longer).min(LONGEST_WAIT.max(step)))
            }
        };
        // An `added` that failed is still to be greeted.
        let why = place
            .due
            .filter(|_| failed)
            .map_or(Why::Time, |(_, why)| why);
        place.due = next.map(|next| (now + next, why));
    }

    /// The program gave `page` for `channel`: it's to be sent if it says something new, or if
    /// the one there is about to look old.
    pub fn gave(
        &mut self,
        channel: ChannelId,
        page: PanelPage,
        fresh_for: Option<u32>,
        now: Instant,
    ) {
        let Some(place) = self.places.get_mut(&channel) else {
            return;
        };
        let stays = place.shows.as_ref().is_some_and(|(shows, since)| {
            let half = fresh_for.map(|s| Duration::from_secs(s.into()) / 2);
            *shows == page && half.is_none_or(|half| now.duration_since(*since) < half)
        });
        if stays {
            place.waiting = None;
            return;
        }
        let apart = place.shows.as_ref().map(|(_, since)| *since + APART);
        let told = place.waiting.as_ref().map(|(at, _)| *at);
        let at = [apart, told].into_iter().flatten().fold(now, Instant::max);
        place.waiting = Some((at, page));
    }

    /// The page that waits for `channel`, and when it may go.
    pub fn waiting(&self, channel: ChannelId) -> Option<(Instant, PanelPage)> {
        self.places.get(&channel)?.waiting.clone()
    }

    /// The server took `page`.
    pub fn sent(&mut self, channel: ChannelId, page: PanelPage, rev: u64, now: Instant) {
        if let Some(place) = self.places.get_mut(&channel) {
            (place.rev, place.waiting, place.shows) = (rev, None, Some((page, now)));
        }
    }

    /// It can't be sent before `at`.
    pub fn send_at(&mut self, channel: ChannelId, at: Instant) {
        if let Some((when, _)) = self
            .places
            .get_mut(&channel)
            .and_then(|p| p.waiting.as_mut())
        {
            *when = at;
        }
    }

    /// The server won't have the page.
    pub fn wont_go(&mut self, channel: ChannelId) {
        if let Some(place) = self.places.get_mut(&channel) {
            place.waiting = None;
        }
    }

    pub fn gone(&mut self, channel: ChannelId) {
        self.places.remove(&channel);
    }
}

impl Place {
    fn due_by(&mut self, at: Instant, why: Why) {
        self.due = match self.due {
            Some((sooner, why)) if sooner <= at => Some((sooner, why)),
            _ => Some((at, why)),
        };
    }
}

#[cfg(test)]
mod tests {
    use yapp_protocol::widgets::WidgetNode;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn there(channel: ChannelId, rev: u64) -> BotPanelDto {
        BotPanelDto {
            channel_id: channel,
            panel_id: "thursday".into(),
            state: PanelState::Shown,
            rev,
        }
    }

    fn page(text: &str) -> PanelPage {
        PanelPage::of(vec![WidgetNode::Text { text: text.into() }], Some(180))
    }

    #[test]
    fn after_a_sleep_every_page_is_due() {
        let (now, wall) = (Instant::now(), SystemTime::now());
        let (second, hour) = (Duration::from_secs(1), Duration::from_secs(3600));
        let mut awake = Awake::new(now, wall);
        assert!(!awake.slept(now + hour, wall + hour), "time went by");
        let (now, wall) = (now + hour, wall + hour);
        assert!(awake.slept(now + second, wall + hour), "but not for us");
        assert!(!awake.slept(now + second * 2, wall + hour + second));
        assert!(!awake.slept(now + second * 3, wall), "it was set back");

        let one = ChannelId::new();
        let mut places = Places::new(Some(hour));
        places.found(vec![there(one, 1)], now);
        places.ran(one, false, now);
        assert_eq!(places.next(now + second), Turn::Wait(Some(now + hour)));
        places.slept(now + second);
        assert_eq!(places.next(now + second), Turn::Run(one, Why::Time));
    }

    #[test]
    fn a_restart_greets_nobody_and_a_new_channel_once() {
        let (one, two) = (ChannelId::new(), ChannelId::new());
        let mut places = Places::new(Some(MINUTE));
        let now = Instant::now();
        places.found(vec![there(one, 1)], now);
        assert_eq!(places.next(now), Turn::Run(one, Why::Time));
        places.ran(one, false, now);
        assert_eq!(places.next(now), Turn::Wait(Some(now + MINUTE)));

        // Due twice is one run.
        places.found(vec![there(one, 1), there(two, 1)], now);
        places.found(vec![there(one, 1), there(two, 2)], now);
        assert_eq!(places.next(now), Turn::Run(two, Why::Added));
        places.ran(two, true, now);
        assert_eq!(places.next(now + MINUTE), Turn::Run(one, Why::Time));
        places.ran(one, false, now + MINUTE);
        assert_eq!(
            places.next(now + MINUTE),
            Turn::Run(two, Why::Added),
            "not greeted yet"
        );
        places.ran(two, false, now + MINUTE);
        assert_eq!(places.next(now + 2 * MINUTE).clone_why(), Some(Why::Time));
        places.found(vec![], now);
        assert_eq!(places.next(now + MINUTE), Turn::Wait(None));
    }

    impl Turn {
        fn clone_why(&self) -> Option<Why> {
            match self {
                Turn::Run(_, why) => Some(*why),
                _ => None,
            }
        }
    }

    #[test]
    fn a_program_that_fails_waits_longer_and_longer() {
        let one = ChannelId::new();
        let mut places = Places::new(Some(MINUTE));
        let mut now = Instant::now();
        places.found(vec![there(one, 1)], now);
        let mut waits = Vec::new();
        for _ in 0..12 {
            places.ran(one, true, now);
            let Turn::Wait(Some(next)) = places.next(now) else {
                panic!("it's due at once");
            };
            waits.push((next - now).as_secs() / 60);
            now = next;
        }
        assert_eq!(waits, [1, 1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60]);
        places.ran(one, false, now);
        assert_eq!(places.next(now), Turn::Wait(Some(now + MINUTE)));
    }

    #[test]
    fn a_page_is_sent_when_its_new_or_about_to_look_old() {
        let one = ChannelId::new();
        let mut places = Places::new(None);
        let now = Instant::now();
        places.found(vec![there(one, 1)], now);
        places.ran(one, false, now);
        places.gave(one, page("a"), Some(180), now);
        assert_eq!(places.next(now), Turn::Send(one));
        places.sent(one, page("a"), 2, now);
        places.gave(one, page("a"), Some(180), now + MINUTE);
        assert_eq!(places.next(now + MINUTE), Turn::Wait(None));
        places.gave(one, page("a"), Some(180), now + 2 * MINUTE);
        assert_eq!(places.next(now + 2 * MINUTE), Turn::Send(one));

        // The newest of two that came at once, and not too soon after the last.
        let now = now + 2 * MINUTE;
        places.sent(one, page("a"), 2, now);
        places.gave(one, page("b"), Some(180), now);
        places.gave(one, page("c"), Some(180), now);
        assert_eq!(places.next(now), Turn::Wait(Some(now + APART)));
        assert_eq!(places.waiting(one), Some((now + APART, page("c"))));
        // Back to what's there: nothing to send.
        places.gave(one, page("a"), Some(180), now);
        assert_eq!(places.next(now), Turn::Wait(None));

        // Somebody took it away and added it again: the server has no page.
        places.found(vec![there(one, 5)], now);
        assert_eq!(places.next(now), Turn::Run(one, Why::Time));
        places.gave(one, page("a"), Some(180), now);
        assert_eq!(places.next(now), Turn::Send(one));
    }
}
