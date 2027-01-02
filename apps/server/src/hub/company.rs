//! Who is with whom in a call (`voice.company.v1`, `voice.listen.v1`, T136): who watches a
//! shared screen, who shares only sound and who listens. It lives here, in memory, and ends
//! with the seats. Whatever changes under the hub's lock (a seat, a share, a connection, a
//! right, a block) is followed by [`Inner::hold_audiences`] under the same lock, so nobody is
//! listed for what is over, and the devices in the call hear of it in the order it was
//! decided. Those outside the call hear nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ProgramName, SessionId, UserId};
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto, WatchedShareDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::share::ShareSlot;

use super::places::Places;
use super::voice::{Outbox, Seat};
use super::{Hub, Inner};

/// The sound of one program that someone shares, without a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlySound {
    pub from: Option<ProgramName>,
    pub since: OffsetDateTime,
}

/// A screen share that someone watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Watched {
    /// Since when it has been on: the next one is another.
    since: OffsetDateTime,
    /// How many lines of it they can use, where that's more than 1080.
    up_to: Option<u32>,
}

/// Who is with whom, in every call.
#[derive(Debug, Default)]
pub(super) struct Company {
    /// Who watches whose screen share (sharer, which of theirs, watcher), and how. While a
    /// watcher's connection is lost they stay, whatever the sharer does meanwhile
    /// ([`Inner::away`]).
    watching: BTreeMap<(UserId, ShareSlot, UserId), Watched>,
    /// Who shares only sound, and in which room.
    sounds: BTreeMap<UserId, (ChannelId, OnlySound)>,
    /// The bots that play in a room, which have no seat there.
    pub(super) places: Places,
    /// Whose sound each one listens to, and since when that has been on.
    listening: BTreeMap<UserId, (UserId, OffsetDateTime)>,
    /// Those in a call whose app doesn't say what it watches, as of its last connection:
    /// while that is lost it may receive a picture all the same.
    silent: BTreeSet<UserId>,
    /// The order of what each one asked for since they sat down.
    turns: HashMap<UserId, Turns>,
    /// What each call was last told, where that was anything.
    told: HashMap<ChannelId, VoiceCompanyDto>,
}

/// One call: the devices in it, and what they are to be told.
struct Call {
    devices: Vec<(UserId, SessionId)>,
    now: VoiceCompanyDto,
}

impl Call {
    fn none(channel: ChannelId) -> Call {
        Call {
            devices: Vec::new(),
            now: VoiceCompanyDto::none(channel),
        }
    }
}

/// Whether `user` shares something in `call` that somebody can use more than 1080 lines of.
fn can_send_more(call: &VoiceCompanyDto, user: UserId) -> bool {
    let mut shares = call.shares.iter().chain(&call.second_shares);
    shares.any(|share| share.user_id == user && share.up_to.is_some())
}

/// What of `call` is for `user`, or for everybody who shares no screen: how many lines can be
/// used is said only to the one whose share it is. With a single watcher it's theirs, and the
/// others could tell from it how large that person's window is, and when it's hidden.
fn told_to(call: &VoiceCompanyDto, user: Option<UserId>) -> VoiceCompanyDto {
    let mut call = call.clone();
    for share in call.shares.iter_mut().chain(&mut call.second_shares) {
        share.up_to = share.up_to.filter(|_| Some(share.user_id) == user);
    }
    call
}

/// What one person asks for, each in an order of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Asked {
    /// To watch this one's screen, the first or the second, or to stop.
    Watching(UserId, ShareSlot),
    Sound,
    Listening,
}

/// The turns ([`Hub::request_turn`]) of the last requests that had their way. One from before changes
/// nothing any more: it was overtaken.
#[derive(Debug)]
struct Turns {
    /// Nothing from before they sat down counts.
    seated: u64,
    last: HashMap<Asked, u64>,
}

