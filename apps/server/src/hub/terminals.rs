//! Who shares a terminal in a call, and who watches it (`terminal.v1`, T91). A share
//! lives on its person's seat and ends with it; its watchers live here. Whatever changes
//! under the hub's lock (a seat, a connection, a right, a block) is followed by
//! [`Inner::hold_terminals`] under the same lock, so a share or a watcher that may no
//! longer be is gone before anything else happens, and the sharer's device is told whom
//! to stop sending to in the order it was decided.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, SessionId, TerminalId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::terminal::{FRESH_EVERY_S, MAX_TERMINALS, TerminalShareDto};

use super::voice::{Outbox, Seat, SeatChange};
use super::{Conn, Hub, Inner};

const FRESH_EVERY: Duration = Duration::from_secs(FRESH_EVERY_S);
/// The longest someone waits who keeps asking for fresh screens. Each is a full one, and
/// takes from what everyone else gets of the terminal.
const FRESH_SLOWEST: Duration = Duration::from_secs(16);
/// Whoever asked for none this long begins at [`FRESH_EVERY`] again.
const FRESH_FORGOTTEN: Duration = Duration::from_secs(30);

/// The terminal someone shares, on their seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shared {
    pub(super) share: TerminalShareDto,
    /// The media server said that they may send. Until then nobody sees the share, and
    /// nobody can watch it.
    pub(super) confirmed: bool,
    /// The turn of the last request for it ([`Hub::terminal_turn`]), which decides what
    /// becomes of it.
    asked: u64,
}

/// Every share going on.
pub(super) type Terminals = HashMap<TerminalId, Audience>;

/// Who watches a share.
#[derive(Debug)]
pub(super) struct Audience {
    sharer: UserId,
    channel: ChannelId,
    /// Each with the device they watch from.
    watchers: BTreeMap<UserId, SessionId>,
    /// Those the sharer took off: not again during this share.
    removed: HashSet<UserId>,
    /// The last fresh screen of each, also if they left meanwhile.
    fresh: HashMap<UserId, Fresh>,
}

/// Someone's fresh screen: when it was asked for, and how long until the next may be.
#[derive(Debug, Clone, Copy)]
struct Fresh {
    at: Instant,
    wait: Duration,
}

impl Fresh {
    /// One asked for `now`, after `before`; or how long that has to wait.
    fn after(before: Option<Fresh>, now: Instant) -> Result<Fresh, Duration> {
        let wait = match before {
            None => FRESH_EVERY,
            Some(before) => {
                let since = now.saturating_duration_since(before.at);
                match before.wait.checked_sub(since) {
                    Some(left) if !left.is_zero() => return Err(left),
                    _ if since >= FRESH_FORGOTTEN => FRESH_EVERY,
                    _ => (before.wait * 2).min(FRESH_SLOWEST),
                }
            }
        };
        Ok(Fresh { at: now, wait })
    }
}

/// Why a terminal isn't shared ([`Hub::begin_terminal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalRefused {
    /// The device doesn't hold the seat there, or its person may not share one.
    NotSeated,
    /// It has no connection that speaks `terminal.v1`, so it couldn't be told whom to
    /// send to.
    NotConnected,
    /// The call has [`MAX_TERMINALS`] already.
    Full,
    /// The share to go on with is over ([`Hub::terminal_again`]).
    Over,
}

/// Why someone doesn't watch a terminal ([`Hub::watch_terminal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchRefused {
    /// No such share in the room where the device holds the seat.
    NotThere,
    /// The watching device has no connection that speaks `terminal.v1`.
    NotConnected,
    /// The sharer doesn't show it to them, or they may not watch here.
    NotForYou,
    TooSoon {
        retry_after_s: u64,
    },
}

impl Inner {
    fn speaks_terminals(&self, user: UserId, session: SessionId) -> bool {
        let mut conns = self.conns_of(user, session, |c: &Conn| c.terminals);
        conns.next().is_some()
    }

    /// The seat `user` shares `id` from, if they still may.
    fn sharing_seat(&self, user: UserId, id: TerminalId) -> Option<&Seat> {
        let seat = self.seats.by_user.get(&user)?;
        let shares = seat.terminal.is_some_and(|t| t.share.id == id);
        (shares && self.speaks_terminals(user, seat.session)).then_some(seat)
    }

