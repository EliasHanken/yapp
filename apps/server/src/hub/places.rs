//! Bots that play in voice rooms ([`yapp_protocol::bot_voice`], T189). A bot has a place there
//! and no seat: it takes nobody's room, keeps no call or temporary room open, and nothing that
//! asks for a seat finds one. Places are here, in memory, beside the only-sound shares
//! ([`super::company`]), and people see them as such. Whether a bot may have one is asked
//! elsewhere ([`crate::apps::speaking`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use tokio::sync::{broadcast, watch};
use yapp_domain::{ChannelId, InstallationId, ProgramName, UserId};
use yapp_protocol::bot_voice::{MAX_BOTS_IN_ROOM, MAX_ROOMS_OF_BOT, PlaceEnded};

use crate::apps::bot::BotTokenHash;

use super::company::OnlySound;
use super::voice::{Outbox, SeatChange, Seats};
use super::{Hub, Inner};

/// How long a bot with a pass has to come into the media server's room.
pub const COME_WITHIN: Duration = Duration::from_secs(30);
/// How long a bot that was sent out stays out.
pub const SENT_OUT_FOR: Duration = Duration::from_secs(10 * 60);
/// So long after a bot left it can still be sent out: it may come and go to get around that.
const JUST_LEFT: Duration = Duration::from_secs(60);
/// How many ended places a slow listener may be behind before it misses some.
const ENDED_HELD: usize = 1024;

/// Which bot, by which token, and in which room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    pub bot: UserId,
    pub installation: InstallationId,
    /// With another one it's somebody else who asks, and this place is over.
    pub(crate) token: BotTokenHash,
    pub room: ChannelId,
}

/// A bot's place in a room.
#[derive(Debug, Clone)]
struct Place {
    installation: InstallationId,
    token: BotTokenHash,
    sound: OnlySound,
    /// It was given a pass then, and hasn't been seen in the media server's room since if it's
    /// still some.
    awaited: Option<Instant>,
    /// Since when nobody is in the room.
    alone: Option<Instant>,
}

/// Every place, and who may not have one.
#[derive(Debug, Default)]
pub(super) struct Places {
    held: BTreeMap<(ChannelId, UserId), Place>,
    /// Until when bots that were sent out may not come back.
    barred: HashMap<(ChannelId, UserId), Instant>,
    /// When places ended, for as long as [`JUST_LEFT`].
    left: HashMap<(ChannelId, UserId), Instant>,
}

/// A bot has its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub since: OffsetDateTime,
    /// It just came in.
    pub new: bool,
}

/// Why a bot gets no place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPlace {
    SentOut,
    NobodyThere,
    /// As many bots play there as may.
    RoomFull,
    /// It plays in as many rooms as it may.
    TooManyRooms,
}

/// A place that ended, and not because the bot left.
pub type EndedPlace = (InstallationId, ChannelId, PlaceEnded);

/// What the bots' connections listen to.
#[derive(Debug)]
pub(super) struct ForBots {
    /// Who is in a room, or listens to a bot there, may have changed.
    pub moved: watch::Sender<()>,
    pub ended: broadcast::Sender<EndedPlace>,
}

impl Default for ForBots {
    fn default() -> Self {
        ForBots {
            moved: watch::Sender::new(()),
            ended: broadcast::Sender::new(ENDED_HELD),
        }
    }
}

impl Places {
    pub(super) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// The sound of `bot` in `room`.
    pub(super) fn sound(&self, room: ChannelId, bot: UserId) -> Option<&OnlySound> {
        self.held.get(&(room, bot)).map(|place| &place.sound)
    }

    fn played_lately(&self, key: (ChannelId, UserId)) -> bool {
        let left = self.left.get(&key);
        self.held.contains_key(&key) || left.is_some_and(|at| at.elapsed() < JUST_LEFT)
    }

    /// Every bot's sound, by room.
    pub(super) fn sounds(&self) -> impl Iterator<Item = (ChannelId, UserId, &OnlySound)> {
        let all = self.held.iter();
        all.map(|((room, bot), place)| (*room, *bot, &place.sound))
    }

    /// Note since when each bot is alone in its room.
    pub(super) fn note_who_is_alone(&mut self, seats: &Seats) {
        for ((room, _), place) in &mut self.held {
            match seats.anyone_in(*room) {
                true => place.alone = None,
                false => drop(place.alone.get_or_insert_with(Instant::now)),
            }
        }
    }

