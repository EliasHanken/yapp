//! What an agent's computer has to remember so that no order works twice: the newest order taken,
//! the numbers of that second, each device's last order, and the latest time its clock showed.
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
    /// lost. The owner has to be told. There can be more before it.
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
    /// The latest time this computer's clock showed.
    clock: Time,
    /// The highest `issued` ever taken, from any device.
    newest: Option<Time>,
    /// The numbers taken with exactly that `issued`. Older ones needn't be kept, as everything
    /// older is refused, whatever a clock says.
    numbers: Vec<Number>,
    /// The last number taken from each device.
    last: Vec<(DeviceKeyFingerprint, Number)>,
}

impl Kept {
    /// For an agent that is being connected, and never else: an empty memory takes orders again
    /// that were done. Connecting has to give the agent a new key as well, so that orders to
    /// the one before are for another key.
    pub fn when_connecting(now: Time) -> Kept {
        Kept {
            clock: now,
            newest: None,
            numbers: Vec::new(),
            last: Vec::new(),
        }
    }

    /// The bytes to save, the same ones in both places.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut to = Writer::new(&DOMAIN);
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
        to.done()
    }

    /// From what was saved in the two places, or `None` for one where there's nothing. A
    /// computer brought back from a backup shows here, if one of them isn't in it.
    pub fn from_both_places(
        first: Option<&[u8]>,
        second: Option<&[u8]>,
    ) -> Result<Kept, MemoryError> {
        let (Some(first), Some(second)) = (first, second) else {
            return Err(MemoryError::Unavailable);
        };
        let kept = Kept::read(first).map_err(|_| MemoryError::Unavailable)?;
        let other = Kept::read(second).map_err(|_| MemoryError::Unavailable)?;
        if kept != other {
            return Err(MemoryError::PlacesDiffer);
        }
        Ok(kept)
    }

    fn read(bytes: &[u8]) -> Result<Kept, Malformed> {
        let mut from = Reader::new(bytes, &DOMAIN)?;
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
        from.end()?;
        Ok(Kept {
            clock,
            newest,
            numbers,
            last,
        })
    }

    /// Only after the owner said so, at this computer: its clock had jumped ahead and is right
    /// now. Which orders were taken stays.
    pub fn set_clock_right(&mut self, now: Time) {
        self.clock = now;
    }

    /// The time to check with: never earlier than one before it.
    pub(crate) fn see_time(&mut self, now: Time) -> Result<Time, Refusal> {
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
        match self.newest {
            Some(newest) if issued < newest => {
                return Err(Refusal::NewerTaken { issued, newest });
            }
            Some(newest) if issued == newest => {
                if self.numbers.contains(&number) {
                    return Err(Refusal::UsedBefore);
                }
                self.numbers.push(number);
            }
            _ => {
                self.newest = Some(issued);
                self.numbers = vec![number];
            }
        }
        let last = self
            .last
            .iter()
            .find(|(d, _)| *d == device)
            .map(|(_, n)| *n);
        // A device that isn't trusted any more needs no line, so the list stays short.
        let trusted: Vec<_> = trusted.iter().map(DevicePublicKey::fingerprint).collect();
        self.last
            .retain(|(d, _)| *d != device && trusted.contains(d));
        self.last.push((device, number));
        Ok(match (previous, last) {
            (None, None) => Follows::First,
            (None, Some(_)) => Follows::StartsAgain,
            (Some(previous), Some(last)) if previous == last => Follows::TheLastTaken,
            (Some(previous), _) => Follows::AMissingOne(previous),
        })
    }
}

/// Where an agent's [`Kept`] is stored: on its computer's own disk, in two places, one of them
/// outside the agent's folder and, where that can be, outside what a backup brings back.
pub trait OrderMemory {
    /// Reads what's kept, has `change` change it, saves it, and only then gives back what
    /// `change` said. The check gives out no order before this returns, so:
    ///
    /// - **Saved first, done after.** Both places are safely on the disk (`fsync`, and the
    ///   folder's too) before this returns. If the computer stops in between, the order is lost,
    ///   and never done twice.
    /// - **One step,** also between processes: hold a lock from reading to saving. Whatever else
    ///   has to change with an order (the open question, the work handed in) belongs in it.
    /// - **Never an empty start.** What can't be read or saved, or is gone though the agent was
    ///   connected, is [`MemoryError::Unavailable`]. [`Kept::from_both_places`] says so.
    /// - **If the two places differ,** nothing is taken until the owner was asked at this
    ///   computer.
    ///
    /// `change` changes things for a refused order too (the clock), so save then as well.
    fn change<R>(&mut self, change: impl FnOnce(&mut Kept) -> R) -> Result<R, MemoryError>;
}

/// Remembers that this computer's clock shows `now`. An order that a server holds back never
/// gets to the check, so the check alone can't know how late it already was: call this when the
/// agent starts, and then at least every minute while it runs. Until it's gone well, take no
/// orders.
pub fn note_the_time(memory: &mut impl OrderMemory, now: Time) -> Result<(), Refusal> {
    memory.change(|kept| kept.see_time(now).map(|_| ()))?
}
