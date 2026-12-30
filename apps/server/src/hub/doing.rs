//! What people are doing ("Playing Hades II", `doing.v1`,
//! docs/plans/2026-12-30-playing.md), as the hub holds it: in memory, for each device, and
//! nowhere else.
//!
//! Beside it stands who may see it: the person's friends, less anyone with a block between
//! the two. That list is read from the database when a device says something, corrected for
//! friendships that began or ended since, and changed as they do, under the lock that also
//! sends. So whatever ends it (it's over, a block, a friendship's end, Do Not Disturb, a
//! device that's gone) is told to exactly those who could see it, without asking the
//! database, and nobody else ever hears of it.
//!
//! Nothing is held of someone who isn't shown as online or idle.

use std::collections::{HashMap, HashSet};

use yapp_domain::{SessionId, UserId};
use yapp_protocol::doing::{DoingDto, FriendDoing};
use yapp_protocol::gateway::ServerFrame;

use super::{ConnId, Hub, Inner, PublishStats, Watchers, deliver, encode};

/// What everyone does.
#[derive(Default)]
pub(super) struct Doings {
    /// Only those who do something.
    people: HashMap<UserId, Person>,
    /// The connections that named `doing.v1` and were sent what their friends do: from then
    /// on they're told what changes.
    told: HashSet<ConnId>,
    /// Counts up with each new thing said, over all devices.
    said: u64,
}

struct Person {
    /// What each of their devices says, and when in the order of [`Doings::said`]. Never
    /// empty.
    devices: HashMap<SessionId, (u64, DoingDto)>,
    /// Who may see it.
    friends: HashSet<UserId>,
}

impl Person {
    /// What their friends see: what was said last.
    fn shown(&self) -> Option<&DoingDto> {
        (self.devices.values())
            .max_by_key(|(said, _)| *said)
            .map(|(_, doing)| doing)
    }
}

impl Inner {
    /// Tell `to`'s connections that `of` does `doing` now. Those that can't be reached go on
    /// `dead`.
    fn tell_doing<'a>(
        &self,
        of: UserId,
        to: impl IntoIterator<Item = &'a UserId>,
        doing: Option<&DoingDto>,
        dead: &mut Vec<ConnId>,
    ) {
        let now = FriendDoing {
            user_id: of,
            doing: doing.cloned(),
        };
        let Some(text) = encode(&ServerFrame::FriendDoing(now)) else {
            return;
        };
        let conns = (to.into_iter())
            .filter_map(|user| self.by_user.get(user))
            .flatten()
            .filter(|(id, _)| self.doings.told.contains(id));
        dead.extend(deliver(conns, &text).1);
    }

    /// `user` does nothing any more: on `device`, or on any.
    pub(super) fn end_doing(
        &mut self,
        user: UserId,
        device: Option<SessionId>,
        dead: &mut Vec<ConnId>,
    ) {
        let Some(mut person) = self.doings.people.remove(&user) else {
            return;
        };
        let before = person.shown().cloned();
        match device {
            Some(device) => drop(person.devices.remove(&device)),
            None => person.devices.clear(),
        }
        let now = person.shown().cloned();
        if now != before {
            self.tell_doing(user, &person.friends, now.as_ref(), dead);
        }
        if !person.devices.is_empty() {
            self.doings.people.insert(user, person);
        }
    }

    /// `user` may show otherwise now: what they do ends if friends may no longer see it.
    pub(super) fn hold_doing(&mut self, user: UserId, dead: &mut Vec<ConnId>) {
        if !self.status_of(user).shows_doing() {
            self.end_doing(user, None, dead);
        }
    }

    /// `conn` is gone, and with it `session`'s device unless it has another connection.
    pub(super) fn doing_disconnected(
        &mut self,
        conn: ConnId,
        (user, session): (UserId, SessionId),
        dead: &mut Vec<ConnId>,
    ) {
        self.doings.told.remove(&conn);
        if !self.session_connected(user, session) {
            self.end_doing(user, Some(session), dead);
        }
    }

    /// `session` was signed out.
    pub(super) fn doing_signed_out(&mut self, session: SessionId, dead: &mut Vec<ConnId>) {
        let of = (self.doings.people.iter())
            .find(|(_, p)| p.devices.contains_key(&session))
            .map(|(user, _)| *user);
        if let Some(user) = of {
            self.end_doing(user, Some(session), dead);
        }
    }

    /// `a` and `b` may see what the other does (`on`: friends, with no block between them),
    /// or no longer.
    pub(super) fn doing_shown_between(
        &mut self,
        a: UserId,
        b: UserId,
        on: bool,
        dead: &mut Vec<ConnId>,
    ) {
        for (of, to) in [(a, b), (b, a)] {
            let Some(person) = self.doings.people.get_mut(&of) else {
                continue;
            };
            let changed = match on {
                true => person.friends.insert(to),
                false => person.friends.remove(&to),
            };
            if changed {
                let now = person.shown().filter(|_| on).cloned();
                self.tell_doing(of, [&to], now.as_ref(), dead);
            }
        }
    }
}

