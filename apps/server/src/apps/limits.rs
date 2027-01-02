//! The bot API's limits (ADR-0016 section 6): per installation, writes a minute, writes a
//! day, writes a second in each channel, and reads a minute. The instance sets them; an
//! app's manifest may ask for less, never more. Every request is counted, before anything
//! else about it is checked, when every window it falls in has room. What a bot keeps
//! has a limit of its own, and a bare acknowledgement counts only if it fails.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use yapp_app_manifest::bounds;
use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::bot_voice::MAX_ASKS_A_MINUTE;

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// What one installation may do through the bot API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub writes_per_minute: u32,
    pub reads_per_minute: u32,
    pub writes_per_day: u32,
    /// Writes a second in any one channel.
    pub channel_writes_per_second: u32,
    /// Changes to what it keeps ([`super::storage`]), counted apart from its other
    /// writes, so a bot that saves each press can still answer it. Not a manifest's to
    /// set.
    pub storage_writes_per_minute: u32,
    /// Bare acknowledgements of nothing: a press unknown, answered already or expired.
    pub failed_acks_per_minute: u32,
    /// Pages sent for its panels, and cleared: every one, the same again and refused ones too.
    pub panel_requests_per_minute: u32,
    /// Of those, the ones that change a panel ([`super::panels`]).
    pub panel_changes_per_minute: u32,
    /// How long one panel's page stays before it may change again.
    pub panel_change_every: Duration,
    /// What a day's changed pages weigh together, in bytes.
    pub panel_bytes_per_day: u32,
    /// Times a second it sends live lines, to all sheets together; refused ones too.
    pub lines_per_second: u32,
    /// Times a second it sends some to any one sheet that somebody looks at.
    pub sheet_lines_per_second: u32,
    /// What a day's live lines weigh together, in bytes.
    pub line_bytes_per_day: u32,
    /// Changes an agent makes to pages, refused ones too: these are writes as well.
    pub doc_changes_per_hour: u32,
    /// What they put into pages in a day, in bytes, new ones among them.
    pub doc_bytes_per_day: u32,
    /// Times it comes into a voice room to play, or says what it plays; refused ones too.
    pub places_per_minute: u32,
    /// Times it asks who is in one ([`super::speaking`]).
    pub heres_per_minute: u32,
    /// Yeses it takes, results it says and asks it takes back ([`super::asks`]): not writes, so that
    /// a busy bot can still fetch a yes. Refused ones too.
    pub asks_per_minute: u32,
    /// Pages an agent makes, and pictures it adds to pages, refused ones too: writes as well.
    pub new_pages_per_day: u32,
    pub doc_pictures_per_day: u32,
    /// Times an agent says what it does ([`super::agents::doing`]), refused ones too.
    pub doings_per_minute: u32,
}

impl Default for Budget {
    /// The instance's own limits, as the ADR sets them.
    fn default() -> Self {
        let fit = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
        Budget {
            writes_per_minute: fit(bounds::WRITES_PER_MINUTE),
            reads_per_minute: fit(bounds::READS_PER_MINUTE),
            writes_per_day: fit(bounds::WRITES_PER_DAY),
            channel_writes_per_second: 1,
            storage_writes_per_minute: 60,
            failed_acks_per_minute: 60,
            panel_requests_per_minute: 60,
            panel_changes_per_minute: 20,
            panel_change_every: Duration::from_secs(2),
            panel_bytes_per_day: 50_000_000,
            lines_per_second: 8,
            sheet_lines_per_second: 2,
            line_bytes_per_day: 200_000_000,
            doc_changes_per_hour: 60,
            doc_bytes_per_day: 200_000,
            places_per_minute: 20,
            heres_per_minute: MAX_ASKS_A_MINUTE,
            asks_per_minute: 60,
            new_pages_per_day: 20,
            doc_pictures_per_day: 40,
            doings_per_minute: 120,
        }
    }
}