    fn take(
        &mut self,
        who: &Speaker,
        playing: Option<ProgramName>,
        anyone: bool,
    ) -> Result<Placed, NoPlace> {
        let now = Instant::now();
        self.barred.retain(|_, until| *until > now);
        let key = (who.room, who.bot);
        if self.barred.contains_key(&key) {
            return Err(NoPlace::SentOut);
        }
        if let Some(place) = self.held.get_mut(&key).filter(|p| p.token == who.token) {
            place.sound.from = playing;
            let since = place.sound.since;
            return Ok(Placed { since, new: false });
        }
        if !anyone {
            return Err(NoPlace::NobodyThere);
        }
        let others = |of: fn(&(ChannelId, UserId), &(ChannelId, UserId)) -> bool| {
            let held = self.held.keys();
            held.filter(|other| **other != key && of(other, &key))
                .count()
        };
        if others(|(room, _), (here, _)| room == here) >= MAX_BOTS_IN_ROOM {
            return Err(NoPlace::RoomFull);
        }
        if others(|(_, bot), (_, me)| bot == me) >= MAX_ROOMS_OF_BOT {
            return Err(NoPlace::TooManyRooms);
        }
        let since = OffsetDateTime::now_utc();
        let place = Place {
            installation: who.installation,
            token: who.token.clone(),
            sound: OnlySound {
                from: playing,
                since,
            },
            awaited: Some(now),
            alone: None,
        };
        self.held.insert(key, place);
        Ok(Placed { since, new: true })
    }
}

impl Hub {
    /// Do `change` to the places under the hub's lock, and tell whoever that concerns if it says
    /// that it did something. `change` returns the places it ended, each with why, unless the
    /// bot knows.
    fn with_places<R>(&self, change: impl FnOnce(&mut Inner, &mut Vec<Ended>) -> (bool, R)) -> R {
        let mut out = Outbox::default();
        let mut ended = Vec::new();
        let done = {
            let mut inner = self.write();
            let (changed, done) = change(&mut inner, &mut ended);
            for over in &ended {
                (out.changed).push((over.bot, over.room, SeatChange::PlaceEnded));
            }
            if changed || !ended.is_empty() {
                inner.hold_audiences(&mut out);
            }
            done
        };
        self.finish_voice(out);
        for Ended {
            installation,
            room,
            why,
            ..
        } in ended
        {
            if let Some(why) = why {
                // Nobody listens while no bot is connected.
                let _ = self.for_bots.ended.send((installation, room, why));
            }
        }
        done
    }

    /// `who` comes in to play `playing`, or plays that now. The caller checked that it may, and
    /// looks again after.
    pub fn take_place(
        &self,
        who: &Speaker,
        playing: Option<ProgramName>,
    ) -> Result<Placed, NoPlace> {
        self.with_places(|inner, _| {
            let anyone = inner.seats.anyone_in(who.room);
            let taken = inner.seats.company.places.take(who, playing, anyone);
            (taken.is_ok(), taken)
        })
    }

    /// `who` gets a pass now, and has [`COME_WITHIN`] to use it. False without its place.
    pub fn await_speaker(&self, who: &Speaker) -> bool {
        let mut inner = self.write();
        let place = (inner.seats.company.places.held).get_mut(&(who.room, who.bot));
        let place = place.filter(|p| p.token == who.token);
        place.is_some_and(|place| {
            place.awaited = Some(Instant::now());
            true
        })
    }

    /// End the places that `over` gives a reason for.
    pub fn end_places(&self, over: impl Fn(&Speaker) -> Option<PlaceEnded>) {
        self.end(|who, _| over(who).map(Some));
    }

    /// `bot` leaves `room` by itself. Fine if it wasn't there.
    pub fn leave_place(&self, bot: UserId, room: ChannelId) {
        self.end(|who, _| (who.bot == bot && who.room == room).then_some(None));
    }

    /// End `bot`'s place in `room`, and give it none there for `barred`. False if it has none and
    /// [had](Self::played_lately) none.
    pub fn send_out(
        &self,
        bot: UserId,
        room: ChannelId,
        why: PlaceEnded,
        barred: Duration,
    ) -> bool {
        self.with_places(|inner, ended| {
            let places = &mut inner.seats.company.places;
            let key = (room, bot);
            if !places.played_lately(key) {
                return (false, false);
            }
            places.left.remove(&key);
            let until = Instant::now() + barred;
            places.barred.insert(key, until);
            let place = places.held.remove(&key);
            ended.extend(place.map(|place| Ended::of(key, &place, Some(why))));
            (false, true)
        })
    }

    /// End the places of bots that nobody was with for `long`.
    pub fn end_places_alone(&self, long: Duration) {
        self.end(|_, place| {
            let alone = place.alone.is_some_and(|since| since.elapsed() >= long);
            alone.then_some(Some(PlaceEnded::Empty))
        });
    }

