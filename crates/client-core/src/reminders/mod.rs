//! Remind me from the client (`reminders.v1`, beta slice 9). Setting and clearing need
//! a connection: they go straight to the server, which keeps the reminders and brings
//! them due at their time. Your list is held here, fetched on connecting and again
//! whenever the server says it changed (`reminders.changed`, from any of your devices
//! or from a reminder coming due). Each change is a [`ClientEvent::RemindersChanged`]
//! naming the reminders that came due and that this device hasn't told of yet (kept in
//! the cache, so a restart doesn't tell again), and those no longer due anywhere, so
//! the app can take their notifications away. One you clear is gone from the list on the
//! click, and back if the server says no ([`crate::at_once`]). "Pick a time…" is [`form`].

pub mod form;

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::MessageDto;
use yapp_protocol::reminders::{ReminderDto, RemindersResponse, SetReminderRequest};

use crate::api::{Api, ApiError, transport};
use crate::at_once::{AtOnce, Change};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::Result;

/// Your reminders as last heard, due ones first.
#[derive(Default)]
pub(crate) struct Reminders {
    held: Mutex<Held>,
    /// One read of the list at a time, so an older answer never replaces a newer one.
    reading: tokio::sync::Mutex<()>,
    /// Those you're clearing.
    clearing: AtOnce<MessageId, ()>,
}

#[derive(Default)]
struct Held {
    list: Vec<ReminderDto>,
    /// How many changes were made here (set or cleared from this device): a read of
    /// the server's list that began before one may not have it, so it's read again.
    changes: u64,
}

impl Reminders {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// As the server last said, with those you're clearing.
    pub(crate) fn list(&self) -> Vec<ReminderDto> {
        self.lock().list.clone()
    }

    /// How many changes were made here so far: note it before reading the list.
    fn changes(&self) -> u64 {
        self.lock().changes
    }

    /// A change made here, held at once (the server's word follows as
    /// `reminders.changed`); answers the messages no longer due.
    fn change(&self, change: impl FnOnce(&mut Vec<ReminderDto>)) -> Vec<MessageId> {
        let mut held = self.lock();
        held.changes += 1;
        let before = held.list.clone();
        change(&mut held.list);
        held.list.sort_by_key(order);
        no_longer_due(&before, &held.list)
    }

    /// Hold `list`, the server's, read after `changes` changes here: answers the
    /// messages no longer due, or `None` (and holds what it had) if a change was made
    /// here since the read began, which it may not have: read again.
    fn replace(&self, changes: u64, list: Vec<ReminderDto>) -> Option<Vec<MessageId>> {
        let mut held = self.lock();
        if held.changes != changes {
            return None;
        }
        let cleared = no_longer_due(&held.list, &list);
        held.list = list;
        Some(cleared)
    }
}

/// How long a told coming-due is remembered once its reminder is gone from the list:
/// gone that long, it was cleared (or moved), not just missing from one read.
const NOTICES_KEPT: time::Duration = time::Duration::days(30);

/// Which coming-due a reminder is: its message and its time. Set again after it came
/// due, it's a new one, told of again.
pub(crate) type DueKey = (MessageId, i64);

fn due_key(r: &ReminderDto) -> Option<DueKey> {
    r.due_since?;
    let ms = r.remind_at.unix_timestamp_nanos() / 1_000_000;
    Some((r.message.id, i64::try_from(ms).unwrap_or_default()))
}

/// The messages whose reminder was due in `before` and isn't in `after`.
fn no_longer_due(before: &[ReminderDto], after: &[ReminderDto]) -> Vec<MessageId> {
    let due_now: HashSet<MessageId> = (after.iter())
        .filter(|r| r.due_since.is_some())
        .map(|r| r.message.id)
        .collect();
    (before.iter())
        .filter(|r| r.due_since.is_some() && !due_now.contains(&r.message.id))
        .map(|r| r.message.id)
        .collect()
}

impl Shared {
    fn say_reminders_changed(&self, cleared: Vec<MessageId>) {
        let _ = self.events.send(ClientEvent::RemindersChanged {
            newly_due: Vec::new(),
            cleared,
        });
    }

    /// A change made here, held and told.
    fn change_reminders(&self, change: impl FnOnce(&mut Vec<ReminderDto>)) {
        self.say_reminders_changed(self.reminders.change(change));
    }

