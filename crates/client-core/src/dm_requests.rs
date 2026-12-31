//! DM safety from the client (`dm_requests.v1`, docs/plans/2026-12-20-dm-safety.md):
//! who can message you, and your message requests.
//!
//! A conversation waiting on you isn't one of yours ([`ClientHandle::directs`] never
//! holds it) until you accept it. Your requests are held here, newest first: fetched on
//! connecting and again whenever the server says they changed (`dm_requests.changed`,
//! from a new message, or an answer on any of your devices), each change told as
//! [`ClientEvent::DmRequestsChanged`]. A request's messages can be read to decide
//! ([`ClientHandle::dm_request_messages`]); they aren't cached, and nothing can be sent
//! there until it's accepted.

use std::sync::Mutex;
use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, DmFrom, Known, UserId};
use yapp_protocol::dm_requests::{
    DmRequestDto, DmRequestsResponse, DmSettingsDto, UpdateDmSettingsRequest,
};
use yapp_protocol::http::{MessageDto, UserDto};

use crate::api::Page;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};
use crate::fetching::fetch_until_held;

/// Your message requests as last heard, newest first.
#[derive(Default)]
pub(crate) struct DmRequests {
    list: Mutex<Vec<DmRequestDto>>,
    /// One read of the list at a time, so an older answer never replaces a newer one.
    reading: tokio::sync::Mutex<()>,
}

impl DmRequests {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<DmRequestDto>> {
        self.list.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn list(&self) -> Vec<DmRequestDto> {
        self.lock().clone()
    }

    /// Hold `list`; returns whether it changed.
    fn replace(&self, list: Vec<DmRequestDto>) -> bool {
        let mut held = self.lock();
        let changed = *held != list;
        *held = list;
        changed
    }
}

/// Who asks in `request`: whoever wrote last, if that wasn't you.
pub(crate) fn asks(request: &DmRequestDto, me: Option<UserId>) -> Option<&UserDto> {
    let others = || request.members.iter().filter(|m| Some(m.id) != me);
    let wrote = |m: &&UserDto| m.id == request.latest.author_id;
    others().find(wrote).or_else(|| others().next())
}

impl Shared {
    /// Read your requests from the server and say if they changed.
    pub(crate) async fn refresh_dm_requests(&self) -> Result<()> {
        let _turn = self.dm_requests.reading.lock().await;
        let r: DmRequestsResponse = self.api.get_json("/v1/dms/requests").await?;
        self.dm_requests_now(r.requests);
        Ok(())
    }

    fn dm_requests_now(&self, list: Vec<DmRequestDto>) {
        if self.dm_requests.replace(list) {
            let _ = self.events.send(ClientEvent::DmRequestsChanged);
        }
    }

    /// The server has no requests: hold none.
    pub(crate) fn forget_dm_requests(&self) {
        self.dm_requests_now(Vec::new());
    }
}

/// After `ready`: note whether the server has requests (`has`), and fetch them in the
/// background, or forget them.
pub(crate) fn connected(sh: &std::sync::Arc<Shared>, has: bool) {
    sh.server_dm_requests.store(has, Ordering::Relaxed);
    if !has {
        sh.forget_dm_requests();
        return;
    }
    changed(sh);
}

/// The server said your requests changed: read them again in the background.
pub(crate) fn changed(sh: &std::sync::Arc<Shared>) {
    fetch_until_held(sh, "message requests", |sh| async move {
        sh.refresh_dm_requests().await
    });
}

impl ClientHandle {
    /// Whether the server has message requests and who-can-message-me
    /// (`dm_requests.v1`), as of the last connection: offer them only then; false until
    /// connected once.
    pub fn server_has_dm_requests(&self) -> bool {
        self.shared.server_dm_requests.load(Ordering::Relaxed)
    }

    /// Asked of a server without them, nothing is sent.
    fn need_dm_requests(&self) -> Result<()> {
        match self.server_has_dm_requests() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Your message requests, the newest message first: conversations waiting on you
    /// that have something in them, but none from someone you blocked. Empty on a server
    /// without them.
    pub fn dm_requests(&self) -> Vec<DmRequestDto> {
        let (me, blocked) = (Some(self.shared.user.id), self.shared.blocks.all());
        let mut list = self.shared.dm_requests.list();
        list.retain(|r| asks(r, me).is_none_or(|from| !blocked.contains(&from.id)));
        list
    }

    /// Pretend the server lists these now, and say so if they changed, as
    /// `dm_requests.changed` would.
    #[cfg(feature = "testing")]
    pub fn pretend_dm_requests(&self, list: Vec<DmRequestDto>) {
        self.shared.dm_requests_now(list);
    }

    /// Who can message you, from the server.
    pub async fn dm_from(&self) -> Result<DmFrom> {
        self.need_dm_requests()?;
        let r: DmSettingsDto = self.shared.api.get_json("/v1/account/dm-settings").await?;
        Ok(r.from)
    }

    /// Choose who can message you. Only conversations started from now on follow it.
    pub async fn set_dm_from(&self, from: DmFrom) -> Result<()> {
        self.need_dm_requests()?;
        if !from.is_known() {
            return Err(ClientError::Refused(
                "that choice isn't one this app knows".into(),
            ));
        }
        let body = UpdateDmSettingsRequest { from };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, "/v1/account/dm-settings", &body)
            .await?;
        Ok(())
    }

    /// Accept the request `channel`: it's in [`directs`](Self::directs), with its
    /// history, when this returns, and gone from [`dm_requests`](Self::dm_requests).
    pub async fn accept_dm_request(&self, channel: ChannelId) -> Result<()> {
        self.need_dm_requests()?;
        let path = format!("/v1/dms/{channel}/accept");
        self.shared.api.send(reqwest::Method::POST, &path).await?;
        self.refresh_workspaces().await?;
        // What was written while it waited isn't held yet (other devices catch up on
        // `directory.changed`).
        self.shared.catch_up_new_directs().await?;
        self.shared.refresh_dm_requests().await
    }

    /// Ignore the request `channel`: gone from your requests for good, on every device.
    /// Nobody is told.
    pub async fn ignore_dm_request(&self, channel: ChannelId) -> Result<()> {
        self.need_dm_requests()?;
        let path = format!("/v1/dms/{channel}/ignore");
        self.shared.api.send(reqwest::Method::POST, &path).await?;
        self.shared.refresh_dm_requests().await
    }

    /// The newest messages of the request `channel`, oldest first, to read before
    /// deciding. Fetched each time, never cached. Files in a request don't open until
    /// it's accepted.
    pub async fn dm_request_messages(&self, channel: ChannelId) -> Result<Vec<MessageDto>> {
        self.need_dm_requests()?;
        Ok(self
            .shared
            .api
            .history(channel, Page::Latest)
            .await?
            .messages)
    }
}
