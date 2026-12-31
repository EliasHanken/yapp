//! How often the agent changes pages and makes some. The server takes 60 changes an hour, 20 pages
//! and 200 KB a day from it, and counts each request, also one that it refuses. What's written in
//! between is held to less than that, so there's always some left for how a job ended: no page stays
//! in the middle.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

const MINUTE: Duration = Duration::from_mins(1);
const HOUR: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);
/// Of the server's 60 and 200 KB. The rest is for results, and for the word about a Stop.
const IN_AN_HOUR: usize = 50;
const BYTES_IN_A_DAY: usize = 180_000;
/// Of the server's 20. The rest is for the pages of jobs.
const PAGES_IN_A_DAY: usize = 10;
/// Of the 120 reads that the server takes in a minute. The rest is for what the AI reads.
const LOOKS_IN_A_MINUTE: usize = 60;
/// A job's page grows this often at most, so what comes at once goes out as one change.
const EVERY: Duration = Duration::from_secs(5);
/// So many in a row, when people have just opened it or after a quiet while. Then one for each of
/// these, which lasts for the whole hour.
const IN_A_ROW: u32 = 10;
const STEADY: Duration = Duration::from_secs(90);

/// What the server counts, with the bytes in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Change(usize),
    NewPage(usize),
    /// Who sees a page now.
    Look,
}

impl Request {
    fn bytes(self) -> usize {
        match self {
            Request::Change(bytes) | Request::NewPage(bytes) => bytes,
            Request::Look => 0,
        }
    }
}

#[derive(Debug, Default)]
pub struct Pace {
    /// What was sent in the last day, and when.
    sent: VecDeque<(Instant, Request)>,
    grew: Option<Instant>,
    /// When the pages of jobs have as many in a row before them again.
    rested: Option<Instant>,
}

impl Pace {
    /// Whether `request` may go out, if it isn't the page of a job or the end of one.
    pub fn has_room(&mut self, now: Instant, request: Request) -> bool {
        let in_the_last = |span: Duration| move |at: Instant| now.duration_since(at) < span;
        self.sent.retain(|(at, sent)| match sent {
            Request::Look => in_the_last(MINUTE)(*at),
            _ => in_the_last(DAY)(*at),
        });
        let bytes: usize = self.sent.iter().map(|(_, sent)| sent.bytes()).sum();
        let pages = |(_, sent): &&(Instant, Request)| matches!(sent, Request::NewPage(_));
        let looks = |(_, sent): &&(Instant, Request)| *sent == Request::Look;
        let counts = match request {
            Request::NewPage(_) => self.sent.iter().filter(pages).count() < PAGES_IN_A_DAY,
            Request::Change(_) => {
                let changes = self.sent.iter().filter(|one| !pages(one) && !looks(one));
                changes.filter(|(at, _)| in_the_last(HOUR)(*at)).count() < IN_AN_HOUR
            }
            Request::Look => self.sent.iter().filter(looks).count() < LOOKS_IN_A_MINUTE,
        };
        counts && bytes < BYTES_IN_A_DAY
    }

    /// Whether the page of a job may grow now, by this `change`.
    pub fn may_grow(&mut self, now: Instant, change: Request) -> bool {
        let lately = |grew: Instant| now.duration_since(grew) < EVERY;
        let tired = |rested: Instant| rested > now + STEADY * (IN_A_ROW - 1);
        let rests = self.grew.is_some_and(lately) || self.rested.is_some_and(tired);
        !rests && self.has_room(now, change) && self.has_room(now, Request::Look)
    }

    pub fn grows(&mut self, now: Instant, change: Request) {
        self.grew = Some(now);
        let from = self.rested.map_or(now, |rested| rested.max(now));
        self.rested = Some(from + STEADY);
        self.sends(now, change);
    }

    /// Any other goes out.
    pub fn sends(&mut self, now: Instant, request: Request) {
        self.sent.push_back((now, request));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGE: Request = Request::Change(100);
    const PAGE: Request = Request::NewPage(100);

    #[test]
    fn a_page_grows_all_hour_and_leaves_room_for_its_end() {
        let now = Instant::now();
        let mut pace = Pace::default();
        let mut grew = Vec::new();
        for second in 0..7200 {
            let now = now + Duration::from_secs(second);
            if pace.may_grow(now, CHANGE) {
                pace.grows(now, CHANGE);
                grew.push(second);
            }
        }
        assert_eq!(grew[..11], [0, 5, 10, 15, 20, 25, 30, 35, 40, 45, 90]);
        assert!(grew.windows(2).all(|two| two[1] - two[0] <= 90), "{grew:?}");
        for from in 0..3600 {
            let hour = grew.iter().filter(|at| (from..from + 3600).contains(*at));
            assert!(hour.count() <= IN_AN_HOUR);
        }
        // After a quiet while there's some for a burst again.
        let later = now + Duration::from_secs(7200 + 450);
        for n in 0..4 {
            assert!(pace.may_grow(later + EVERY * n, CHANGE));
            pace.grows(later + EVERY * n, CHANGE);
        }
    }

    #[test]
    fn what_the_ai_changes_itself_counts_too() {
        let now = Instant::now();
        let mut pace = Pace::default();
        for _ in 0..IN_AN_HOUR {
            assert!(pace.has_room(now, CHANGE));
            pace.sends(now, CHANGE);
        }
        assert!(!pace.has_room(now, CHANGE) && !pace.may_grow(now + EVERY, CHANGE));
        assert!(pace.may_grow(now + HOUR, CHANGE));
        pace.sends(now, Request::Change(BYTES_IN_A_DAY));
        assert!(!pace.has_room(now + HOUR, CHANGE) && !pace.has_room(now + HOUR, PAGE));
        assert!(pace.has_room(now + DAY, CHANGE));
    }

    /// As the server counts them: apart from the changes, and for a day.
    #[test]
    fn some_pages_are_left_for_jobs() {
        let now = Instant::now();
        let mut pace = Pace::default();
        for _ in 0..PAGES_IN_A_DAY {
            assert!(pace.has_room(now, PAGE));
            pace.sends(now, PAGE);
        }
        assert!(!pace.has_room(now + HOUR, PAGE) && pace.has_room(now, CHANGE));
        assert!(pace.has_room(now + DAY, PAGE));
    }

    /// Asking who sees a page takes none of the changes, and leaves the AI some reads.
    #[test]
    fn looks_count_by_themselves() {
        let now = Instant::now();
        let mut pace = Pace::default();
        for _ in 0..LOOKS_IN_A_MINUTE {
            assert!(pace.may_grow(now, CHANGE));
            pace.sends(now, Request::Look);
        }
        assert!(!pace.may_grow(now, CHANGE) && pace.has_room(now, CHANGE));
        assert!(pace.may_grow(now + MINUTE, CHANGE));
    }
}