impl Hub {
    /// `user`'s device `session` says it does `doing`; `friends` are their friends
    /// ([`crate::presence::friends`]). Nothing is kept of a device that isn't connected or
    /// was signed out, or of someone friends don't see as online or idle.
    pub fn set_doing(&self, user: UserId, session: SessionId, doing: DoingDto, friends: &Watchers) {
        let mut dead = Vec::new();
        {
            let mut inner = self.write();
            if !inner.session_connected(user, session)
                || inner.recently_revoked.contains_key(&session)
                || !inner.status_of(user).shows_doing()
            {
                return;
            }
            let friends: HashSet<UserId> = (inner.friends.correct_friends(user, friends).iter())
                .filter(|f| **f != user && !inner.blocks.hidden(user, **f))
                .copied()
                .collect();
            let mut person = inner.doings.people.remove(&user).unwrap_or(Person {
                devices: HashMap::new(),
                friends: HashSet::new(),
            });
            let before = person.shown().cloned();
            // Saying the same again, as after a hiccup, isn't something new.
            let again = (person.devices.get(&session)).is_some_and(|(_, held)| *held == doing);
            if !again {
                inner.doings.said += 1;
                let said = inner.doings.said;
                person.devices.insert(session, (said, doing));
            }
            let now = person.shown().cloned();
            if before.is_some() {
                let former = person.friends.difference(&friends);
                inner.tell_doing(user, former, None, &mut dead);
            }
            let news = friends
                .iter()
                .filter(|f| now != before || !person.friends.contains(f));
            inner.tell_doing(user, news, now.as_ref(), &mut dead);
            person.friends = friends;
            inner.doings.people.insert(user, person);
        }
        self.finish(PublishStats::default(), dead);
    }

    /// `user`'s device `session` does nothing any more.
    pub fn clear_doing(&self, user: UserId, session: SessionId) {
        let mut dead = Vec::new();
        self.write().end_doing(user, Some(session), &mut dead);
        self.finish(PublishStats::default(), dead);
    }

    /// What `viewer`'s friends do, for `conn` as it connects. From here on, what changes is
    /// queued behind it, and nothing was before.
    pub fn doings_for(&self, conn: ConnId, viewer: UserId) -> Vec<FriendDoing> {
        let mut inner = self.write();
        if !inner.conns.contains_key(&conn) {
            return Vec::new();
        }
        inner.doings.told.insert(conn);
        (inner.doings.people.iter())
            .filter(|(of, person)| {
                person.friends.contains(&viewer) && !inner.blocks.hidden(**of, viewer)
            })
            .map(|(of, person)| FriendDoing {
                user_id: *of,
                doing: person.shown().cloned(),
            })
            .collect()
    }

    /// How many people the hub holds something of (tests and diagnostics).
    pub fn doing_count(&self) -> usize {
        self.read().doings.people.len()
    }
}