    /// Read the list from the server and say what changed.
    pub(crate) async fn refresh_reminders(&self) -> Result<()> {
        let _turn = self.reminders.reading.lock().await;
        let (list, cleared) = loop {
            let changes = self.reminders.changes();
            let list = self.api.reminders().await?;
            if let Some(cleared) = self.reminders.replace(changes, list.clone()) {
                break (list, cleared);
            }
        };
        let due: Vec<DueKey> = list.iter().filter_map(due_key).collect();
        let forget_before = OffsetDateTime::now_utc() - NOTICES_KEPT;
        let forget_before_ms = forget_before.unix_timestamp_nanos() / 1_000_000;
        let forget_before_ms = i64::try_from(forget_before_ms).unwrap_or_default();
        let fresh = (self.cache)
            .claim_reminder_notices(due, forget_before_ms)
            .await?;
        let newly_due = (list.iter())
            .filter(|r| due_key(r).is_some_and(|k| fresh.contains(&k)))
            .cloned()
            .collect();
        let _ = self
            .events
            .send(ClientEvent::RemindersChanged { newly_due, cleared });
        Ok(())
    }

    /// `m` as it is now: a reminder on it shows its new words, and one on a deleted
    /// message is gone, as on the server, which says neither.
    pub(crate) fn reminded_message_changed(&self, m: &MessageDto) {
        let older = |r: &ReminderDto| r.message.id == m.id && r.message.rev < m.rev;
        if !self.reminders.lock().list.iter().any(older) {
            return;
        }
        let cleared = self.reminders.change(|list| {
            list.retain(|r| !(m.deleted && older(r)));
            for r in list.iter_mut().filter(|r| older(r)) {
                r.message = m.clone();
            }
        });
        let _ = (self.events).send(ClientEvent::RemindersChanged {
            newly_due: Vec::new(),
            cleared,
        });
    }

    /// The server has no reminders (or this one forgot them): hold none.
    pub(crate) fn forget_reminders(&self) {
        let before = std::mem::take(&mut self.reminders.lock().list);
        if !before.is_empty() {
            let cleared = no_longer_due(&before, &[]);
            let _ = (self.events).send(ClientEvent::RemindersChanged {
                newly_due: Vec::new(),
                cleared,
            });
        }
    }
}

impl ClientHandle {
    /// Whether the server keeps reminders (`reminders.v1`), as of the last connection:
    /// offer Remind me only then.
    pub fn server_has_reminders(&self) -> bool {
        self.shared.server_reminders.load(Ordering::Relaxed)
    }

    /// Your reminders, due ones first (the latest first), then waiting ones (the
    /// soonest first).
    pub fn reminders(&self) -> Vec<ReminderDto> {
        // Looked at first, as in [`crate::at_once::Over`]: one that's over in between is held.
        let clearing = self.shared.reminders.clearing.now();
        let mut list = self.shared.reminders.list();
        list.retain(|r| !clearing.contains(&(r.message.id, ())));
        list
    }

    /// Your reminder on `message`, if you have one.
    pub fn reminder_on(&self, message: MessageId) -> Option<ReminderDto> {
        if self.shared.reminders.clearing.shown(&message).is_some() {
            return None;
        }
        (self.shared.reminders.lock().list.iter())
            .find(|r| r.message.id == message)
            .cloned()
    }

    /// Pretend these are the reminders the server told of, until it tells again.
    #[cfg(feature = "testing")]
    pub fn pretend_reminders(&self, list: Vec<ReminderDto>) {
        self.shared.server_reminders.store(true, Ordering::Relaxed);
        self.shared.reminders.lock().list = list;
    }

    /// Remind you of `message` (in `channel`) at `at`, moving the reminder there is.
    /// `only_if_no_reply`, for your own messages: only if nobody else has written after
    /// it by then.
    pub async fn remind_me(
        &self,
        channel: ChannelId,
        message: MessageId,
        at: OffsetDateTime,
        only_if_no_reply: bool,
    ) -> Result<ReminderDto> {
        let req = SetReminderRequest {
            remind_at: at,
            only_if_no_reply,
        };
        // After the clearing you asked for before it, or that would take this one along.
        let change = self.change_reminder(message, None);
        let ask = async {
            let set = self.shared.api.set_reminder(channel, message, &req).await?;
            self.shared.change_reminders(|list| {
                list.retain(|r| r.message.id != message);
                list.push(set.clone());
            });
            Ok(set)
        };
        change.settle_each(ask).await
    }