impl Budget {
    /// This budget, lowered wherever the app `asked` for less; asking for more changes
    /// nothing.
    pub fn lowered_by(self, asked: Asked) -> Budget {
        let low = |own: u32, asked: Option<u32>| asked.map_or(own, |a| a.min(own));
        Budget {
            writes_per_minute: low(self.writes_per_minute, asked.writes_per_minute),
            reads_per_minute: low(self.reads_per_minute, asked.reads_per_minute),
            writes_per_day: low(self.writes_per_day, asked.writes_per_day),
            ..self
        }
    }
}

/// The lower limits an app's approved version asks for (its manifest's `[limits]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Asked {
    pub writes_per_minute: Option<u32>,
    pub reads_per_minute: Option<u32>,
    pub writes_per_day: Option<u32>,
}

impl From<&yapp_app_manifest::Limits> for Asked {
    fn from(l: &yapp_app_manifest::Limits) -> Self {
        Asked {
            writes_per_minute: l.writes_per_minute,
            reads_per_minute: l.reads_per_minute,
            writes_per_day: l.writes_per_day,
        }
    }
}

/// What a request does, for counting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Read,
    /// Writing in a channel (posting, editing, deleting, reacting).
    Write(ChannelId),
    /// Changing what the bot keeps.
    Storage,
    /// Acknowledging an interaction and nothing more. Counted until it's
    /// [given back](BotLimiter::acknowledged): one that lands costs nothing, since it's
    /// one a press at most and people's presses are limited, and the ones that fail run
    /// out.
    Acknowledge,
    /// Answering an interaction with a message: a write a minute and a day, but not held
    /// to a channel's writes a second, since people's clicks set the pace (each person's
    /// own are limited).
    Answer,
    /// Sending or clearing a panel's page, whatever becomes of it.
    Panel,
    /// Changing a panel's page to one of so many bytes.
    PanelChange(u32),
    /// Sending live lines, whatever becomes of them.
    Lines,
    /// Those for a sheet that somebody looks at: a number for the sheet, and their bytes.
    SheetLines(u64, u32),
    /// Changing a page as an agent, with so many bytes put into it.
    DocChange(u32),
    /// Coming into a voice room to play, or saying what's played.
    Place,
    /// Asking who of some people is in a voice room.
    Here,
    /// Taking a yes, saying how it went, or taking an ask back.
    Ask,
    /// Making one as an agent, with so many bytes in it.
    NewPage(u32),
    /// Adding a picture to one as an agent.
    DocPicture,
    /// Saying what it does as an agent, whatever becomes of it.
    Doing,
}

/// A request over a limit: when to try again, and which limit it was, in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    pub retry_after_s: u64,
    pub limit: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Counter {
    Reads,
    WritesMinute,
    WritesDay,
    Channel(ChannelId),
    Storage,
    FailedAcks,
    Panel,
    PanelChanges,
    PanelBytes,
    Lines,
    SheetLines(u64),
    LineBytes,
    DocChanges,
    DocBytes,
    Places,
    Heres,
    Asks,
    NewPages,
    DocPictures,
    Doings,
}

/// What one window has counted, oldest first.
#[derive(Debug, Default)]
struct Hits {
    /// When, and how much each weighs: 1, or its bytes.
    each: VecDeque<(Instant, u64)>,
    sum: u64,
}

impl Hits {
    fn trim(&mut self, now: Instant, span: Duration) {
        while let Some(&(at, weight)) = self.each.front()
            && now.duration_since(at) >= span
        {
            self.each.pop_front();
            self.sum -= weight;
        }
    }

    /// Those closer than a thousandth of the window are kept as one, so that a day's take
    /// little memory.
    fn add(&mut self, now: Instant, weight: u64, span: Duration) {
        self.sum += weight;
        match self.each.back_mut() {
            Some((at, held)) if now.duration_since(*at) < span / 1_000 => *held += weight,
            _ => self.each.push_back((now, weight)),
        }
    }

    /// Take one back.
    fn undo(&mut self) {
        let Some((_, weight)) = self.each.back_mut() else {
            return;
        };
        *weight -= 1;
        self.sum -= 1;
        if *weight == 0 {
            self.each.pop_back();
        }
    }

