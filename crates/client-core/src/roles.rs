//! Custom roles from the client (`roles.v1`, docs/plans/2026-12-22-roles-and-permissions.md):
//! the roles of a workspace, making and changing them, and giving them to people. Where you
//! stand yourself comes with your workspaces ([`crate::cache::WorkspaceView::standing`]), and
//! what others hold with [`ClientHandle::members`]. The server decides who may do what.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{RoleId, UserId, WorkspaceId};
use yapp_protocol::http::ErrorCode;
use yapp_protocol::roles::{
    CreateRoleRequest, EditRoleRequest, ListRolesResponse, RoleDto, RolesWentResponse,
};

use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// Roles are told apart by their name, and by how they'd be mentioned.
const NAME_TAKEN: &str = "Another role here has that name, or one that reads the same.";

/// What was changed was made on an older version of the role.
const CHANGED_SINCE: &str = "Someone else changed this role meanwhile. What you changed is on \
     top of theirs now: look at it, then save again.";

/// A refusal in words about roles.
fn refused(e: ApiError) -> ClientError {
    match e {
        ApiError::Status {
            code: ErrorCode::NameTaken,
            ..
        } => ClientError::Refused(NAME_TAKEN.into()),
        e => e.into(),
    }
}

impl ClientHandle {
    /// Whether the server has custom roles (`roles.v1`), as of the last connection: offer
    /// them only then; false until connected once.
    pub fn server_has_roles(&self) -> bool {
        self.shared.server_roles.load(Ordering::Relaxed)
    }

    /// Asked of a server without them, nothing is sent.
    fn need_roles(&self) -> Result<()> {
        match self.server_has_roles() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// `workspace`'s roles: the built-in ones, then the others by name. What each turns on
    /// is there only if you're staff.
    pub async fn roles(&self, workspace: WorkspaceId) -> Result<Vec<RoleDto>> {
        self.need_roles()?;
        let path = format!("/v1/workspaces/{workspace}/roles");
        let asked = std::time::Instant::now();
        let listed: ListRolesResponse = self.shared.api.get_json(&path).await?;
        (self.shared.keep_roles(workspace, &listed.roles, asked)).await;
        Ok(listed.roles)
    }

    /// Make a role that turns on nothing you don't have yourself.
    pub async fn create_role(
        &self,
        workspace: WorkspaceId,
        role: &CreateRoleRequest,
    ) -> Result<RoleDto> {
        self.need_roles()?;
        let path = format!("/v1/workspaces/{workspace}/roles");
        let api = &self.shared.api;
        api.ask_json(Method::POST, &path, role)
            .await
            .map_err(refused)
    }

    /// Change `role`: what `change` leaves out stays as it is. If it says which version it
    /// was made on, it's refused once someone else changed that. Whoever has it hears it as
    /// any change to their workspaces, you too.
    pub async fn edit_role(
        &self,
        workspace: WorkspaceId,
        role: RoleId,
        change: &EditRoleRequest,
    ) -> Result<()> {
        self.need_roles()?;
        let path = format!("/v1/workspaces/{workspace}/roles/{role}");
        let api = &self.shared.api;
        let done = api.send_json(Method::PATCH, &path, change).await;
        done.map_err(|e| match e {
            ApiError::Status {
                code: ErrorCode::Conflict,
                ..
            } => ClientError::Refused(CHANGED_SINCE.into()),
            e => refused(e),
        })?;
        Ok(())
    }

    /// Delete `role`: whoever has it loses it.
    pub async fn delete_role(&self, workspace: WorkspaceId, role: RoleId) -> Result<()> {
        self.need_roles()?;
        let path = format!("/v1/workspaces/{workspace}/roles/{role}");
        Ok(self.shared.api.send(Method::DELETE, &path).await?)
    }

    /// Give `user` the custom role `role` (`held`), or take it from them. Answers which
    /// others went with it: those they gave themselves, when they may no longer manage
    /// roles; and which of those they kept still do what it did.
    pub async fn set_role_held(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        role: RoleId,
        held: bool,
    ) -> Result<RolesWentResponse> {
        self.need_roles()?;
        let api = &self.shared.api;
        Ok(api.set_role_held(workspace, user, role, held).await?)
    }
}

/// What a connection would have said, for an app's tests with an offline client.
#[cfg(feature = "testing")]
impl ClientHandle {
    /// The server has custom roles.
    pub fn pretend_roles(&self) {
        self.shared.server_roles.store(true, Ordering::Relaxed);
    }
}