    /// The media server was asked at `asked` who is in its rooms, and these bots are: end the
    /// places of those that were there before and aren't, or didn't come in time.
    pub(crate) fn speakers_there(&self, there: &HashSet<(UserId, ChannelId)>, asked: Instant) {
        if self.read().seats.company.places.is_empty() {
            return;
        }
        for (bot, room) in there {
            let mut inner = self.write();
            let place = (inner.seats.company.places.held).get_mut(&(*room, *bot));
            // One with a newer pass may have been there by an older.
            if let Some(place) = place.filter(|p| p.awaited.is_none_or(|since| since <= asked)) {
                place.awaited = None;
            }
        }
        self.end(|who, place| {
            let here = there.contains(&(who.bot, who.room));
            let waits = |since: Instant| asked.saturating_duration_since(since) < COME_WITHIN;
            let gone = !here && !place.awaited.is_some_and(waits);
            gone.then_some(Some(PlaceEnded::Gone))
        });
    }

    fn end(&self, over: impl Fn(&Speaker, &Place) -> Option<Option<PlaceEnded>>) {
        if self.read().seats.company.places.is_empty() {
            return;
        }
        self.with_places(|inner, ended| {
            let Places { held, left, .. } = &mut inner.seats.company.places;
            left.retain(|_, at| at.elapsed() < JUST_LEFT);
            held.retain(|key, place| match over(&speaker(*key, place), place) {
                Some(why) => {
                    left.insert(*key, Instant::now());
                    ended.push(Ended::of(*key, place, why));
                    false
                }
                None => true,
            });
            (false, ())
        });
    }

    /// Everyone with a place.
    pub fn speakers(&self) -> Vec<Speaker> {
        let inner = self.read();
        let held = inner.seats.company.places.held.iter();
        held.map(|(key, place)| speaker(*key, place)).collect()
    }

    /// The bots with a place in `room`.
    pub fn speakers_in(&self, room: ChannelId) -> Vec<UserId> {
        let inner = self.read();
        let held = inner.seats.company.places.held.keys();
        held.filter(|(there, _)| *there == room)
            .map(|(_, bot)| *bot)
            .collect()
    }

    pub fn has_place(&self, bot: UserId, room: ChannelId) -> bool {
        let inner = self.read();
        inner.seats.company.places.sound(room, bot).is_some()
    }

    /// `bot` has a place in `room`, or had one in the last minute.
    pub fn played_lately(&self, bot: UserId, room: ChannelId) -> bool {
        (self.read().seats.company.places).played_lately((room, bot))
    }

    /// For each of `rooms`: whether anyone is there, and whether anyone listens to `bot` there.
    pub fn heard_in(&self, bot: UserId, rooms: &[ChannelId]) -> Vec<(bool, bool)> {
        let inner = self.read();
        let look = |room: &ChannelId| {
            let listened = inner.listens_in(*room, bot);
            (inner.seats.anyone_in(*room), listened)
        };
        rooms.iter().map(look).collect()
    }

    /// Which of `people` are in `room`, and whether each listens to `bot` there. Not those who
    /// blocked it.
    pub fn who_is_in(
        &self,
        room: ChannelId,
        bot: UserId,
        people: &[UserId],
    ) -> Vec<(UserId, bool)> {
        let inner = self.read();
        let here = people.iter().copied();
        let here = here.filter(|user| inner.seats.channel_of(*user) == Some(room));
        let here = here.filter(|user| !inner.blocks.hidden(*user, bot));
        here.map(|user| (user, inner.seats.company.listens_to(user, bot)))
            .collect()
    }

    /// Rung whenever [`Self::heard_in`] may say something else.
    pub(crate) fn on_rooms_moved(&self) -> watch::Receiver<()> {
        self.for_bots.moved.subscribe()
    }

    /// Each place that ends from now on, and not because the bot left.
    pub(crate) fn on_places_ended(&self) -> broadcast::Receiver<EndedPlace> {
        self.for_bots.ended.subscribe()
    }
}

fn speaker((room, bot): (ChannelId, UserId), place: &Place) -> Speaker {
    Speaker {
        bot,
        installation: place.installation,
        token: place.token.clone(),
        room,
    }
}

/// A place that ended.
struct Ended {
    bot: UserId,
    room: ChannelId,
    installation: InstallationId,
    /// `None` if the bot left.
    why: Option<PlaceEnded>,
}

impl Ended {
    fn of((room, bot): (ChannelId, UserId), place: &Place, why: Option<PlaceEnded>) -> Ended {
        Ended {
            bot,
            room,
            installation: place.installation,
            why,
        }
    }
}