    /// Whether `user` may watch what `audience` watches, from the device `session`.
    fn may_watch(&self, audience: &Audience, user: UserId, session: SessionId) -> bool {
        let seat = self.seats.by_user.get(&user);
        let seated = seat.is_some_and(|s| {
            s.channel == audience.channel && s.session == session && s.may(|r| r.watch_terminal)
        });
        seated
            && !audience.removed.contains(&user)
            && !self.blocks.hidden(user, audience.sharer)
            && self.speaks_terminals(user, session)
    }

    /// End every share, and take off every watcher, that may no longer be. To be called
    /// after each change of a seat, a connection or a block, under the same lock.
    pub(super) fn hold_terminals(&mut self, out: &mut Outbox) {
        if self.seats.terminals.is_empty() {
            return;
        }
        let mut terminals = std::mem::take(&mut self.seats.terminals);
        terminals.retain(|id, audience| {
            if self.sharing_seat(audience.sharer, *id).is_none() {
                self.terminal_over(audience, *id, out);
                return false;
            }
            let watching = |(u, s): (&UserId, &SessionId)| self.may_watch(audience, *u, *s);
            let gone: Vec<_> = (audience.watchers.iter())
                .filter(|w| !watching(*w))
                .map(|(user, session)| (*user, *session))
                .collect();
            if gone.is_empty() {
                return true;
            }
            for (user, _) in &gone {
                audience.watchers.remove(user);
            }
            self.tell_sharer(*id, audience, &[], out);
            let (user_id, id) = (audience.sharer, *id);
            let unwatched = ServerFrame::TerminalUnwatched { user_id, id };
            for (user, session) in gone {
                out.for_device(self, (user, session), |c| c.terminals, &unwatched);
            }
            true
        });
        self.seats.terminals = terminals;
    }

    /// The share `id` is over: it goes off its seat, if that still has it, and the media
    /// server takes nothing more.
    fn terminal_over(&mut self, audience: &Audience, id: TerminalId, out: &mut Outbox) {
        let (user, channel) = (audience.sharer, audience.channel);
        out.changed.push((user, channel, SeatChange::Terminal));
        let seat = self.seats.by_user.get_mut(&user);
        let Some(seat) = seat.filter(|s| s.terminal.is_some_and(|t| t.share.id == id)) else {
            return;
        };
        let before = seat.state(user);
        seat.terminal = None;
        let now = seat.state(user);
        if now != before {
            out.tell(self, channel, &ServerFrame::VoiceJoined(now));
        }
    }

    /// Queue who watches `id` for the device that shares it.
    fn tell_sharer(&self, id: TerminalId, to: &Audience, fresh: &[UserId], out: &mut Outbox) {
        let Some(seat) = self.sharing_seat(to.sharer, id) else {
            return;
        };
        let frame = ServerFrame::TerminalWatchers {
            id,
            watchers: to.watchers.keys().copied().collect(),
            fresh: fresh.to_vec(),
        };
        out.for_device(self, (to.sharer, seat.session), |c| c.terminals, &frame);
    }

    /// `user` starts over as they join: not watching anything.
    pub(super) fn watch_nothing(&mut self, user: UserId, out: &mut Outbox) {
        let mut terminals = std::mem::take(&mut self.seats.terminals);
        for (id, audience) in &mut terminals {
            if audience.watchers.remove(&user).is_some() {
                self.tell_sharer(*id, audience, &[], out);
            }
        }
        self.seats.terminals = terminals;
    }
}

impl Hub {
    /// Do `change` under the hub's lock, hold every share and watcher to what is so
    /// after it, and send what came of both.
    fn with_terminals<R>(&self, change: impl FnOnce(&mut Inner, &mut Outbox) -> R) -> R {
        let mut out = Outbox::default();
        let done = {
            let mut inner = self.write();
            let done = change(&mut inner, &mut out);
            inner.hold_terminals(&mut out);
            done
        };
        self.finish_voice(out);
        done
    }

    /// A turn for asking to share a terminal, taken as the request comes in: when several
    /// cross, one that failed ends nothing that a later one asked for
    /// ([`Self::terminal_refused`]).
    pub fn terminal_turn(&self) -> u64 {
        self.next_terminal_turn.fetch_add(1, Ordering::Relaxed)
    }

