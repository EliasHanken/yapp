//! Remind me from the client (`reminders.v1`, beta slice 9). Setting and clearing need
//! a connection: they go straight to the server, which keeps the reminders and brings
//! them due at their time. Your list is held here, fetched on connecting and again
//! whenever the server says it changed (`reminders.changed`, from any of your devices
//! or from a reminder coming due). Each change is a [`ClientEvent::RemindersChanged`]
//! naming the reminders that came due and that this device hasn't told of yet (kept in
//! the cache, so a restart doesn't tell again), and those no longer due anywhere, so
//! the app can take their notifications away. "Pick a time…" is [`form`].

pub mod form;

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::reminders::{ReminderDto, RemindersResponse, SetReminderRequest};

use crate::api::{Api, ApiError, transport};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::Result;

/// Your reminders as last heard, due ones first.
#[derive(Default)]
pub(crate) struct Reminders {
    held: Mutex<Vec<ReminderDto>>,
    /// One read of the list at a time, so an older answer never replaces a newer one.
    reading: tokio::sync::Mutex<()>,
}

impl Reminders {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<ReminderDto>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }
}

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
    /// Read the list from the server and say what changed.
    pub(crate) async fn refresh_reminders(&self) -> Result<()> {
        let _turn = self.reminders.reading.lock().await;
        let list = self.api.reminders().await?;
        let due: Vec<DueKey> = list.iter().filter_map(due_key).collect();
        let fresh = self.cache.claim_reminder_notices(due).await?;
        let newly_due = (list.iter())
            .filter(|r| due_key(r).is_some_and(|k| fresh.contains(&k)))
            .cloned()
            .collect();
        let cleared = {
            let mut held = self.reminders.lock();
            let cleared = no_longer_due(&held, &list);
            *held = list;
            cleared
        };
        let _ = self
            .events
            .send(ClientEvent::RemindersChanged { newly_due, cleared });
        Ok(())
    }

    /// The server has no reminders (or this one forgot them): hold none.
    pub(crate) fn forget_reminders(&self) {
        let before = std::mem::take(&mut *self.reminders.lock());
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
        self.shared.reminders.lock().clone()
    }

    /// Your reminder on `message`, if you have one.
    pub fn reminder_on(&self, message: MessageId) -> Option<ReminderDto> {
        (self.shared.reminders.lock().iter())
            .find(|r| r.message.id == message)
            .cloned()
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
        let set = self.shared.api.set_reminder(channel, message, &req).await?;
        let cleared = self.reminders_with(|list| {
            list.retain(|r| r.message.id != message);
            list.push(set.clone());
        });
        let _ = (self.shared.events).send(ClientEvent::RemindersChanged {
            newly_due: Vec::new(),
            cleared,
        });
        Ok(set)
    }

    /// Clear your reminder on `message` (in `channel`): done, or not wanted. On every
    /// device.
    pub async fn clear_reminder(&self, channel: ChannelId, message: MessageId) -> Result<()> {
        self.shared.api.clear_reminder(channel, message).await?;
        let cleared = self.reminders_with(|list| list.retain(|r| r.message.id != message));
        let _ = (self.shared.events).send(ClientEvent::RemindersChanged {
            newly_due: Vec::new(),
            cleared,
        });
        Ok(())
    }

    /// Change the held list at once (the server's word follows as `reminders.changed`);
    /// answers the messages no longer due.
    fn reminders_with(&self, change: impl FnOnce(&mut Vec<ReminderDto>)) -> Vec<MessageId> {
        let mut held = self.shared.reminders.lock();
        let before = held.clone();
        change(&mut held);
        held.sort_by_key(order);
        no_longer_due(&before, &held)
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
