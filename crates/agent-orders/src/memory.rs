//! What an agent's computer has to remember so that no order works twice: the newest order taken,
//! the numbers of that second, each device's last order, the orders that weren't done, and the
//! latest time its clock showed.
//!
//! The rules are here, in [`Kept`], and not in the program that stores it. That program only
//! brings the bytes to the disk and back, as [`OrderMemory`] says.

use crate::bytes::{Domain, Malformed, Reader, Time, Writer};
use crate::check::Refusal;
use crate::keys::{DeviceKeyFingerprint, DevicePublicKey};
use crate::order::Number;

/// How far this computer's clock may be behind a time it showed before: a minute, for a clock
/// that is set right by a little. The latest time counts meanwhile, so nothing gets younger.
/// Further behind, nothing is taken ([`Refusal::ClockWentBack`]).
pub const CLOCK_STEP_SECONDS: u64 = 60;

/// How many orders that weren't done are remembered. Once there are so many, none is forgotten:
/// every order is refused ([`Refusal::MemoryFull`]) until the agent is connected anew.
pub const MAX_NOT_DONE: usize = 1024;

const DOMAIN: Domain = Domain {
    name: b"yapp/agent-kept/",
    version: b"1\0",
};

/// How an order follows on the one before it from the same device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follows {
    /// It says it's the device's first to this agent, and none was taken before.
    First,
    /// It follows on the last one that was taken.
    TheLastTaken,
    /// The owner sent this one before it, and it wasn't taken: it was refused, held back or
    /// lost. From now on it's refused, so tell the owner that it isn't done, in the answer to this
    /// order and not in an aside. There can be more before it.
    AMissingOne(Number),
    /// It says it's the first, though others were taken: the app has lost what it remembered.
    /// Whether one is missing can't be said.
    StartsAgain,
}

/// Why what's kept can't be used. Neither is ever answered with an empty start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("what's remembered about orders couldn't be read or saved")]
    Unavailable,
    #[error("the two places where orders are remembered differ")]
    PlacesDiffer,
}

/// What is remembered for one agent. Only connecting the agent makes a new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// How often it was changed. It tells a place that's one save behind from an old one.
    step: u64,
    /// The latest time this computer's clock showed.
    clock: Time,
    /// The highest `issued` ever taken, from any device.
    newest: Option<Time>,
    /// The numbers taken with exactly that `issued`. Older ones needn't be kept, as everything
    /// older is refused, whatever a clock says.
    numbers: Vec<Number>,
    /// The last number taken from each device.
    /// Two for one device after two places were joined that differed in it.
    last: Vec<(DeviceKeyFingerprint, Number)>,
    /// Orders that the owner was told aren't done.
    not_done: Vec<NotDone>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NotDone {
    number: Number,
    /// `None` for one that's missing: it never came. One that did is forgotten when a newer one
    /// was taken, as that rules it out as well.
    issued: Option<Time>,
}

impl Kept {
    /// For an agent that is being connected, and never else: an empty memory takes orders again
    /// that were done. Connecting has to give the agent a new key as well, so that orders to
    /// the one before are for another key.
    pub fn when_connecting(now: Time) -> Kept {
        Kept {
            step: 0,
            clock: now,
            newest: None,
            numbers: Vec::new(),
            last: Vec::new(),
            not_done: Vec::new(),
        }
    }