    /// How long until `weight` more fits under `max`: `None` if it does now.
    fn wait(&self, weight: u64, max: u32, now: Instant, span: Duration) -> Option<Duration> {
        let over = (self.sum + weight).checked_sub(u64::from(max) + 1)? + 1;
        let mut gone = 0;
        let leaves = self.each.iter().find(|(_, weight)| {
            gone += weight;
            gone >= over
        });
        let waited = leaves.map_or(Duration::ZERO, |(at, _)| now.duration_since(*at));
        Some(span.saturating_sub(waited))
    }
}

/// Sliding windows per installation, in memory (like the per-person limits: a restart
/// forgets them).
#[derive(Debug, Default)]
pub struct BotLimiter {
    windows: Mutex<HashMap<(InstallationId, Counter), Hits>>,
}

/// Past this many windows, empty ones are swept out before counting.
const SWEEP_ABOVE: usize = 10_000;

impl BotLimiter {
    /// Count `what` for `installation` at `now` if every window it falls in has room;
    /// otherwise count nothing and say when the fullest one has room again.
    pub fn take(
        &self,
        installation: InstallationId,
        budget: Budget,
        what: Use,
        now: Instant,
    ) -> Result<(), Refused> {
        let weight = match what {
            Use::PanelChange(bytes)
            | Use::SheetLines(_, bytes)
            | Use::DocChange(bytes)
            | Use::NewPage(bytes) => u64::from(bytes),
            _ => 1,
        };
        let weight = |counter| match counter {
            Counter::PanelBytes | Counter::LineBytes | Counter::DocBytes => weight,
            _ => 1,
        };
        let windows: Vec<(Counter, u32, Duration, &'static str)> = match what {
            Use::Panel => vec![(
                Counter::Panel,
                budget.panel_requests_per_minute,
                MINUTE,
                "panel requests a minute",
            )],
            Use::Place => vec![(
                Counter::Places,
                budget.places_per_minute,
                MINUTE,
                "times a minute of coming into a voice room, or saying what's played",
            )],
            Use::Doing => vec![(
                Counter::Doings,
                budget.doings_per_minute,
                MINUTE,
                "times a minute of saying what it does",
            )],
            Use::Here => vec![(
                Counter::Heres,
                budget.heres_per_minute,
                MINUTE,
                "times a minute of asking who is in a voice room",
            )],
            Use::Ask => vec![(
                Counter::Asks,
                budget.asks_per_minute,
                MINUTE,
                "times a minute of taking a yes, saying how it went or taking an ask back",
            )],
            Use::PanelChange(_) => vec![
                (
                    Counter::PanelChanges,
                    budget.panel_changes_per_minute,
                    MINUTE,
                    "panel changes a minute",
                ),
                (
                    Counter::PanelBytes,
                    budget.panel_bytes_per_day,
                    DAY,
                    "bytes of panels a day",
                ),
            ],
            Use::Lines => vec![(
                Counter::Lines,
                budget.lines_per_second,
                SECOND,
                "times a second of sending lines",
            )],
            Use::SheetLines(sheet, _) => vec![
                (
                    Counter::SheetLines(sheet),
                    budget.sheet_lines_per_second,
                    SECOND,
                    "times a second of sending lines to one sheet",
                ),
                (
                    Counter::LineBytes,
                    budget.line_bytes_per_day,
                    DAY,
                    "bytes of lines a day",
                ),
            ],
            Use::DocChange(_) => vec![
                (
                    Counter::WritesMinute,
                    budget.writes_per_minute,
                    MINUTE,
                    "writes a minute",
                ),
                (
                    Counter::WritesDay,
                    budget.writes_per_day,
                    DAY,
                    "writes a day",
                ),
                (
                    Counter::DocChanges,
                    budget.doc_changes_per_hour,
                    HOUR,
                    "changes to pages an hour",
                ),
                (
                    Counter::DocBytes,
                    budget.doc_bytes_per_day,
                    DAY,
                    "bytes put into pages a day",
                ),
            ],
            Use::NewPage(_) => vec![
                (
                    Counter::WritesMinute,
                    budget.writes_per_minute,
                    MINUTE,
                    "writes a minute",
                ),
                (
                    Counter::WritesDay,
                    budget.writes_per_day,
                    DAY,
                    "writes a day",
                ),
                (
                    Counter::NewPages,
                    budget.new_pages_per_day,
                    DAY,
                    "new pages a day",
                ),
                (
                    Counter::DocBytes,
                    budget.doc_bytes_per_day,
                    DAY,
                    "bytes put into pages a day",
                ),
            ],
            Use::DocPicture => vec![
                (
                    Counter::WritesMinute,
                    budget.writes_per_minute,
                    MINUTE,
                    "writes a minute",
                ),
                (
                    Counter::WritesDay,
                    budget.writes_per_day,
                    DAY,
                    "writes a day",
                ),
                (
                    Counter::DocPictures,
                    budget.doc_pictures_per_day,
                    DAY,
                    "pictures in pages a day",
                ),
            ],
            Use::Read => vec![(
                Counter::Reads,
                budget.reads_per_minute,
                MINUTE,
                "reads a minute",
            )],
            Use::Write(channel) => vec![
                (
                    Counter::Channel(channel),
                    budget.channel_writes_per_second,
                    SECOND,
                    "writes a second in one channel",
                ),
                (
                    Counter::WritesMinute,
                    budget.writes_per_minute,
                    MINUTE,
                    "writes a minute",
                ),
                (
                    Counter::WritesDay,
                    budget.writes_per_day,
                    DAY,
                    "writes a day",
                ),
            ],
            Use::Storage => vec![(
                Counter::Storage,
                budget.storage_writes_per_minute,
                MINUTE,
                "storage writes a minute",
            )],
            Use::Acknowledge => vec![(
                Counter::FailedAcks,
                budget.failed_acks_per_minute,
                MINUTE,
                "failed acknowledgements a minute",
            )],
            Use::Answer => vec![
                (
                    Counter::WritesMinute,
                    budget.writes_per_minute,
                    MINUTE,
                    "writes a minute",
                ),
                (
                    Counter::WritesDay,
                    budget.writes_per_day,
                    DAY,
                    "writes a day",
                ),
            ],
        };
        let mut all = self.windows.lock().unwrap_or_else(|p| p.into_inner());
        if all.len() > SWEEP_ABOVE {
            all.retain(|(_, counter), hits| {
                hits.trim(now, span(*counter));
                !hits.each.is_empty()
            });
        }
        let mut refused: Option<Refused> = None;
        for &(counter, max, span, limit) in &windows {
            // Looked up, not inserted: a refused request leaves no window behind.
            let none = Hits::default();
            let held = match all.get_mut(&(installation, counter)) {
                Some(hits) => {
                    hits.trim(now, span);
                    &*hits
                }
                None => &none,
            };
            if let Some(wait) = held.wait(weight(counter), max, now, span) {
                let retry_after_s = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
                let retry_after_s = retry_after_s.max(1);
                if refused.is_none_or(|r| r.retry_after_s < retry_after_s) {
                    refused = Some(Refused {
                        retry_after_s,
                        limit,
                    });
                }
            }
        }
        if let Some(r) = refused {
            return Err(r);
        }
        for (counter, _, span, _) in windows {
            let hits = all.entry((installation, counter)).or_default();
            hits.add(now, weight(counter), span);
        }
        Ok(())
    }

