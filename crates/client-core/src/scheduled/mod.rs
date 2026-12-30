//! Sending later from the client (#165). Scheduling, changing and cancelling need a
//! connection: they go straight to the server, which keeps the messages and sends them
//! at their time. Your list is held here, fetched on connecting and replaced whenever
//! the server says it changed (`scheduled.changed`, from any of your devices). Each
//! change is a [`ClientEvent::ScheduledChanged`], carrying the ones that have just
//! failed, so the app can say so once. An answer that was still on its way when the list
//! changed is older than it, and changes nothing. When to send, in the person's own time, is
//! [`when`]; the "Pick a time…" form is [`form`].

pub mod form;
pub mod when;

use std::sync::Mutex;

use time::OffsetDateTime;
use yapp_domain::{ChannelId, ClientMessageId, ScheduledMessageId};
use yapp_protocol::scheduled::{
    EditScheduledRequest, ScheduleMessageRequest, ScheduledListResponse, ScheduledMessageDto,
};

use crate::api::{Api, ApiError, transport};
use crate::client::{ClientEvent, ClientHandle, SendOptions};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// Your scheduled messages as last heard.
#[derive(Default)]
pub(crate) struct Scheduled {
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// Soonest first.
    list: Vec<ScheduledMessageDto>,
    /// How often `list` changed: an answer asked for before the last time is older than it.
    changes: u64,
}

impl Scheduled {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn changes(&self) -> u64 {
        self.lock().changes
    }
}

/// The messages in `after` that have failed and hadn't in `before`.
pub fn newly_failed(
    before: &[ScheduledMessageDto],
    after: &[ScheduledMessageDto],
) -> Vec<ScheduledMessageDto> {
    let failed_before =
        |m: &ScheduledMessageDto| before.iter().any(|b| b.id == m.id && b.failed.is_some());
    after
        .iter()
        .filter(|m| m.failed.is_some() && !failed_before(m))
        .cloned()
        .collect()
}

impl Shared {
    /// Hold the server's list and say what changed.
    pub(crate) fn scheduled_now(&self, list: Vec<ScheduledMessageDto>) {
        self.change_scheduled(None, |held| *held = list);
    }

    /// Fetch the list again (on connecting: changes made meanwhile weren't heard).
    pub(crate) async fn refresh_scheduled(&self) -> Result<()> {
        loop {
            let began = self.scheduled.changes();
            let list = self.api.scheduled().await?;
            if self.change_scheduled(Some(began), |held| *held = list) {
                return Ok(());
            }
        }
    }

    /// Change the held list and say so. Not if it changed since `began`, where that's given
    /// (see [`Held::changes`]): then false.
    fn change_scheduled(
        &self,
        began: Option<u64>,
        change: impl FnOnce(&mut Vec<ScheduledMessageDto>),
    ) -> bool {
        let newly_failed = {
            let mut held = self.scheduled.lock();
            if began.is_some_and(|began| began != held.changes) {
                return false;
            }
            let before = held.list.clone();
            change(&mut held.list);
            held.changes += 1;
            newly_failed(&before, &held.list)
        };
        let _ = self
            .events
            .send(ClientEvent::ScheduledChanged { newly_failed });
        true
    }

    /// The server's answer to a request made at `began`: `message`, as it was then. It's held
    /// at once, unless the list changed meanwhile. The server tells of a change before it
    /// answers, so mostly it's in that list; if it isn't, only the server knows whether it's
    /// still to come there or already gone.
    async fn scheduled_answer(&self, began: u64, message: &ScheduledMessageDto) {
        let held = self.change_scheduled(Some(began), |list| {
            list.retain(|m| m.id != message.id);
            list.push(message.clone());
            list.sort_by_key(|m| m.send_at);
        });
        if held || self.scheduled.lock().list.contains(message) {
            return;
        }
        if let Err(e) = self.refresh_scheduled().await {
            tracing::debug!(error = %e, "fetching scheduled messages after a change failed");
        }
    }
}

impl ClientHandle {
    /// Your scheduled messages, soonest first, failed ones included until removed.
    pub fn scheduled(&self) -> Vec<ScheduledMessageDto> {
        self.shared.scheduled.lock().list.clone()
    }

