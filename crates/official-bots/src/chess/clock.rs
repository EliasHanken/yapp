//! Both players' clocks (docs/plans/2026-12-26-chess.md, section 4). They know no time of
//! their own: each call says what time it is.
//!
//! **Nobody loses because of us.** While the bot or the server is away the clocks stand
//! still, and afterwards until the player to move is back at the board, for [`GRACE`] at
//! most. **And nobody gets out of losing by going away:** a player's own clock goes on.
//!
//! - Time is counted in small steps, from one call to the next. A step longer than [`LULL`]
//!   means that the bot itself stood still or the computer's clock was set, and takes
//!   nothing off anyone. So somebody has to call every [`BEAT`] while a game runs, as the
//!   bot does anyway to keep it.
//! - An older time counts for nothing, so no second is taken twice. Only if older ones go
//!   on for more than [`LULL`], with none like the last between them, was the computer's
//!   clock set back: time is counted from there, and what went by until then is free.
//! - Times alone can't tell such a clock from a long run of old times read out again. So the
//!   desk has to give the time at which it handles a thing, never one that came with it.
//! - A player's clock starts with their own first move. For that move they have
//!   [`FIRST_MOVE`] instead.

use std::time::Duration;

use time::OffsetDateTime;

use super::position::Side;

/// How often a running game has to hear what time it is.
pub const BEAT: Duration = Duration::from_secs(2);
/// A step longer than this is no thinking: nobody was counting.
pub const LULL: Duration = Duration::from_secs(10);
/// How long a player has for their first move.
pub const FIRST_MOVE: Duration = Duration::from_secs(2 * 60);
/// How long the clocks wait for the players after the bot or the server was away.
pub const GRACE: Duration = Duration::from_secs(60);
/// After this long without one player, the other may claim the win.
pub const CLAIM: Duration = Duration::from_secs(60);

/// How long each player has for the whole game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Five,
    Ten,
    Thirty,
}

impl Limit {
    pub const ALL: [Limit; 3] = [Limit::Five, Limit::Ten, Limit::Thirty];

    pub fn minutes(self) -> u8 {
        match self {
            Limit::Five => 5,
            Limit::Ten => 10,
            Limit::Thirty => 30,
        }
    }

    pub fn of_minutes(minutes: u8) -> Option<Limit> {
        Limit::ALL.into_iter().find(|l| l.minutes() == minutes)
    }

    pub fn time(self) -> Duration {
        Duration::from_secs(60 * u64::from(self.minutes()))
    }
}

/// Where a player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seat {
    Here,
    /// We were away, and wait this much longer for them.
    Awaited(Duration),
    /// Gone for this long, by the clock's own count.
    Gone(Duration),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    /// What each has left for the game.
    left: [Duration; 2],
    /// What the player to move has left for their first move.
    first: Duration,
    seats: [Seat; 2],
    /// The bot or the server is away: nothing counts.
    still: bool,
    /// The last time heard, but for the part of a millisecond not counted yet.
    heard: OffsetDateTime,
    /// Times much older than that, as long as they go on by themselves: from when to when.
    older: Option<(OffsetDateTime, OffsetDateTime)>,
}

impl Clock {
    pub fn new(limit: Limit, now: OffsetDateTime) -> Clock {
        Clock {
            left: [limit.time(); 2],
            first: FIRST_MOVE,
            seats: [Seat::Here; 2],
            still: false,
            heard: now,
            older: None,
        }
    }

    /// One read back: it stands still.
    pub fn kept(left: [Duration; 2], first: Duration, now: OffsetDateTime) -> Clock {
        Clock {
            left,
            first,
            seats: [Seat::Awaited(GRACE); 2],
            still: true,
            heard: now,
            older: None,
        }
    }

    /// How long it is since the last call, if that can be believed.
    fn step(&mut self, now: OffsetDateTime) -> Duration {
        let step = now - self.heard;
        if self.heard - now > LULL {
            self.set_back(now);
            return Duration::ZERO;
        }
        self.older = None;
        if step > LULL {
            self.heard = now;
            return Duration::ZERO;
        }
        // Whole milliseconds, as they're kept; the rest counts next time. A call that comes
        // a little late, with an older time, changes nothing.
        let millis = u64::try_from(step.whole_milliseconds()).unwrap_or(0);
        let step = Duration::from_millis(millis);
        self.heard += step;
        step
    }

