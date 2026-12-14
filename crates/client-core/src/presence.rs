//! Presence from the client (M1 slice 7b): the statuses the server shows us, and the one
//! we chose. Held in memory only: presence is ephemeral, and stale once disconnected.

use std::collections::HashMap;
use std::sync::Mutex;

use yapp_domain::{Presence, Status, UserId};
use yapp_protocol::gateway::PresenceEntry;
use yapp_protocol::http::{SetActivityRequest, SetPresenceRequest};

use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::error::ClientError;

impl ClientHandle {
    /// How `user` is shown right now; offline when unknown or while we're disconnected.
    /// You are shown as others see you ([`my_status`](Self::my_status)).
    pub fn status_of(&self, user: UserId) -> Status {
        if user == self.shared.user.id {
            return self.my_status();
        }
        self.shared.presence.status(user)
    }

    /// The status you chose (as of the last connection, or your last change).
    pub fn my_presence(&self) -> Presence {
        self.shared.presence.mine()
    }

    /// What others see of you now: your choice, shown as idle while you've left this
    /// device alone (if you chose Online); offline while disconnected.
    pub fn my_status(&self) -> Status {
        let online = self.connection() == ConnectionState::Online;
        self.shared.presence.my_status(online)
    }

    /// Whether you've left this device alone a while (the app decides, from input). Held
    /// here and told to the server now if connected, and again after each reconnect.
    pub async fn set_idle(&self, idle: bool) -> Result<(), ClientError> {
        if self.shared.presence.set_idle(idle) {
            let _ = self.shared.events.send(ClientEvent::PresenceChanged);
        }
        if self.connection() != ConnectionState::Online {
            return Ok(());
        }
        self.shared
            .api
            .set_activity(&SetActivityRequest { idle })
            .await?;
        Ok(())
    }

    /// Choose the status others see. Needs a connection.
    pub async fn set_presence(&self, presence: Presence) -> Result<(), ClientError> {
        self.shared
            .api
            .set_presence(&SetPresenceRequest { presence })
            .await?;
        self.shared.presence.set_mine(presence);
        let _ = self.shared.events.send(ClientEvent::PresenceChanged);
        Ok(())
    }
}

/// Others' statuses as last told by the server, and our own choice.
#[derive(Default)]
pub(crate) struct Presences {
    inner: Mutex<State>,
}

#[derive(Default)]
struct State {
    others: HashMap<UserId, Status>,
    mine: Presence,
    idle: bool,
}

impl Presences {
    /// What `user` is shown as; anyone the server hasn't named is offline.
    pub(crate) fn status(&self, user: UserId) -> Status {
        self.lock().others.get(&user).copied().unwrap_or_default()
    }

    pub(crate) fn mine(&self) -> Presence {
        self.lock().mine
    }

    pub(crate) fn set_mine(&self, presence: Presence) {
        self.lock().mine = presence;
    }

    pub(crate) fn idle(&self) -> bool {
        self.lock().idle
    }

    /// Returns whether it changed.
    pub(crate) fn set_idle(&self, idle: bool) -> bool {
        std::mem::replace(&mut self.lock().idle, idle) != idle
    }

    pub(crate) fn my_status(&self, connected: bool) -> Status {
        let state = self.lock();
        match state.mine.shown(connected) {
            Status::Online if state.idle => Status::Idle,
            shown => shown,
        }
    }

    /// A fresh snapshot replaces everything we knew.
    pub(crate) fn replace(&self, statuses: Vec<PresenceEntry>) {
        self.lock().others = statuses
            .into_iter()
            .map(|e| (e.user_id, e.status))
            .collect();
    }

    pub(crate) fn update(&self, entry: PresenceEntry) {
        let mut state = self.lock();
        match entry.status {
            Status::Offline => state.others.remove(&entry.user_id),
            status => state.others.insert(entry.user_id, status),
        };
    }

    /// Disconnected: we no longer know anyone's status. Returns whether anything changed.
    pub(crate) fn forget(&self) -> bool {
        let mut state = self.lock();
        let had = !state.others.is_empty();
        state.others.clear();
        had
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(user: UserId, status: Status) -> PresenceEntry {
        PresenceEntry {
            user_id: user,
            status,
        }
    }

    #[test]
    fn statuses_follow_the_snapshot_then_updates() {
        let (a, b) = (UserId::new(), UserId::new());
        let p = Presences::default();
        assert_eq!(p.status(a), Status::Offline, "unknown until told");
        p.replace(vec![entry(a, Status::Online), entry(b, Status::Idle)]);
        assert_eq!((p.status(a), p.status(b)), (Status::Online, Status::Idle));
        p.update(entry(a, Status::DoNotDisturb));
        p.update(entry(b, Status::Offline));
        assert_eq!(
            (p.status(a), p.status(b)),
            (Status::DoNotDisturb, Status::Offline)
        );
        p.replace(vec![]);
        assert_eq!(
            p.status(a),
            Status::Offline,
            "a snapshot replaces what we knew"
        );
    }

    #[test]
    fn disconnecting_forgets_others_but_keeps_your_choice() {
        let a = UserId::new();
        let p = Presences::default();
        p.set_mine(Presence::Invisible);
        p.replace(vec![entry(a, Status::Online)]);
        assert!(p.forget());
        assert!(!p.forget(), "nothing left to forget");
        assert_eq!(p.status(a), Status::Offline);
        assert_eq!(p.mine(), Presence::Invisible);
    }
}
