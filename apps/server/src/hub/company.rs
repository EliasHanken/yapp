//! Who is with whom in a call (`voice.company.v1`, `voice.listen.v1`, T136): who watches a
//! shared screen, who shares only sound and who listens. It lives here, in memory, and ends
//! with the seats. Whatever changes under the hub's lock (a seat, a share, a connection, a
//! right, a block) is followed by [`Inner::hold_audiences`] under the same lock, so nobody is
//! listed for what is over, and the devices in the call hear of it in the order it was
//! decided. Those outside the call hear nothing.

use std::collections::{BTreeMap, HashMap};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ProgramName, SessionId, UserId};
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto, WatchedShareDto};
use yapp_protocol::gateway::ServerFrame;

use super::voice::{Outbox, Seat};
use super::{Hub, Inner};

/// The sound of one program that someone shares, without a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlySound {
    pub from: Option<ProgramName>,
    pub since: OffsetDateTime,
}

/// Who is with whom, in every call.
#[derive(Debug, Default)]
pub(super) struct Company {
    /// Who watches whose screen share (sharer, watcher), and since when that has been on: the
    /// next one is another.
    watching: BTreeMap<(UserId, UserId), OffsetDateTime>,
    /// Who shares only sound, and in which room.
    sounds: BTreeMap<UserId, (ChannelId, OnlySound)>,
    /// Whose sound each one listens to, and since when that has been on.
    listening: BTreeMap<UserId, (UserId, OffsetDateTime)>,
    /// What each call was last told, where that was anything.
    told: HashMap<ChannelId, VoiceCompanyDto>,
}

impl Company {
    /// `user` sits down, or moves: they watch nothing, listen to nothing, and share the sound
    /// they come with, if any.
    pub(super) fn sits_down(&mut self, user: UserId, channel: ChannelId, with: Option<OnlySound>) {
        self.watching.retain(|(_, watcher), _| *watcher != user);
        self.listening.remove(&user);
        self.sounds.remove(&user);
        if let Some(sound) = with {
            self.sounds.insert(user, (channel, sound));
        }
    }

    fn is_empty(&self) -> bool {
        self.watching.is_empty() && self.sounds.is_empty()
    }
}

/// Why someone isn't listed as watching or listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanyRefused {
    /// The device holds no seat, or there's no such share or sound in its room.
    NotThere,
    /// There's a block between the two.
    Blocked,
}

impl Inner {
    /// Take off whoever no longer watches or listens, end each sound that may no longer be,
    /// and tell the calls where that, or anything else about it, changed. To be called after
    /// each change of a seat, a share, a connection or a block, under the same lock.
    pub(super) fn hold_audiences(&mut self, out: &mut Outbox) {
        let mut company = std::mem::take(&mut self.seats.company);
        if !company.is_empty() {
            self.keep_what_is_so(&mut company);
        }
        let told = std::mem::take(&mut company.told);
        for channel in self.seats.channels() {
            let now = self.company_in(&company, channel);
            let none = VoiceCompanyDto::none(channel);
            if now != *told.get(&channel).unwrap_or(&none) {
                let frame = ServerFrame::VoiceCompany(now.clone());
                for device in self.seats.devices_in(channel) {
                    out.for_device(self, device, |c| c.company, &frame);
                }
            }
            if now != none {
                company.told.insert(channel, now);
            }
        }
        self.seats.company = company;
    }

    fn keep_what_is_so(&self, company: &mut Company) {
        let seat = |user: UserId| self.seats.by_user.get(&user);
        let together = |a: UserId, b: UserId| {
            a != b && seat(a).is_some_and(|a| seat(b).is_some_and(|b| a.channel == b.channel))
        };
        company.watching.retain(|(sharer, watcher), since| {
            let share = seat(*sharer).and_then(Seat::shares_screen_since);
            share == Some(*since) && together(*sharer, *watcher)
        });
        company.sounds.retain(|user, (channel, _)| {
            // Someone muted for everyone may still share: it's silent until that's over.
            seat(*user).is_some_and(|s| s.channel == *channel && s.may(|r| r.share_screen))
        });
        let sounds = &company.sounds;
        company.listening.retain(|listener, (whose, since)| {
            let sound = sounds.get(whose).map(|(_, sound)| sound.since);
            sound == Some(*since)
                && together(*whose, *listener)
                && !self.blocks.hidden(*listener, *whose)
        });
    }

    /// All there is to say about the call in `channel`.
    fn company_in(&self, company: &Company, channel: ChannelId) -> VoiceCompanyDto {
        let here = |user: &UserId| self.seats.channel_of(*user) == Some(channel);
        let mut now = VoiceCompanyDto::none(channel);
        for (sharer, watcher) in company.watching.keys().filter(|(sharer, _)| here(sharer)) {
            match now.shares.last_mut().filter(|s| s.user_id == *sharer) {
                Some(share) => share.watchers.push(*watcher),
                None => now.shares.push(WatchedShareDto {
                    user_id: *sharer,
                    watchers: vec![*watcher],
                }),
            }
        }
        for (user, (_, sound)) in company.sounds.iter().filter(|(user, _)| here(user)) {
            let to_them = company.listening.iter().filter(|(_, (of, _))| of == user);
            now.sounds.push(OnlySoundDto {
                user_id: *user,
                from: sound.from.as_ref().map(|name| name.as_str().to_owned()),
                since: sound.since,
                listeners: to_them.map(|(listener, _)| *listener).collect(),
            });
        }
        let devices = self.seats.devices_in(channel);
        let silent = devices.into_iter().filter(|(user, session)| {
            // Someone whose connection breaks for a moment isn't it.
            let mut conns = self.conns_of(*user, *session, |_| true).peekable();
            conns.peek().is_some() && !conns.any(|(_, c)| c.company)
        });
        now.silent = silent.map(|(user, _)| user).collect();
        now.silent.sort();
        now
    }