impl Company {
    /// `user` asks for `what` in `turn`, and has their way unless something they asked for
    /// later stands.
    fn takes_turn(&mut self, user: UserId, what: Asked, turn: u64) -> bool {
        let Some(turns) = self.turns.get_mut(&user) else {
            return false;
        };
        let last = turns.last.entry(what).or_insert(turns.seated);
        let on_time = turn >= *last;
        *last = turn.max(*last);
        on_time
    }

    /// `user` sits down in `turn`, or moves: they watch nothing, listen to nothing, and share the sound
    /// they come with, if any.
    pub(super) fn sits_down(
        &mut self,
        user: UserId,
        channel: ChannelId,
        turn: u64,
        with: Option<OnlySound>,
    ) {
        let last = HashMap::new();
        self.turns.insert(user, Turns { seated: turn, last });
        self.watching.retain(|(_, _, watcher), _| *watcher != user);
        self.listening.remove(&user);
        self.sounds.remove(&user);
        if let Some(sound) = with {
            self.sounds.insert(user, (channel, sound));
        }
    }

    /// `listener` listens to `whose` sound.
    pub(super) fn listens_to(&self, listener: UserId, whose: UserId) -> bool {
        let to = self.listening.get(&listener);
        to.is_some_and(|(to, _)| *to == whose)
    }

    fn is_empty(&self) -> bool {
        self.watching.is_empty()
            && self.sounds.is_empty()
            && self.listening.is_empty()
            && self.places.is_empty()
    }
}

/// The sound that `whose`, a person or a bot, shares in `channel`.
fn sound_in<'a>(
    sounds: &'a BTreeMap<UserId, (ChannelId, OnlySound)>,
    places: &'a Places,
    channel: ChannelId,
    whose: UserId,
) -> Option<&'a OnlySound> {
    let persons = sounds.get(&whose).filter(|(at, _)| *at == channel);
    let persons = persons.map(|(_, sound)| sound);
    persons.or_else(|| places.sound(channel, whose))
}

/// Why someone isn't listed as sharing, watching or listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanyRefused {
    /// The device holds no seat, or there's no such share or sound in its room.
    NotThere,
    /// There's a block between the two.
    Blocked,
    /// Something asked for later stands.
    Overtaken,
}

impl Inner {
    /// Take off whoever no longer watches or listens, end each sound that may no longer be,
    /// and tell the calls where that, or anything else about it, changed. To be called after
    /// each change of a seat, a share, a connection or a block, under the same lock.
    pub(super) fn hold_audiences(&mut self, out: &mut Outbox) {
        let mut company = std::mem::take(&mut self.seats.company);
        let seats = &self.seats.by_user;
        company.turns.retain(|user, _| seats.contains_key(user));
        self.note_who_is_silent(&mut company);
        company.places.note_who_is_alone(&self.seats);
        out.rooms_moved = true;
        if !company.is_empty() {
            self.keep_what_is_so(&mut company);
        }
        let calls = self.company_of(&company, None);
        let told = std::mem::take(&mut company.told);
        for (channel, call) in calls {
            let none = VoiceCompanyDto::none(channel);
            let before = told.get(&channel).unwrap_or(&none);
            if call.now != *before {
                // Nothing at all where nothing changed for them: that it did is news too.
                let news = |user| {
                    let now = told_to(&call.now, user);
                    (now != told_to(before, user)).then_some(ServerFrame::VoiceCompany(now))
                };
                let to_others = news(None);
                for device in call.devices {
                    let user = device.0;
                    let theirs = [before, &call.now].iter().any(|c| can_send_more(c, user));
                    let own = theirs.then(|| news(Some(user)));
                    if let Some(frame) = own.as_ref().unwrap_or(&to_others) {
                        out.for_device(self, device, |c| c.company, frame);
                    }
                }
            }
            if call.now != none {
                company.told.insert(channel, call.now);
            }
        }
        self.seats.company = company;
    }