    /// The bytes to save, the same ones in both places.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut to = Writer::new(&DOMAIN);
        to.raw(&self.step.to_be_bytes());
        to.time(self.clock);
        let newest = self.newest.map(|time| time.unix_seconds().to_be_bytes());
        to.optional(newest.as_ref().map(|time| time.as_slice()));
        to.long_count(self.numbers.len());
        self.numbers.iter().for_each(|n| to.raw(n.as_bytes()));
        to.long_count(self.last.len());
        for (device, number) in &self.last {
            to.raw(device.as_bytes());
            to.raw(number.as_bytes());
        }
        to.long_count(self.not_done.len());
        for one in &self.not_done {
            to.raw(one.number.as_bytes());
            let issued = one.issued.map(|time| time.unix_seconds().to_be_bytes());
            to.optional(issued.as_ref().map(|time| time.as_slice()));
        }
        to.done()
    }

    /// From what was saved in the two places, or `None` for one where there's nothing. A
    /// computer brought back from a backup shows here, if one of them isn't in it.
    pub fn from_both_places(
        first: Option<&[u8]>,
        second: Option<&[u8]>,
    ) -> Result<Kept, MemoryError> {
        let (first, second) = Kept::read_both(first, second)?;
        if first != second {
            return Err(MemoryError::PlacesDiffer);
        }
        Ok(first)
    }

    /// Joins two places that differ, only after the owner said so at this computer. Whatever
    /// either of them refuses, the joined one refuses too. If a place is gone or can't be read
    /// there's nothing to join, and the agent has to be connected anew.
    pub fn join(first: Option<&[u8]>, second: Option<&[u8]>) -> Result<Kept, MemoryError> {
        let (first, second) = Kept::read_both(first, second)?;
        Ok(first.joined(second))
    }

    /// For the agent's start, without asking anybody: what's kept, if the places are the same or
    /// the computer stopped after it had saved the first and before it had saved the second.
    /// Otherwise they differ, and that's for the owner. Why this is safe is in
    /// `docs/security/signed-orders.md`.
    pub fn after_a_stop_between_saves(
        first: Option<&[u8]>,
        second: Option<&[u8]>,
    ) -> Result<Kept, MemoryError> {
        let (first, second) = Kept::read_both(first, second)?;
        if first != second && second.step.checked_add(1) != Some(first.step) {
            return Err(MemoryError::PlacesDiffer);
        }
        Ok(first.joined(second))
    }

    fn read_both(first: Option<&[u8]>, second: Option<&[u8]>) -> Result<(Kept, Kept), MemoryError> {
        let read = |place: Option<&[u8]>| {
            place
                .and_then(|bytes| Kept::read(bytes).ok())
                .ok_or(MemoryError::Unavailable)
        };
        Ok((read(first)?, read(second)?))
    }

    fn joined(self, other: Kept) -> Kept {
        let (mut kept, older) = if self.newest >= other.newest {
            (self, other)
        } else {
            (other, self)
        };
        kept.step = kept.step.max(older.step);
        kept.clock = kept.clock.max(older.clock);
        if kept.newest == older.newest {
            add_new(&mut kept.numbers, older.numbers);
        }
        // Both of a device's last orders, if they differ. In the newest second an order has to
        // follow on each of them, so none of that device's is taken any more.
        add_new(&mut kept.last, older.last);
        // Nothing is dropped here, not even what the newest order rules out: a place that was full
        // has to stay full, as it couldn't remember all.
        add_new(&mut kept.not_done, older.not_done);
        kept
    }

    fn read(bytes: &[u8]) -> Result<Kept, Malformed> {
        let mut from = Reader::new(bytes, &DOMAIN)?;
        let step = u64::from_be_bytes(from.raw()?);
        let clock = from.time()?;
        let newest = from.optional(Reader::time)?;
        let numbers = (0..from.long_count()?)
            .map(|_| from.raw().map(Number::from_random))
            .collect::<Result<_, _>>()?;
        let last = (0..from.long_count()?)
            .map(|_| {
                let device = DeviceKeyFingerprint::from_bytes(from.raw()?);
                Ok((device, Number::from_random(from.raw()?)))
            })
            .collect::<Result<_, _>>()?;
        let not_done = (0..from.long_count()?)
            .map(|_| {
                Ok(NotDone {
                    number: Number::from_random(from.raw()?),
                    issued: from.optional(Reader::time)?,
                })
            })
            .collect::<Result<_, _>>()?;
        from.end()?;
        Ok(Kept {
            step,
            clock,
            newest,
            numbers,
            last,
            not_done,
        })
    }

    /// Only after the owner said so, at this computer: its clock had jumped ahead and is right
    /// now. Which orders were taken stays, and so does the newest: if one was taken while the
    /// clocks were ahead, every order is [`Refusal::NewerTaken`] until that time. The way out is
    /// then to connect the agent anew, with a new key ([`Kept::when_connecting`]).
    pub fn set_clock_right(&mut self, now: Time) {
        self.step += 1;
        self.clock = now;
    }

    /// The time to check with: never earlier than one before it.
    pub(crate) fn see_time(&mut self, now: Time) -> Result<Time, Refusal> {
        self.step += 1;
        if now.plus(CLOCK_STEP_SECONDS) < self.clock {
            return Err(Refusal::ClockWentBack {
                now,
                latest: self.clock,
            });
        }
        self.clock = self.clock.max(now);
        Ok(self.clock)
    }

    /// Takes the order with `number`, or says why not. Changes nothing if it's refused.
    pub(crate) fn take(
        &mut self,
        number: Number,
        issued: Time,
        device: DeviceKeyFingerprint,
        previous: Option<Number>,
        trusted: &[DevicePublicKey],
    ) -> Result<Follows, Refusal> {
        let same_second = self.newest == Some(issued);
        if let Some(newest) = self.newest.filter(|newest| issued < *newest) {
            return Err(Refusal::NewerTaken { issued, newest });
        }
        if same_second && self.numbers.contains(&number) {
            return Err(Refusal::UsedBefore);
        }
        if self.not_done.iter().any(|one| one.number == number) {
            return Err(Refusal::NotDoneBefore);
        }
        if self.not_done.len() >= MAX_NOT_DONE {
            return Err(Refusal::MemoryFull);
        }
        let last: Vec<Number> = self
            .last
            .iter()
            .filter(|(d, _)| *d == device)
            .map(|(_, number)| *number)
            .collect();
        // Within a second the time doesn't tell which of a device's orders came first.
        let follows_all = last
            .iter()
            .filter(|last| self.numbers.contains(last))
            .all(|last| previous == Some(*last));
        if same_second && !follows_all {
            return Err(Refusal::OutOfOrder);
        }

        if !same_second {
            self.newest = Some(issued);
            self.numbers.clear();
        }
        self.numbers.push(number);
        let follows = match previous {
            None if last.is_empty() => Follows::First,
            None => Follows::StartsAgain,
            Some(previous) if last.contains(&previous) => Follows::TheLastTaken,
            Some(previous) => {
                self.wont_do(previous, None);
                Follows::AMissingOne(previous)
            }
        };
        self.not_done
            .retain(|one| one.issued.is_none_or(|t| t >= issued));
        // A device that isn't trusted any more needs no line, so the list stays short.
        let trusted: Vec<_> = trusted.iter().map(DevicePublicKey::fingerprint).collect();
        self.last
            .retain(|(d, _)| *d != device && trusted.contains(d));
        self.last.push((device, number));
        Ok(follows)
    }

    /// Remembers that the owner hears a no to the order with `number`, so it's never taken later.
    /// `issued` is `None` for one that never came.
    pub(crate) fn wont_do(&mut self, number: Number, issued: Option<Time>) {
        let ruled_out = issued.is_some_and(|issued| self.newest > Some(issued));
        if ruled_out || self.numbers.contains(&number) {
            return;
        }
        if let Some(one) = self.not_done.iter_mut().find(|one| one.number == number) {
            one.issued = one.issued.or(issued);
        } else if self.not_done.len() < MAX_NOT_DONE {
            // When it's full nothing is taken any more, so nothing has to be added.
            self.not_done.push(NotDone { number, issued });
        }
    }
}