    /// Pretend these are waiting, as `scheduled.changed` would say.
    #[cfg(feature = "testing")]
    pub fn pretend_scheduled(&self, list: Vec<ScheduledMessageDto>) {
        self.shared.scheduled_now(list);
    }

    /// Schedule `text` to be sent in `channel` at `send_at`, with `options` (a reply,
    /// in a thread, silently). Text only: files and GIFs are sent at once.
    pub async fn schedule_message(
        &self,
        channel: ChannelId,
        text: &str,
        send_at: OffsetDateTime,
        options: SendOptions,
    ) -> Result<ScheduledMessageDto> {
        let body = yapp_domain::MessageBody::parse(text)
            .map_err(|e| ClientError::InvalidMessage(e.to_string()))?;
        let req = ScheduleMessageRequest {
            client_message_id: ClientMessageId::new(),
            body: body.into_string(),
            reply_to: options.reply_to,
            thread_root: options.thread_root,
            silent: options.silent,
            send_at,
        };
        let began = self.shared.scheduled.changes();
        let scheduled = self.shared.api.schedule(channel, &req).await?;
        self.shared.scheduled_answer(began, &scheduled).await;
        Ok(scheduled)
    }

    /// Change your scheduled message `id` while it waits.
    pub async fn edit_scheduled(
        &self,
        id: ScheduledMessageId,
        edit: EditScheduledRequest,
    ) -> Result<ScheduledMessageDto> {
        let began = self.shared.scheduled.changes();
        let edited = self.shared.api.edit_scheduled(id, &edit).await?;
        self.shared.scheduled_answer(began, &edited).await;
        Ok(edited)
    }

    /// Remove your scheduled message `id`: it won't be sent. Refused once it was.
    pub async fn cancel_scheduled(&self, id: ScheduledMessageId) -> Result<()> {
        self.shared.api.cancel_scheduled(id).await?;
        // Once gone it's gone, whatever else changed.
        (self.shared).change_scheduled(None, |list| list.retain(|m| m.id != id));
        Ok(())
    }
}

impl Api {
    pub(crate) async fn scheduled(&self) -> Result<Vec<ScheduledMessageDto>, ApiError> {
        let r: ScheduledListResponse = self.get_json("/v1/scheduled").await?;
        Ok(r.messages)
    }

    async fn schedule(
        &self,
        channel: ChannelId,
        req: &ScheduleMessageRequest,
    ) -> Result<ScheduledMessageDto, ApiError> {
        let path = format!("/v1/channels/{channel}/scheduled");
        let resp = self.send_json(reqwest::Method::POST, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    async fn edit_scheduled(
        &self,
        id: ScheduledMessageId,
        req: &EditScheduledRequest,
    ) -> Result<ScheduledMessageDto, ApiError> {
        let path = format!("/v1/scheduled/{id}");
        let resp = self.send_json(reqwest::Method::PATCH, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    async fn cancel_scheduled(&self, id: ScheduledMessageId) -> Result<(), ApiError> {
        let path = format!("/v1/scheduled/{id}");
        self.send_json(reqwest::Method::DELETE, &path, &serde_json::json!({}))
            .await
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(n: u128, failed: Option<&str>) -> ScheduledMessageDto {
        ScheduledMessageDto {
            id: ScheduledMessageId::from_uuid(uuid::Uuid::from_u128(n)),
            channel_id: ChannelId::from_uuid(uuid::Uuid::from_u128(99)),
            client_message_id: ClientMessageId::from_uuid(uuid::Uuid::from_u128(n + 100)),
            body: "hi".into(),
            reply_to: None,
            thread_root: None,
            silent: false,
            send_at: OffsetDateTime::UNIX_EPOCH,
            failed: failed.map(Into::into),
        }
    }

    #[test]
    fn only_a_failure_not_seen_before_is_new() {
        let before = [waiting(1, None), waiting(2, Some("gone"))];
        let after = [
            waiting(1, Some("gone")),
            waiting(2, Some("gone")),
            waiting(3, Some("x")),
        ];
        let ids: Vec<_> = newly_failed(&before, &after).iter().map(|m| m.id).collect();
        assert_eq!(ids, [after[0].id, after[2].id]);
        assert!(newly_failed(&after, &after).is_empty());
        assert!(newly_failed(&after, &[]).is_empty());
    }
}