    /// Whose app doesn't say what it watches. One without a connection stays as it was.
    fn note_who_is_silent(&self, company: &mut Company) {
        let seats = &self.seats.by_user;
        company.silent.retain(|user| seats.contains_key(user));
        for (user, seat) in seats {
            let mut conns = self.conns_of(*user, seat.session, |_| true).peekable();
            if conns.peek().is_none() {
                continue;
            }
            match conns.any(|(_, conn)| conn.company) {
                true => company.silent.remove(user),
                false => company.silent.insert(*user),
            };
        }
    }

    /// `user`'s seat is held for them while its device has no connection, or only one that
    /// hasn't been sent yet who shares. Its app can't know that a share ended, and goes on
    /// receiving what that person shares, be it the next one: so they do watch that, until
    /// they're back and know, or their seat ends.
    fn away(&self, user: UserId) -> bool {
        let seat = self.seats.by_user.get(&user);
        seat.is_some_and(|s| {
            let mut conns = self.conns_of(user, s.session, |_| true);
            !conns.any(|(id, _)| self.conns.get(id).is_some_and(|conn| conn.knows_voice))
        })
    }

    fn keep_what_is_so(&self, company: &mut Company) {
        let seat = |user: UserId| self.seats.by_user.get(&user);
        let together = |a: UserId, b: UserId| {
            a != b && seat(a).is_some_and(|a| seat(b).is_some_and(|b| a.channel == b.channel))
        };
        company.watching.retain(|(sharer, slot, watcher), watched| {
            if self.away(*watcher) {
                return true;
            }
            let share = seat(*sharer).and_then(|s| s.shares_screen_since(*slot));
            share == Some(watched.since) && together(*sharer, *watcher)
        });
        company.sounds.retain(|user, (channel, _)| {
            seat(*user).is_some_and(|s| s.channel == *channel && s.may(|r| r.keeps_only_sound()))
        });
        let (sounds, places) = (&company.sounds, &company.places);
        company.listening.retain(|listener, (whose, since)| {
            let here = seat(*listener).map(|s| s.channel);
            let sound = here.and_then(|here| sound_in(sounds, places, here, *whose));
            sound.is_some_and(|sound| sound.since == *since)
                && listener != whose
                && !self.blocks.hidden(*listener, *whose)
        });
    }

    /// Every call, or `only` the one in that room: who is in it and all there is to say about
    /// it. In one go over the seats, however many calls there are: it's asked at every change.
    fn company_of(&self, company: &Company, only: Option<ChannelId>) -> HashMap<ChannelId, Call> {
        let mut calls: HashMap<ChannelId, Call> = HashMap::new();
        for (user, seat) in &self.seats.by_user {
            let channel = seat.channel;
            if only.is_some_and(|only| only != channel) {
                continue;
            }
            let call = calls.entry(channel).or_insert_with(|| Call::none(channel));
            call.devices.push((*user, seat.session));
        }
        let of = |user: &UserId| self.seats.channel_of(*user);
        for user in &company.silent {
            if let Some(call) = of(user).and_then(|channel| calls.get_mut(&channel)) {
                call.now.silent.push(*user);
            }
        }
        for ((sharer, slot, watcher), watched) in &company.watching {
            // Someone who is away may be kept for a share that is over, or in another room.
            let theirs = self.seats.by_user.get(sharer);
            let on = theirs.is_some_and(|s| s.shares_screen_since(*slot).is_some());
            if !on || of(sharer) != of(watcher) {
                continue;
            }
            let Some(call) = of(sharer).and_then(|channel| calls.get_mut(&channel)) else {
                continue;
            };
            let shares = match slot {
                ShareSlot::First => &mut call.now.shares,
                ShareSlot::Second => &mut call.now.second_shares,
            };
            match shares.last_mut().filter(|s| s.user_id == *sharer) {
                Some(share) => {
                    share.watchers.push(*watcher);
                    share.up_to = share.up_to.max(watched.up_to);
                }
                None => shares.push(WatchedShareDto {
                    user_id: *sharer,
                    watchers: vec![*watcher],
                    up_to: watched.up_to,
                }),
            }
        }
        let mut listeners: HashMap<(ChannelId, UserId), Vec<UserId>> = HashMap::new();
        for (listener, (whose, _)) in &company.listening {
            // A bot may play in several rooms.
            if let Some(channel) = of(listener) {
                let theirs = listeners.entry((channel, *whose)).or_default();
                theirs.push(*listener);
            }
        }
        let people = company.sounds.iter();
        let people = people.filter_map(|(user, (_, sound))| Some((of(user)?, *user, sound, false)));
        let bots = company.places.sounds();
        let bots = bots.map(|(channel, bot, sound)| (channel, bot, sound, true));
        for (channel, user, sound, bot) in people.chain(bots) {
            let Some(call) = calls.get_mut(&channel) else {
                continue;
            };
            call.now.sounds.push(OnlySoundDto {
                user_id: user,
                from: sound.from.as_ref().map(|name| name.as_str().to_owned()),
                since: sound.since,
                listeners: listeners.remove(&(channel, user)).unwrap_or_default(),
                bot,
            });
        }
        calls
    }