    /// `user`'s device `session` wants to share a terminal in `channel`, from `now`, asked
    /// for in `turn`. Nobody is told yet: the media server has to say that they may send
    /// first ([`Self::terminal_confirmed`]), or it is taken back
    /// ([`Self::terminal_refused`]). One they share already goes on as it was.
    pub fn begin_terminal(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        now: OffsetDateTime,
    ) -> Result<TerminalShareDto, TerminalRefused> {
        self.with_terminals(|inner, _| {
            let shared = |s: &&Seat| s.channel == channel && s.terminal.is_some();
            let going_on = inner.seats.by_user.values().filter(shared).count();
            let listening = inner.speaks_terminals(user, session);
            let seat = inner.seats.by_user.get_mut(&user).filter(|s| {
                s.session == session && s.channel == channel && s.may(|r| r.share_terminal)
            });
            let seat = seat.ok_or(TerminalRefused::NotSeated)?;
            if !listening {
                return Err(TerminalRefused::NotConnected);
            }
            if let Some(shared) = &mut seat.terminal {
                shared.asked = shared.asked.max(turn);
                return Ok(shared.share);
            }
            if going_on >= MAX_TERMINALS {
                return Err(TerminalRefused::Full);
            }
            let share = TerminalShareDto {
                id: TerminalId::new(),
                since: now,
            };
            seat.terminal = Some(Shared {
                share,
                confirmed: false,
                asked: turn,
            });
            let audience = Audience {
                sharer: user,
                channel,
                watchers: BTreeMap::new(),
                removed: HashSet::new(),
                fresh: HashMap::new(),
            };
            inner.seats.terminals.insert(share.id, audience);
            Ok(share)
        })
    }

    /// `user`'s device `session` goes on with its share `id` in `channel`, asked for in
    /// `turn`. The media server has to say once more that they may send, as for
    /// [`Self::begin_terminal`], but nothing begins here.
    pub fn terminal_again(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        turn: u64,
        id: TerminalId,
    ) -> Result<TerminalShareDto, TerminalRefused> {
        self.with_terminals(|inner, _| {
            let seat = inner.seats.by_user.get_mut(&user);
            let seat = seat.filter(|s| s.session == session && s.channel == channel);
            let seat = seat.ok_or(TerminalRefused::NotSeated)?;
            let shared = seat.terminal.as_mut().filter(|t| t.share.id == id);
            let shared = shared.ok_or(TerminalRefused::Over)?;
            shared.asked = shared.asked.max(turn);
            Ok(shared.share)
        })
    }

    /// The media server lets `user` send for their share `id`: others see it now, and its
    /// device hears who watches. False if it ended meanwhile.
    pub fn terminal_confirmed(&self, user: UserId, id: TerminalId) -> bool {
        self.with_terminals(|inner, out| {
            if inner.sharing_seat(user, id).is_none() {
                return false;
            }
            let Some(seat) = inner.seats.by_user.get_mut(&user) else {
                return false;
            };
            let first = seat.terminal.as_mut().is_some_and(|shared| {
                let first = !shared.confirmed;
                shared.confirmed = true;
                first
            });
            if first {
                let (now, channel) = (seat.state(user), seat.channel);
                out.tell(inner, channel, &ServerFrame::VoiceJoined(now));
            }
            if let Some(audience) = inner.seats.terminals.get(&id) {
                inner.tell_sharer(id, audience, &[], out);
            }
            true
        })
    }

    /// What `user`'s device `session` asked for in `turn` was refused: the terminal it
    /// shares is over, unless it asked again since.
    pub fn terminal_refused(&self, user: UserId, session: SessionId, turn: u64) {
        self.with_terminals(|inner, out| {
            let seat = inner.seats.by_user.get(&user);
            let shared = seat.filter(|s| s.session == session);
            let shared = shared.and_then(|s| s.terminal).filter(|t| t.asked <= turn);
            let Some(id) = shared.map(|t| t.share.id) else {
                return;
            };
            if let Some(audience) = inner.seats.terminals.remove(&id) {
                inner.terminal_over(&audience, id, out);
            }
        });
    }

    /// `user`'s share `id` is over, if it still goes on.
    pub fn end_terminal(&self, user: UserId, id: TerminalId) {
        self.with_terminals(|inner, out| {
            let shares = |a: &Audience| a.sharer == user;
            if let Some(audience) = inner.seats.terminals.remove(&id).filter(shares) {
                inner.terminal_over(&audience, id, out);
            }
        });
    }

    /// Who shares a terminal now, and in which room.
    pub fn terminals_shared(&self) -> HashSet<(UserId, ChannelId)> {
        let inner = self.read();
        let shared = inner.seats.terminals.values();
        shared.map(|a| (a.sharer, a.channel)).collect()
    }

