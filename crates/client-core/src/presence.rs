//! Presence from the client (M1 slice 7b): the statuses the server shows us, and the one
//! we chose, with status sentences (`profile_extras.v1`). Held in memory only: presence
//! is ephemeral, and stale once disconnected.

use std::collections::HashMap;
use std::sync::Mutex;

use time::OffsetDateTime;
use yapp_domain::{Presence, Status, UserId};
use yapp_protocol::gateway::PresenceEntry;
use yapp_protocol::http::{SetActivityRequest, SetPresenceRequest};
use yapp_protocol::profile::StatusTextDto;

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

    /// Whether others' statuses ([`Self::status_of`]) are known: online, with this
    /// connection's snapshot in. While they aren't, everyone looks offline.
    pub fn presence_known(&self) -> bool {
        self.connection() == ConnectionState::Online && self.shared.presence.known()
    }

    /// Pretend the server just said that these people are shown so, and nobody else, for an
    /// app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_statuses(&self, shown: &[(UserId, Status)]) {
        let entry = |&(user_id, status): &(UserId, Status)| PresenceEntry {
            user_id,
            status,
            status_text: None,
        };
        let statuses = shown.iter().map(entry).collect();
        self.shared.presence.replace(statuses);
    }

    /// Pretend you wrote that you're at `text`.
    #[cfg(feature = "testing")]
    pub fn pretend_my_sentence(&self, text: &str) {
        self.shared.presence.set_my_sentence(Some(StatusTextDto {
            text: text.to_owned(),
            clear_at: None,
        }));
    }

    /// Pretend the server hasn't said yet who is shown as connected.
    #[cfg(feature = "testing")]
    pub fn pretend_presence_unknown(&self) {
        self.shared.presence.forget();
    }

    /// The status you chose (as of the last connection, or your last change).
    pub fn my_presence(&self) -> Presence {
        self.shared.presence.mine()
    }

    /// What others see of you now: your choice, shown as idle while you've left this
    /// device alone (if you chose Online); offline while disconnected.
    pub fn my_status(&self) -> Status {
        self.my_status_when(self.connection() == ConnectionState::Online)
    }

    /// [`Self::my_status`] as it would be connected, or not.
    pub fn my_status_when(&self, connected: bool) -> Status {
        self.shared.presence.my_status(connected)
    }

    /// Whether you've left this device alone a while (the app decides, from input). Held
    /// here and told to the server now if connected, and again after each reconnect.
    pub async fn set_idle(&self, idle: bool) -> Result<(), ClientError> {
        if self.shared.presence.set_idle(idle) {
            self.shared.game_seats.idle_is(idle);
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
        crate::doing::presence_chosen(&self.shared);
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
    /// The snapshot is in: whoever isn't among `others` is offline.
    known: bool,
    others: HashMap<UserId, Status>,
    /// Others' status sentences, for those the server shows as connected.
    sentences: HashMap<UserId, StatusTextDto>,
    mine: Presence,
    /// Your own sentence, as the server last said.
    my_sentence: Option<StatusTextDto>,
    idle: bool,
}

impl Presences {
    /// What `user` is shown as; anyone the server hasn't named is offline.
    pub(crate) fn status(&self, user: UserId) -> Status {
        self.lock().others.get(&user).copied().unwrap_or_default()
    }

    /// Whether the server has said who is shown as connected since we are.
    pub(crate) fn known(&self) -> bool {
        self.lock().known
    }

    pub(crate) fn mine(&self) -> Presence {
        self.lock().mine
    }

    /// `user`'s status sentence, if it still shows at `now`.
    pub(crate) fn sentence(&self, user: UserId, now: OffsetDateTime) -> Option<StatusTextDto> {
        let state = self.lock();
        state
            .sentences
            .get(&user)
            .filter(|s| s.shows_at(now))
            .cloned()
    }

    /// Your own sentence, if it still shows at `now`.
    pub(crate) fn my_sentence(&self, now: OffsetDateTime) -> Option<StatusTextDto> {
        self.lock().my_sentence.clone().filter(|s| s.shows_at(now))
    }

    /// Returns whether it changed.
    pub(crate) fn set_my_sentence(&self, sentence: Option<StatusTextDto>) -> bool {
        std::mem::replace(&mut self.lock().my_sentence, sentence.clone()) != sentence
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
        let mut state = self.lock();
        state.known = true;
        state.others.clear();
        state.sentences.clear();
        for entry in statuses {
            state.record(entry);
        }
    }

    pub(crate) fn update(&self, entry: PresenceEntry) {
        self.lock().record(entry);
    }

    /// Disconnected: we no longer know anyone's status. Returns whether anything changed.
    pub(crate) fn forget(&self) -> bool {
        let mut state = self.lock();
        let had = !state.others.is_empty();
        state.known = false;
        state.others.clear();
        state.sentences.clear();
        had
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl State {
    /// What the server now shows of someone: their status and sentence replace what we
    /// held (an entry without a sentence means they have none).
    fn record(&mut self, entry: PresenceEntry) {
        let user = entry.user_id;
        match entry.status {
            Status::Offline => self.others.remove(&user),
            status => self.others.insert(user, status),
        };
        match entry
            .status_text
            .filter(|_| entry.status != Status::Offline)
        {
            Some(sentence) => self.sentences.insert(user, sentence),
            None => self.sentences.remove(&user),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(user: UserId, status: Status) -> PresenceEntry {
        PresenceEntry {
            user_id: user,
            status,
            status_text: None,
        }
    }

    fn saying(user: UserId, text: &str, clear_at: Option<OffsetDateTime>) -> PresenceEntry {
        PresenceEntry {
            status_text: Some(StatusTextDto {
                text: text.into(),
                clear_at,
            }),
            ..entry(user, Status::Online)
        }
    }

    #[test]
    fn sentences_follow_presence_and_stop_at_their_end() {
        let (a, b) = (UserId::new(), UserId::new());
        let now = OffsetDateTime::now_utc();
        let p = Presences::default();
        let later = now + time::Duration::minutes(5);
        p.replace(vec![
            saying(a, "Lunch", Some(later)),
            saying(b, "Away", None),
        ]);
        assert_eq!(p.sentence(a, now).unwrap().text, "Lunch");
        assert_eq!(p.sentence(a, later), None, "not once it has ended");
        p.update(entry(b, Status::Idle));
        assert_eq!(p.sentence(b, now), None, "an entry without one means none");
        p.update(saying(b, "Back", None));
        p.update(entry(b, Status::Offline));
        assert_eq!(p.sentence(b, now), None, "gone with them");
        assert!(p.forget());
        assert_eq!(p.sentence(a, now), None, "forgotten offline");
    }

    #[test]
    fn your_own_sentence_is_kept_across_disconnecting() {
        let p = Presences::default();
        let now = OffsetDateTime::now_utc();
        let mine = StatusTextDto {
            text: "Heads down".into(),
            clear_at: None,
        };
        assert!(p.set_my_sentence(Some(mine.clone())));
        assert!(!p.set_my_sentence(Some(mine.clone())), "unchanged");
        p.forget();
        assert_eq!(p.my_sentence(now), Some(mine));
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
    fn who_is_offline_is_known_only_once_the_snapshot_is_in() {
        let p = Presences::default();
        assert!(!p.known());
        p.replace(vec![]);
        assert!(p.known(), "nobody is there, and that's known");
        p.forget();
        assert!(!p.known(), "until the next one");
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