    /// Whether anyone in `room` listens to `whose` sound there.
    pub(super) fn listens_in(&self, room: ChannelId, whose: UserId) -> bool {
        let listening = self.seats.company.listening.iter();
        let mut theirs = listening.filter(|(_, (to, _))| *to == whose);
        theirs.any(|(listener, _)| self.seats.channel_of(*listener) == Some(room))
    }

    /// All there is to say about the call in `channel`.
    fn company_in(&self, channel: ChannelId) -> VoiceCompanyDto {
        let call = self
            .company_of(&self.seats.company, Some(channel))
            .remove(&channel);
        call.map_or_else(|| VoiceCompanyDto::none(channel), |call| call.now)
    }

    /// Queue who is with whom in the call `user`'s device `session` is in, for that device:
    /// it came in, or is back, and holds nothing or something old.
    pub(super) fn tell_company(&self, user: UserId, session: SessionId, out: &mut Outbox) {
        let Some((channel, _)) = self.seats.holder(user).filter(|(_, s)| *s == session) else {
            return;
        };
        let now = told_to(&self.company_in(channel), Some(user));
        let frame = ServerFrame::VoiceCompany(now);
        out.for_device(self, (user, session), |c| c.company, &frame);
    }
}

impl Hub {
    /// Do `change` to who is with whom, for the seat that `user`'s device `session` holds in
    /// `channel` and under the hub's lock, and tell the call if it says that it did something:
    /// one that didn't costs no look at the others. Not there if it holds none, or was moved
    /// since it asked.
    fn with_company(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        change: impl FnOnce(&mut Inner, Seat) -> Result<bool, CompanyRefused>,
    ) -> Result<(), CompanyRefused> {
        let mut out = Outbox::default();
        {
            let mut inner = self.write();
            let seat = inner.seats.by_user.get(&user).copied();
            let seat = seat.filter(|s| s.session == session && s.channel == channel);
            if change(&mut inner, seat.ok_or(CompanyRefused::NotThere)?)? {
                inner.hold_audiences(&mut out);
            }
        }
        self.finish_voice(out);
        Ok(())
    }

    /// `user`'s device `session` watches the screen `sharer` shares in a slot in the call in
    /// `channel`, and can use `up_to` so many lines of it, as it asked in `turn`.
    pub fn watch_share(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        (sharer, slot): (UserId, ShareSlot),
        up_to: Option<u32>,
    ) -> Result<(), CompanyRefused> {
        self.with_company(user, session, channel, |inner, seat| {
            let theirs = inner.seats.by_user.get(&sharer);
            let theirs = theirs.filter(|s| s.channel == seat.channel && user != sharer);
            let since = theirs.and_then(|s| s.shares_screen_since(slot));
            let since = since.ok_or(CompanyRefused::NotThere)?;
            let company = &mut inner.seats.company;
            if !company.takes_turn(user, Asked::Watching(sharer, slot), turn) {
                return Err(CompanyRefused::Overtaken);
            }
            let watched = Watched {
                since,
                up_to: up_to.filter(|lines| *lines > 1080),
            };
            Ok(company.watching.insert((sharer, slot, user), watched) != Some(watched))
        })
    }

