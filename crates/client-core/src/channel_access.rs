//! Who can see and use a channel, per role (`channel.access.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md, slice 7): what's limited where you are,
//! so the app says it before you try, and for those who manage channels, changing it. The
//! server decides who may do what: this only shows it.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use reqwest::Method;
use yapp_domain::{ChannelId, ChannelUse, RoleId, WorkspaceId};
use yapp_protocol::channel_access::{
    ChannelAccessDto, ChannelAccessResponse, SetChannelAccessRequest,
};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::version::CHANNEL_ACCESS;

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// What roles have to do with your channels, as the server last said.
#[derive(Default)]
pub(crate) struct Access(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// Whether the server has it.
    server: bool,
    /// Only those where it's something.
    channels: HashMap<ChannelId, (WorkspaceId, ChannelAccessDto)>,
}

impl Access {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Connected to a server with `features`.
    pub(crate) fn connected(&self, features: &[String]) {
        self.lock().server = features.iter().any(|f| f == CHANNEL_ACCESS);
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let channels = dir.workspaces.iter().flat_map(|w| &w.channels);
        let some = channels.filter(|c| !c.access.is_open());
        self.lock().channels = some
            .map(|c| (c.id, (c.workspace_id, c.access.clone())))
            .collect();
    }

    /// Whether a role among `roles` lets its holders into `channel`.
    pub(crate) fn opened_by(&self, channel: ChannelId, roles: &[RoleId]) -> bool {
        let known = self.lock();
        let access = known.channels.get(&channel);
        access.is_some_and(|(_, a)| a.opened_by.iter().any(|r| roles.contains(&r.id)))
    }
}

/// `what` is only for some roles where you are, in words to show.
fn refusal(what: ChannelUse) -> ClientError {
    ClientError::Refused(crate::error::sentence(&what.refusal()))
}

/// How a `forbidden` from the server reads: [`refusal`], if it says that something is only
/// for some roles.
pub(crate) fn forbidden(said: &str) -> ClientError {
    let limited = ChannelUse::ALL.into_iter().find(|u| u.refusal() == said);
    limited.map_or(ClientError::Forbidden, refusal)
}

impl ClientHandle {
    /// Whether the server lets roles see and use a channel (`channel.access.v1`), as of the
    /// last connection: offer it only then; false until connected once.
    pub fn server_has_channel_access(&self) -> bool {
        self.shared.access.lock().server
    }

    /// The roles that see `channel`, and what only some may do there, you or (while one is
    /// tried out) someone with that role among them. Nothing until connected once.
    pub fn access_in(&self, channel: ChannelId) -> ChannelAccessDto {
        let known = self.shared.access.lock().channels.get(&channel).cloned();
        let Some((workspace, mut access)) = known else {
            return ChannelAccessDto::default();
        };
        let trying = self.shared.api.trying_out();
        trying.hold_to_limits(workspace, &mut access.limits);
        access
    }

    /// Whether you may do `what` in `channel` as far as roles go.
    pub fn may_use(&self, channel: ChannelId, what: ChannelUse) -> bool {
        self.access_in(channel).may(what)
    }

    /// Whether you may write in `channel` now, new messages and changes to old ones: one of
    /// your roles may, and you aren't timed out there.
    pub fn may_post(&self, channel: ChannelId) -> bool {
        self.timed_out_in(channel).is_none() && self.may_use(channel, ChannelUse::Post)
    }

    /// Refuse, in words to show, what only others may do in `channel`: before a camera is
    /// opened, a screen captured or a seat taken.
    pub(crate) fn ensure_may_use(&self, channel: ChannelId, what: ChannelUse) -> Result<()> {
        match self.may_use(channel, what) {
            true => Ok(()),
            false => Err(refusal(what)),
        }
    }

    /// Asked of a server without it, nothing is sent.
    fn need_channel_access(&self) -> Result<()> {
        match self.server_has_channel_access() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// Who can see and use `channel`, for those who manage channels.
    pub async fn channel_access(&self, channel: ChannelId) -> Result<ChannelAccessResponse> {
        self.need_channel_access()?;
        let path = format!("/v1/channels/{channel}/access");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Have `channel` seen and used as `access` says: refused once someone else changed it
    /// since the version it names. Answers what holds then. Whoever it opens or closes the
    /// channel to hears it at once, you too.
    pub async fn set_channel_access(
        &self,
        channel: ChannelId,
        access: &SetChannelAccessRequest,
    ) -> Result<ChannelAccessResponse> {
        self.need_channel_access()?;
        let path = format!("/v1/channels/{channel}/access");
        let api = &self.shared.api;
        Ok(api.ask_json(Method::PUT, &path, access).await?)
    }

    /// Pretend `access` is what roles have to do with `channel`, for tests of apps built on
    /// this.
    #[cfg(feature = "testing")]
    pub fn pretend_access(
        &self,
        workspace: WorkspaceId,
        channel: ChannelId,
        access: ChannelAccessDto,
    ) {
        let mut known = self.shared.access.lock();
        known.channels.insert(channel, (workspace, access));
    }

    /// As if the server had it, for tests of apps built on this.
    #[cfg(feature = "testing")]
    pub fn pretend_channel_access(&self) {
        self.shared.access.lock().server = true;
    }
}