fn add_new<T: PartialEq>(to: &mut Vec<T>, from: Vec<T>) {
    for one in from {
        if !to.contains(&one) {
            to.push(one);
        }
    }
}

/// Where an agent's [`Kept`] is stored: on its computer's own disk, in two places, one of them
/// outside the agent's folder and, where that can be, outside what a backup brings back.
pub trait OrderMemory {
    /// Reads what's kept, has `change` change it, saves it, and only then gives back what
    /// `change` said. The check gives out no order before this returns, so:
    ///
    /// - **Saved first, done after.** The first place is safely on the disk (`fsync`, and the
    ///   folder's too) before the second is begun, and the second before this returns. Each is a
    ///   new file that takes the old one's name, so none is ever half written. If the computer
    ///   stops in between, the order is lost, and never done twice
    ///   ([`Kept::after_a_stop_between_saves`]).
    /// - **One step,** also between processes: hold a lock from reading to saving. Whatever else
    ///   has to change with an order (the open question, the work handed in) belongs in it.
    /// - **Never an empty start.** What can't be read or saved, or is gone though the agent was
    ///   connected, is [`MemoryError::Unavailable`]. [`Kept::from_both_places`] says so.
    /// - **If the two places differ,** nothing is taken until the owner was asked at this
    ///   computer ([`Kept::join`]).
    ///
    /// `change` changes things for a refused order too (the clock, and that it isn't done), so
    /// save then as well.
    fn change<R>(&mut self, change: impl FnOnce(&mut Kept) -> R) -> Result<R, MemoryError>;
}

/// Remembers that this computer's clock shows `now`. An order that a server holds back never
/// gets to the check, so the check alone can't know how late it already was: call this when the
/// agent starts, and then at least every minute while it runs. Until it's gone well, take no
/// orders.
pub fn note_the_time(memory: &mut impl OrderMemory, now: Time) -> Result<(), Refusal> {
    memory.change(|kept| kept.see_time(now).map(|_| ()))?
}