    /// `now` is much older than the last time heard: go on from there once it's sure that
    /// this wasn't only a time that came late.
    fn set_back(&mut self, now: OffsetDateTime) {
        let goes_on = |last: OffsetDateTime| (now - last).unsigned_abs() <= LULL;
        let (first, last) = match self.older {
            Some((first, last)) if goes_on(last) => (first, last.max(now)),
            _ => (now, now),
        };
        self.older = Some((first, last));
        if last - first > LULL {
            self.heard = last;
            self.older = None;
        }
    }

    /// Let the time until `now` pass, with the half move after `ply` to be made. Whether
    /// that player's time is up.
    pub fn pass(&mut self, ply: usize, now: OffsetDateTime) -> bool {
        let step = self.step(now);
        if self.still {
            return false;
        }
        let mover = Side::after(ply) as usize;
        let waited = match self.seats[mover] {
            Seat::Awaited(more) => more.min(step),
            _ => Duration::ZERO,
        };
        for seat in &mut self.seats {
            *seat = match *seat {
                Seat::Here => Seat::Here,
                Seat::Awaited(more) if step < more => Seat::Awaited(more - step),
                Seat::Awaited(more) => Seat::Gone(step - more),
                Seat::Gone(long) => Seat::Gone(long + step),
            };
        }
        let left = self.running(ply);
        *left = left.saturating_sub(step - waited);
        left.is_zero()
    }

    /// What the player to move is using up.
    fn running(&mut self, ply: usize) -> &mut Duration {
        match ply {
            0 | 1 => &mut self.first,
            _ => &mut self.left[Side::after(ply) as usize],
        }
    }

    /// A half move was made; `ply` of them now.
    pub fn moved(&mut self, ply: usize) {
        if ply == 1 {
            self.first = FIRST_MOVE;
        }
    }

    pub fn left(&self, side: Side) -> Duration {
        self.left[side as usize]
    }

    pub fn first(&self) -> Duration {
        self.first
    }

    /// The bot or the server is away.
    pub fn stand_still(&mut self) {
        self.still = true;
    }

    /// Both are there again: now for the players. Nothing if it wasn't standing still.
    pub fn go_on(&mut self) {
        if std::mem::take(&mut self.still) {
            self.seats = [Seat::Awaited(GRACE); 2];
        }
    }

    pub fn is_still(&self) -> bool {
        self.still
    }

    /// Whether the clock of the player to move counts.
    pub fn runs(&self, ply: usize) -> bool {
        !self.still && !matches!(self.seats[Side::after(ply) as usize], Seat::Awaited(_))
    }

    /// How long until something may happen by itself, a [`BEAT`] at most.
    pub fn next(&self, ply: usize) -> Duration {
        let side = Side::after(ply) as usize;
        let until = match (self.still, self.seats[side], ply) {
            (true, ..) => BEAT,
            (false, Seat::Awaited(more), _) => more,
            (false, _, 0 | 1) => self.first,
            (false, ..) => self.left[side],
        };
        until.min(BEAT)
    }

    pub fn here(&mut self, side: Side) {
        self.seats[side as usize] = Seat::Here;
    }

    pub fn gone(&mut self, side: Side) {
        let seat = &mut self.seats[side as usize];
        if *seat == Seat::Here {
            *seat = Seat::Gone(Duration::ZERO);
        }
    }

    /// `side` is waited for from now on.
    pub fn awaits(&mut self, side: Side) {
        self.seats[side as usize] = Seat::Awaited(GRACE);
    }

    /// Whether we were away, and `side` isn't back yet.
    pub fn is_awaited(&self, side: Side) -> bool {
        !self.still && matches!(self.seats[side as usize], Seat::Awaited(_))
    }

    /// How long `side` has been gone, if they are.
    pub fn gone_for(&self, side: Side) -> Option<Duration> {
        match self.seats[side as usize] {
            Seat::Gone(long) => Some(long),
            Seat::Here | Seat::Awaited(_) => None,
        }
    }
}