    /// A change of yours to the reminder on `message`, gone meanwhile if it `shows` so.
    fn change_reminder(
        &self,
        message: MessageId,
        shows: Option<()>,
    ) -> Change<MessageId, (), impl Fn() + Send + use<>> {
        let look = self.shared.clone();
        (self.shared.reminders.clearing).change(message, shows, move || {
            look.say_reminders_changed(Vec::new());
        })
    }

    /// Clear your reminder on `message` (in `channel`): done, or not wanted. On every
    /// device. While connected it's gone here from this call on, before what it returns is
    /// awaited, and back if the server refuses.
    pub fn clear_reminder(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let change = self.change_reminder(message, self.shows_at_once().then_some(()));
        let sh = self.shared.clone();
        async move {
            let ask = async {
                sh.api.clear_reminder(channel, message).await?;
                sh.change_reminders(|list| list.retain(|r| r.message.id != message));
                Ok(())
            };
            change.settle(ask).await
        }
    }
}

/// The list's order: due ones first, the latest first; then waiting ones, the soonest
/// first.
fn order(r: &ReminderDto) -> (bool, i128, MessageId) {
    match r.due_since {
        Some(since) => (false, -since.unix_timestamp_nanos(), r.message.id),
        None => (true, r.remind_at.unix_timestamp_nanos(), r.message.id),
    }
}

impl Api {
    async fn reminders(&self) -> Result<Vec<ReminderDto>, ApiError> {
        let r: RemindersResponse = self.get_json("/v1/reminders").await?;
        Ok(r.reminders)
    }

    async fn set_reminder(
        &self,
        channel: ChannelId,
        message: MessageId,
        req: &SetReminderRequest,
    ) -> Result<ReminderDto, ApiError> {
        let path = format!("/v1/channels/{channel}/messages/{message}/reminder");
        let resp = self.send_json(reqwest::Method::PUT, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    async fn clear_reminder(&self, channel: ChannelId, message: MessageId) -> Result<(), ApiError> {
        let path = format!("/v1/channels/{channel}/messages/{message}/reminder");
        self.send(reqwest::Method::DELETE, &path).await
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::{ClientMessageId, UserId};
    use yapp_protocol::http::UserDto;

    use super::*;

    fn reminder() -> ReminderDto {
        ReminderDto {
            message: MessageDto {
                forum_post: None,
                forwarded: None,
                id: MessageId::new(),
                channel_id: ChannelId::new(),
                seq: None,
                author: UserDto {
                    id: UserId::new(),
                    username: "bob".into(),
                    display_name: "Bob".into(),
                    avatar: None,
                    bot: false,
                },
                client_message_id: ClientMessageId::new(),
                body: "the plan".into(),
                created_at: OffsetDateTime::UNIX_EPOCH,
                edited_at: None,
                deleted: false,
                rev: 0,
                attachments: Vec::new(),
                reply_to: None,
                reactions: None,
                gif: None,
                call: None,
                thread_root: None,
                thread_seq: None,
                thread: None,
                components: Vec::new(),
                poll: None,
                event: None,
                play: None,
                ask: None,
                silent: false,
                link_cards: None,
            },
            remind_at: OffsetDateTime::UNIX_EPOCH,
            only_if_no_reply: false,
            due_since: None,
        }
    }

    #[test]
    fn a_read_from_before_a_change_here_doesnt_undo_it() {
        let r = Reminders::default();
        let set = reminder();
        // A read begins; meanwhile a reminder is set here; the read's answer, without
        // it, comes back: it's read again, and the reminder is kept.
        let read_began = r.changes();
        r.change(|list| list.push(set.clone()));
        assert_eq!(r.replace(read_began, Vec::new()), None);
        assert_eq!(r.list(), std::slice::from_ref(&set));
        // A read that began after it is the server's word.
        let read_began = r.changes();
        assert_eq!(r.replace(read_began, Vec::new()), Some(Vec::new()));
        assert!(r.list().is_empty());
    }
}