    /// Queue who is with whom in the call `user`'s device `session` is in, for that device:
    /// it came in, or is back, and holds nothing or something old.
    pub(super) fn tell_company(&self, user: UserId, session: SessionId, out: &mut Outbox) {
        let Some((channel, _)) = self.seats.holder(user).filter(|(_, s)| *s == session) else {
            return;
        };
        let frame = ServerFrame::VoiceCompany(self.company_in(&self.seats.company, channel));
        out.for_device(self, (user, session), |c| c.company, &frame);
    }
}

impl Hub {
    /// Do `change` to who is with whom, for the seat that `user`'s device `session` holds and
    /// under the hub's lock, and tell the call. `None` if it holds none.
    fn with_company<R>(
        &self,
        user: UserId,
        session: SessionId,
        change: impl FnOnce(&mut Inner, Seat) -> R,
    ) -> Option<R> {
        let mut out = Outbox::default();
        let done = {
            let mut inner = self.write();
            let seat = inner.seats.by_user.get(&user).copied();
            let seat = seat.filter(|s| s.session == session)?;
            let done = change(&mut inner, seat);
            inner.hold_audiences(&mut out);
            done
        };
        self.finish_voice(out);
        Some(done)
    }

    /// `user`'s device `session` watches the screen `sharer` shares in its call.
    pub fn watch_share(
        &self,
        user: UserId,
        session: SessionId,
        sharer: UserId,
    ) -> Result<(), CompanyRefused> {
        let watched = self.with_company(user, session, |inner, seat| {
            let theirs = inner.seats.by_user.get(&sharer);
            let theirs = theirs.filter(|s| s.channel == seat.channel && user != sharer);
            let since = theirs.and_then(Seat::shares_screen_since);
            let since = since.ok_or(CompanyRefused::NotThere)?;
            inner.seats.company.watching.insert((sharer, user), since);
            Ok(())
        });
        watched.unwrap_or(Err(CompanyRefused::NotThere))
    }

    /// It no longer does. Fine if it didn't.
    pub fn unwatch_share(&self, user: UserId, session: SessionId, sharer: UserId) {
        self.with_company(user, session, |inner, _| {
            inner.seats.company.watching.remove(&(sharer, user));
        });
    }

    /// `user`'s device `session` shares the sound of the program `from` in `channel`, from
    /// `now`; or of another one than before, and the time it began stays. False unless it
    /// holds their seat there and they may share and speak.
    pub fn start_sound(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        from: Option<ProgramName>,
        now: OffsetDateTime,
    ) -> bool {
        let started = self.with_company(user, session, |inner, seat| {
            if seat.channel != channel || !seat.may(|r| r.share_screen && r.speak) {
                return false;
            }
            let sounds = &mut inner.seats.company.sounds;
            let since = sounds.get(&user).map_or(now, |(_, sound)| sound.since);
            sounds.insert(user, (channel, OnlySound { from, since }));
            true
        });
        started.unwrap_or(false)
    }

    /// It no longer does. Fine if it didn't.
    pub fn stop_sound(&self, user: UserId, session: SessionId) {
        self.with_company(user, session, |inner, _| {
            inner.seats.company.sounds.remove(&user);
        });
    }

    /// `user`'s device `session` listens to the sound `sharer` shares in its call, and to
    /// nobody else's.
    pub fn listen(
        &self,
        user: UserId,
        session: SessionId,
        sharer: UserId,
    ) -> Result<(), CompanyRefused> {
        let listens = self.with_company(user, session, |inner, seat| {
            let sound = inner.seats.company.sounds.get(&sharer);
            let sound = sound.filter(|(channel, _)| *channel == seat.channel && user != sharer);
            let since = sound.map(|(_, sound)| sound.since);
            let since = since.ok_or(CompanyRefused::NotThere)?;
            if inner.blocks.hidden(user, sharer) {
                return Err(CompanyRefused::Blocked);
            }
            let listening = &mut inner.seats.company.listening;
            listening.insert(user, (sharer, since));
            Ok(())
        });
        listens.unwrap_or(Err(CompanyRefused::NotThere))
    }

    /// It listens to nobody any more. Fine if it didn't.
    pub fn stop_listening(&self, user: UserId, session: SessionId) {
        self.with_company(user, session, |inner, _| {
            inner.seats.company.listening.remove(&user);
        });
    }

    /// `user`'s device `session` just connected: tell it who is with whom in its call.
    pub fn tell_company_again(&self, user: UserId, session: SessionId) {
        let mut out = Outbox::default();
        self.read().tell_company(user, session, &mut out);
        self.finish_voice(out);
    }

    /// Who is with whom in the call in `channel`.
    pub fn voice_company(&self, channel: ChannelId) -> VoiceCompanyDto {
        let inner = self.read();
        inner.company_in(&inner.seats.company, channel)
    }
}