    /// It no longer does in `channel`, as it said in `turn`. Fine if it didn't.
    pub fn unwatch_share(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        (sharer, slot): (UserId, ShareSlot),
    ) {
        // Refused, there's no seat and so nothing to stop.
        let _ = self.with_company(user, session, channel, |inner, seat| {
            // Kept in mind only for those there, so it can't grow by made-up ids.
            let there = inner.seats.channel_of(sharer) == Some(seat.channel);
            let company = &mut inner.seats.company;
            Ok(there
                && company.takes_turn(user, Asked::Watching(sharer, slot), turn)
                && company.watching.remove(&(sharer, slot, user)).is_some())
        });
    }

    /// `user`'s device `session` shares the sound of the program `from` in `channel`, from
    /// `now`, as it asked in `turn`; or of another one than before, and the time it began
    /// stays. Not there unless it holds their seat there and they may share and speak.
    pub fn start_sound(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        from: Option<ProgramName>,
        now: OffsetDateTime,
    ) -> Result<(), CompanyRefused> {
        self.with_company(user, session, channel, |inner, seat| {
            if !seat.may(|r| r.share_screen && r.speak) {
                return Err(CompanyRefused::NotThere);
            }
            let company = &mut inner.seats.company;
            if !company.takes_turn(user, Asked::Sound, turn) {
                return Err(CompanyRefused::Overtaken);
            }
            let sounds = &mut company.sounds;
            let since = sounds.get(&user).map_or(now, |(_, sound)| sound.since);
            sounds.insert(user, (channel, OnlySound { from, since }));
            Ok(true)
        })
    }

    /// It no longer does in `channel`, as it said in `turn`. Fine if it didn't.
    pub fn stop_sound(&self, user: UserId, session: SessionId, channel: ChannelId, turn: u64) {
        let _ = self.with_company(user, session, channel, |inner, _| {
            let company = &mut inner.seats.company;
            Ok(company.takes_turn(user, Asked::Sound, turn)
                && company.sounds.remove(&user).is_some())
        });
    }

    /// `user`'s device `session` listens to the sound `sharer` shares in the call in
    /// `channel`, and to nobody else's, as it asked in `turn`.
    pub fn listen(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        sharer: UserId,
    ) -> Result<(), CompanyRefused> {
        self.with_company(user, session, channel, |inner, seat| {
            let company = &inner.seats.company;
            let sound = sound_in(&company.sounds, &company.places, seat.channel, sharer);
            let since = sound.filter(|_| user != sharer).map(|sound| sound.since);
            let since = since.ok_or(CompanyRefused::NotThere)?;
            if inner.blocks.hidden(user, sharer) {
                return Err(CompanyRefused::Blocked);
            }
            let company = &mut inner.seats.company;
            if !company.takes_turn(user, Asked::Listening, turn) {
                return Err(CompanyRefused::Overtaken);
            }
            let to = (sharer, since);
            Ok(company.listening.insert(user, to) != Some(to))
        })
    }

    /// It listens to nobody in `channel` any more, as it said in `turn`. Fine if it didn't.
    pub fn stop_listening(&self, user: UserId, session: SessionId, channel: ChannelId, turn: u64) {
        let _ = self.with_company(user, session, channel, |inner, _| {
            let company = &mut inner.seats.company;
            Ok(company.takes_turn(user, Asked::Listening, turn)
                && company.listening.remove(&user).is_some())
        });
    }

    /// `user`'s device `session` just connected: tell it who is with whom in its call.
    pub fn tell_company_again(&self, user: UserId, session: SessionId) {
        let mut out = Outbox::default();
        self.read().tell_company(user, session, &mut out);
        self.finish_voice(out);
    }

    /// Who is with whom in the call in `channel`, and all that's known of it: not for an answer
    /// to anybody, see [`told_to`].
    pub fn voice_company(&self, channel: ChannelId) -> VoiceCompanyDto {
        self.read().company_in(channel)
    }
}