    /// An acknowledgement landed: it doesn't count.
    pub fn acknowledged(&self, installation: InstallationId) {
        let mut all = self.windows.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hits) = all.get_mut(&(installation, Counter::FailedAcks)) {
            hits.undo();
        }
    }
}

fn span(counter: Counter) -> Duration {
    match counter {
        Counter::Reads
        | Counter::WritesMinute
        | Counter::Storage
        | Counter::FailedAcks
        | Counter::Panel
        | Counter::PanelChanges
        | Counter::Places
        | Counter::Heres
        | Counter::Asks
        | Counter::Doings => MINUTE,
        Counter::DocChanges => HOUR,
        Counter::WritesDay
        | Counter::PanelBytes
        | Counter::LineBytes
        | Counter::DocBytes
        | Counter::NewPages
        | Counter::DocPictures => DAY,
        Counter::Channel(_) | Counter::Lines | Counter::SheetLines(_) => SECOND,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(per_minute: u32, per_day: u32, per_second: u32, reads: u32) -> Budget {
        Budget {
            writes_per_minute: per_minute,
            reads_per_minute: reads,
            writes_per_day: per_day,
            channel_writes_per_second: per_second,
            ..Budget::default()
        }
    }

    #[test]
    fn a_manifest_only_lowers_the_instance_limits() {
        let own = Budget::default();
        assert_eq!(
            (
                own.writes_per_minute,
                own.reads_per_minute,
                own.writes_per_day
            ),
            (30, 120, 5_000)
        );
        let asked = Asked {
            writes_per_minute: Some(5),
            reads_per_minute: Some(10_000),
            writes_per_day: None,
        };
        let lowered = own.lowered_by(asked);
        assert_eq!(lowered.writes_per_minute, 5);
        assert_eq!(
            lowered.reads_per_minute, 120,
            "asking for more changes nothing"
        );
        assert_eq!(lowered.writes_per_day, 5_000);
        assert_eq!(lowered.channel_writes_per_second, 1);
    }

    #[test]
    fn one_write_a_second_per_channel_and_other_channels_are_free() {
        let l = BotLimiter::default();
        let (i, a, b) = (InstallationId::new(), ChannelId::new(), ChannelId::new());
        let t = Instant::now();
        let own = budget(30, 5_000, 1, 120);
        assert!(l.take(i, own, Use::Write(a), t).is_ok());
        let r = l.take(i, own, Use::Write(a), t).unwrap_err();
        assert_eq!(
            (r.retry_after_s, r.limit),
            (1, "writes a second in one channel")
        );
        assert!(l.take(i, own, Use::Write(b), t).is_ok());
        assert!(l.take(i, own, Use::Write(a), t + SECOND).is_ok());
    }

    #[test]
    fn writes_a_minute_count_across_channels_and_say_when_to_retry() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = budget(2, 5_000, 1, 120);
        assert!(l.take(i, own, Use::Write(ChannelId::new()), t).is_ok());
        let later = t + Duration::from_secs(20);
        assert!(l.take(i, own, Use::Write(ChannelId::new()), later).is_ok());
        let r = l
            .take(i, own, Use::Write(ChannelId::new()), later)
            .unwrap_err();
        assert_eq!((r.retry_after_s, r.limit), (40, "writes a minute"));
        assert!(
            l.take(i, own, Use::Write(ChannelId::new()), t + MINUTE)
                .is_ok()
        );
    }

    #[test]
    fn a_refused_write_counts_nowhere() {
        let l = BotLimiter::default();
        let (i, a) = (InstallationId::new(), ChannelId::new());
        let t = Instant::now();
        let own = budget(1, 5_000, 1, 120);
        assert!(l.take(i, own, Use::Write(a), t).is_ok());
        // Over the minute's limit, in another channel: that channel's second stays free.
        let b = ChannelId::new();
        assert!(l.take(i, own, Use::Write(b), t).is_err());
        let roomy = budget(30, 5_000, 1, 120);
        assert!(l.take(i, roomy, Use::Write(b), t).is_ok());
    }

    #[test]
    fn the_daily_quota_holds_after_the_minute_clears_and_the_longest_wait_is_named() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = budget(1, 2, 1, 120);
        assert!(l.take(i, own, Use::Write(ChannelId::new()), t).is_ok());
        assert!(
            l.take(i, own, Use::Write(ChannelId::new()), t + MINUTE)
                .is_ok()
        );
        let at = t + 2 * MINUTE;
        let r = l
            .take(i, own, Use::Write(ChannelId::new()), at)
            .unwrap_err();
        assert_eq!(r.limit, "writes a day");
        assert_eq!(r.retry_after_s, (DAY - 2 * MINUTE).as_secs());

        // The minute and the day both full: waiting out the minute wouldn't do.
        let k = InstallationId::new();
        let tight = budget(1, 1, 1, 120);
        assert!(l.take(k, tight, Use::Write(ChannelId::new()), t).is_ok());
        let r = l
            .take(k, tight, Use::Write(ChannelId::new()), t + SECOND)
            .unwrap_err();
        assert_eq!(r.limit, "writes a day");
    }

    #[test]
    fn answers_count_as_writes_but_not_against_a_channels_second() {
        let l = BotLimiter::default();
        let (i, a) = (InstallationId::new(), ChannelId::new());
        let t = Instant::now();
        let own = budget(3, 5_000, 1, 120);
        assert!(l.take(i, own, Use::Write(a), t).is_ok());
        assert!(l.take(i, own, Use::Answer, t).is_ok());
        assert!(l.take(i, own, Use::Answer, t).is_ok());
        assert_eq!(
            l.take(i, own, Use::Answer, t).unwrap_err().limit,
            "writes a minute"
        );
    }

    #[test]
    fn reads_and_writes_are_counted_apart_and_per_installation() {
        let l = BotLimiter::default();
        let (i, j) = (InstallationId::new(), InstallationId::new());
        let t = Instant::now();
        let own = budget(1, 5_000, 1, 1);
        assert!(l.take(i, own, Use::Read, t).is_ok());
        assert_eq!(
            l.take(i, own, Use::Read, t).unwrap_err().limit,
            "reads a minute"
        );
        assert!(l.take(i, own, Use::Write(ChannelId::new()), t).is_ok());
        assert!(l.take(j, own, Use::Read, t).is_ok());
    }

    #[test]
    fn acknowledgements_count_only_until_they_land() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = Budget {
            failed_acks_per_minute: 1,
            ..budget(1, 1, 1, 1)
        };
        for _ in 0..3 {
            assert!(l.take(i, own, Use::Acknowledge, t).is_ok());
            l.acknowledged(i);
        }
        assert!(l.take(i, own, Use::Acknowledge, t).is_ok());
        assert!(l.take(i, own, Use::Acknowledge, t).is_err());
        assert!(l.take(i, own, Use::Answer, t).is_ok(), "no write was used");
        assert!(l.take(i, own, Use::Acknowledge, t + MINUTE).is_ok());
    }

    #[test]
    fn a_days_pages_weigh_so_much_and_say_when_theres_room_for_the_next() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let hour = 60 * MINUTE;
        let own = Budget {
            panel_changes_per_minute: 2,
            panel_bytes_per_day: 100,
            ..Budget::default()
        };
        assert!(l.take(i, own, Use::PanelChange(60), t).is_ok());
        assert!(l.take(i, own, Use::PanelChange(30), t + hour).is_ok());
        let later = t + 2 * hour;
        // 10 fit now, 70 once the first has gone, and 80 only after the second.
        let r = l.take(i, own, Use::PanelChange(70), later).unwrap_err();
        assert_eq!(
            (r.retry_after_s, r.limit),
            (22 * 3_600, "bytes of panels a day")
        );
        let r = l.take(i, own, Use::PanelChange(80), later).unwrap_err();
        assert_eq!(r.retry_after_s, 23 * 3_600);
        assert!(l.take(i, own, Use::PanelChange(10), later).is_ok());
        assert!(
            l.take(i, own, Use::PanelChange(0), later).is_ok(),
            "cleared"
        );
        let r = l.take(i, own, Use::PanelChange(0), later).unwrap_err();
        assert_eq!(r.limit, "panel changes a minute");
        assert!(l.take(i, own, Use::Panel, later).is_ok(), "counted apart");
        assert!(l.take(i, own, Use::PanelChange(60), t + DAY).is_ok());
    }

    #[test]
    fn live_lines_are_counted_by_the_bot_the_sheet_and_the_day() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = Budget {
            line_bytes_per_day: 100,
            ..Budget::default()
        };
        for _ in 0..8 {
            assert!(l.take(i, own, Use::Lines, t).is_ok());
        }
        assert!(l.take(i, own, Use::Lines, t).is_err());
        assert!(l.take(i, own, Use::Lines, t + SECOND).is_ok());
        for _ in 0..2 {
            assert!(l.take(i, own, Use::SheetLines(1, 20), t).is_ok());
        }
        let r = l.take(i, own, Use::SheetLines(1, 20), t).unwrap_err();
        assert_eq!(r.limit, "times a second of sending lines to one sheet");
        assert!(l.take(i, own, Use::SheetLines(2, 60), t).is_ok());
        let later = t + 60 * MINUTE;
        let r = l.take(i, own, Use::SheetLines(1, 1), later).unwrap_err();
        assert_eq!(r.limit, "bytes of lines a day");
        assert!(l.take(i, own, Use::PanelChange(1), later).is_ok(), "apart");
        assert!(l.take(i, own, Use::SheetLines(1, 100), t + DAY).is_ok());
    }

    #[test]
    fn an_agents_changes_are_writes_and_have_an_hour_and_a_day_of_their_own() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = Budget {
            doc_changes_per_hour: 2,
            doc_bytes_per_day: 100,
            ..budget(3, 5_000, 1, 1)
        };
        assert!(l.take(i, own, Use::DocChange(60), t).is_ok());
        let r = l.take(i, own, Use::DocChange(41), t).unwrap_err();
        assert_eq!(r.limit, "bytes put into pages a day");
        assert!(l.take(i, own, Use::DocChange(0), t).is_ok());
        let r = l.take(i, own, Use::DocChange(0), t).unwrap_err();
        assert_eq!(
            (r.retry_after_s, r.limit),
            (3_600, "changes to pages an hour")
        );
        assert!(l.take(i, own, Use::Answer, t).is_ok());
        let r = l.take(i, own, Use::Answer, t).unwrap_err();
        assert_eq!(r.limit, "writes a minute");
        assert!(l.take(i, own, Use::DocChange(40), t + HOUR).is_ok());
    }

    #[test]
    fn an_agents_new_pages_and_pictures_have_a_day_of_their_own() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = Budget {
            new_pages_per_day: 2,
            doc_pictures_per_day: 1,
            doc_bytes_per_day: 100,
            ..budget(5, 5_000, 1, 1)
        };
        assert!(l.take(i, own, Use::NewPage(60), t).is_ok());
        // What's put into new pages and into those there are is counted together.
        let r = l.take(i, own, Use::DocChange(41), t).unwrap_err();
        assert_eq!(r.limit, "bytes put into pages a day");
        assert!(l.take(i, own, Use::NewPage(0), t).is_ok());
        let r = l.take(i, own, Use::NewPage(0), t).unwrap_err();
        assert_eq!((r.retry_after_s, r.limit), (86_400, "new pages a day"));
        assert!(l.take(i, own, Use::DocPicture, t).is_ok());
        let r = l.take(i, own, Use::DocPicture, t).unwrap_err();
        assert_eq!(r.limit, "pictures in pages a day");
        // Each was a write too.
        assert!(l.take(i, own, Use::Answer, t).is_ok());
        assert!(l.take(i, own, Use::Answer, t).is_ok());
        let r = l.take(i, own, Use::Answer, t).unwrap_err();
        assert_eq!(r.limit, "writes a minute");
        assert!(l.take(i, own, Use::NewPage(100), t + DAY).is_ok());
    }

    #[test]
    fn keeping_things_is_counted_apart_from_writes() {
        let l = BotLimiter::default();
        let i = InstallationId::new();
        let t = Instant::now();
        let own = Budget {
            storage_writes_per_minute: 1,
            ..budget(1, 1, 1, 1)
        };
        assert!(l.take(i, own, Use::Storage, t).is_ok());
        let r = l.take(i, own, Use::Storage, t).unwrap_err();
        assert_eq!((r.retry_after_s, r.limit), (60, "storage writes a minute"));
        assert!(l.take(i, own, Use::Answer, t).is_ok());
    }
}