    /// The terminal `user`'s device `session` shares.
    pub fn terminal_of(&self, user: UserId, session: SessionId) -> Option<TerminalId> {
        let inner = self.read();
        let seat = inner.seats.by_user.get(&user);
        let shared = seat.filter(|s| s.session == session)?.terminal?;
        Some(shared.share.id)
    }

    /// `user`'s device `session` watches the terminal `sharer` shares in its call, from
    /// `now`, or needs a fresh screen of it.
    pub fn watch_terminal(
        &self,
        user: UserId,
        session: SessionId,
        sharer: UserId,
        now: Instant,
    ) -> Result<(), WatchRefused> {
        self.with_terminals(|inner, out| {
            let here = inner.seats.by_user.get(&user);
            let here = here.filter(|s| s.session == session).map(|s| s.channel);
            let there = inner.seats.by_user.get(&sharer);
            let shared = there.filter(|s| Some(s.channel) == here && user != sharer);
            let shared = shared.and_then(|s| s.terminal).filter(|t| t.confirmed);
            let id = shared.ok_or(WatchRefused::NotThere)?.share.id;
            if !inner.speaks_terminals(user, session) {
                return Err(WatchRefused::NotConnected);
            }
            let audience = inner.seats.terminals.get(&id);
            let audience = audience.ok_or(WatchRefused::NotThere)?;
            if !inner.may_watch(audience, user, session) {
                return Err(WatchRefused::NotForYou);
            }
            let fresh = Fresh::after(audience.fresh.get(&user).copied(), now);
            let fresh = fresh.map_err(|wait| WatchRefused::TooSoon {
                retry_after_s: wait.as_millis().div_ceil(1000).max(1) as u64,
            })?;
            if let Some(audience) = inner.seats.terminals.get_mut(&id) {
                audience.watchers.insert(user, session);
                audience.fresh.insert(user, fresh);
            }
            if let Some(audience) = inner.seats.terminals.get(&id) {
                inner.tell_sharer(id, audience, &[user], out);
            }
            Ok(())
        })
    }

    /// `user`'s device `session` no longer watches what `sharer` shares. Fine if it didn't.
    pub fn unwatch_terminal(&self, user: UserId, session: SessionId, sharer: UserId) {
        self.with_terminals(|inner, out| {
            let mut terminals = std::mem::take(&mut inner.seats.terminals);
            let of_sharer = terminals.iter_mut().filter(|(_, a)| a.sharer == sharer);
            for (id, audience) in of_sharer {
                if audience.watchers.get(&user) == Some(&session) {
                    audience.watchers.remove(&user);
                    inner.tell_sharer(*id, audience, &[], out);
                }
            }
            inner.seats.terminals = terminals;
        });
    }

    /// `user`'s device `session` no longer shows the terminal it shares to `watcher`, for
    /// as long as this share goes on. False if it shares none.
    pub fn remove_watcher(&self, user: UserId, session: SessionId, watcher: UserId) -> bool {
        self.with_terminals(|inner, _| {
            let seat = inner.seats.by_user.get(&user);
            let shared = seat.filter(|s| s.session == session);
            let shared = shared.and_then(|s| s.terminal);
            let audience = shared.and_then(|t| inner.seats.terminals.get_mut(&t.share.id));
            audience.map(|a| a.removed.insert(watcher)).is_some()
        })
    }

    /// `user`'s device `session` just connected: tell it who watches the terminal it
    /// shares, if it does.
    pub fn tell_watchers_again(&self, user: UserId, session: SessionId) {
        self.with_terminals(|inner, out| {
            let seat = inner.seats.by_user.get(&user);
            let shared = seat.filter(|s| s.session == session);
            let Some(shared) = shared.and_then(|s| s.terminal) else {
                return;
            };
            if let Some(audience) = inner.seats.terminals.get(&shared.share.id) {
                inner.tell_sharer(shared.share.id, audience, &[], out);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_keeps_asking_for_fresh_screens_waits_longer_each_time() {
        let start = Instant::now();
        let s = Duration::from_secs;
        let mut last = Fresh::after(None, start).unwrap();
        let mut asked = Vec::new();
        for second in 1..80 {
            match Fresh::after(Some(last), start + s(second)) {
                Ok(fresh) => {
                    asked.push(second);
                    last = fresh;
                }
                Err(left) => assert!(left <= FRESH_SLOWEST),
            }
        }
        assert_eq!(asked, [2, 6, 14, 30, 46, 62, 78]);
        // One that is needed now and then isn't held up by that.
        let later = Fresh::after(Some(last), last.at + s(30)).unwrap();
        assert_eq!(later.wait, FRESH_EVERY);
    }
}
