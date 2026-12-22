//! Sending later from the client (#165). Scheduling, changing and cancelling need a
//! connection: they go straight to the server, which keeps the messages and sends them
//! at their time. Your list is held here, fetched on connecting and replaced whenever
//! the server says it changed (`scheduled.changed`, from any of your devices). Each
//! change is a [`ClientEvent::ScheduledChanged`], carrying the ones that have just
//! failed, so the app can say so once. When to send, in the person's own time, is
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

/// Your scheduled messages as last heard, soonest first.
#[derive(Default)]
pub(crate) struct Scheduled {
    held: Mutex<Vec<ScheduledMessageDto>>,
}

impl Scheduled {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<ScheduledMessageDto>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Hold `now`; answers the ones that failed since the list held before.
    pub(crate) fn replace(&self, now: Vec<ScheduledMessageDto>) -> Vec<ScheduledMessageDto> {
        let mut held = self.lock();
        let failed = newly_failed(&held, &now);
        *held = now;
        failed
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
        let newly_failed = self.scheduled.replace(list);
        let _ = self
            .events
            .send(ClientEvent::ScheduledChanged { newly_failed });
    }

    /// Fetch the list again (on connecting: changes made meanwhile weren't heard).
    pub(crate) async fn refresh_scheduled(&self) -> Result<()> {
        let list = self.api.scheduled().await?;
        self.scheduled_now(list);
        Ok(())
    }
}

impl ClientHandle {
    /// Your scheduled messages, soonest first, failed ones included until removed.
    pub fn scheduled(&self) -> Vec<ScheduledMessageDto> {
        self.shared.scheduled.lock().clone()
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
        let scheduled = self.shared.api.schedule(channel, &req).await?;
        self.held_with(|list| {
            list.retain(|m| m.id != scheduled.id);
            list.push(scheduled.clone());
            list.sort_by_key(|m| m.send_at);
        });
        Ok(scheduled)
    }

    /// Change your scheduled message `id` while it waits.
    pub async fn edit_scheduled(
        &self,
        id: ScheduledMessageId,
        edit: EditScheduledRequest,
    ) -> Result<ScheduledMessageDto> {
        let edited = self.shared.api.edit_scheduled(id, &edit).await?;
        self.held_with(|list| {
            if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                *m = edited.clone();
            }
            list.sort_by_key(|m| m.send_at);
        });
        Ok(edited)
    }

    /// Remove your scheduled message `id`: it won't be sent. Refused once it was.
    pub async fn cancel_scheduled(&self, id: ScheduledMessageId) -> Result<()> {
        self.shared.api.cancel_scheduled(id).await?;
        self.held_with(|list| list.retain(|m| m.id != id));
        Ok(())
    }

    /// Change the held list at once (the server's word follows as `scheduled.changed`).
    fn held_with(&self, change: impl FnOnce(&mut Vec<ScheduledMessageDto>)) {
        let mut list = self.scheduled();
        change(&mut list);
        self.shared.scheduled_now(list);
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
