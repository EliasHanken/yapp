//! Who holds which role in the open channel's workspace, for those who delete others'
//! messages there: that needs outranking the author (the server checks it too), so
//! Delete waits until the author's role is known (#274 review).

use std::collections::HashMap;

use gpui::Context;
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, Power, Role, UserId, WorkspaceId};

use crate::message_actions::can_delete;
use crate::shell::Shell;

/// Someone's role in a workspace, as far as the app knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleHere {
    /// Not fetched (yet): nothing that needs outranking them is offered.
    Unknown,
    /// Their role, or `None` if they aren't in the workspace (they left, or the account
    /// is gone), whom every role outranks.
    Known(Option<Role>),
}

/// One workspace's roles, fetched once and forgotten when channels or roles change.
#[derive(Default)]
pub struct MemberRoles {
    workspace: Option<WorkspaceId>,
    roles: Option<HashMap<UserId, Role>>,
}

impl MemberRoles {
    /// `user`'s role in `workspace`, if its roles are here.
    pub fn role_here(&self, workspace: WorkspaceId, user: UserId) -> RoleHere {
        match &self.roles {
            Some(roles) if self.workspace == Some(workspace) => {
                RoleHere::Known(roles.get(&user).copied())
            }
            _ => RoleHere::Unknown,
        }
    }

    pub fn forget(&mut self) {
        *self = MemberRoles::default();
    }
}

impl Shell {
    /// May you delete `row`, in the open channel?
    pub(crate) fn may_delete(&self, row: &MessageView) -> bool {
        let author = self
            .channel
            .and_then(|c| self.workspace_of(c))
            .map_or(RoleHere::Unknown, |ws| {
                self.member_roles.role_here(ws, row.author.id)
            });
        can_delete(row, self.client.user_id(), self.moderator_role(), author)
    }

    /// Fetch the roles in `channel`'s workspace, if you may delete others' messages
    /// there and they aren't here already.
    pub(crate) fn load_member_roles(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let Some(workspace) = self
            .workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
        else {
            return;
        };
        let (ws, role) = (workspace.id, workspace.role);
        if self.fixture
            || !role.may(Power::DeleteOthersMessages)
            || self.member_roles.workspace == Some(ws)
        {
            return;
        }
        self.member_roles = MemberRoles {
            workspace: Some(ws),
            roles: None,
        };
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.members(ws).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                // Only if no newer ask (another workspace, or after a change) owns it.
                Ok(Ok(members)) if this.member_roles.workspace == Some(ws) => {
                    this.member_roles.roles =
                        Some(members.into_iter().map(|m| (m.user.id, m.role)).collect());
                    cx.notify();
                }
                Ok(Ok(_)) => {}
                // Delete stays hidden on others' messages; the next change asks again.
                Ok(Err(e)) => log::warn!("loading the workspace's roles: {e}"),
                Err(e) => log::warn!("loading the workspace's roles: {e}"),
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_known_only_for_the_workspace_fetched() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let (admin, gone) = (UserId::new(), UserId::new());
        let mut roles = MemberRoles::default();
        assert_eq!(roles.role_here(ws, admin), RoleHere::Unknown);
        roles.workspace = Some(ws);
        assert_eq!(
            roles.role_here(ws, admin),
            RoleHere::Unknown,
            "still loading"
        );
        roles.roles = Some(HashMap::from([(admin, Role::Admin)]));
        assert_eq!(
            roles.role_here(ws, admin),
            RoleHere::Known(Some(Role::Admin))
        );
        assert_eq!(
            roles.role_here(ws, gone),
            RoleHere::Known(None),
            "not a member"
        );
        assert_eq!(roles.role_here(other, admin), RoleHere::Unknown);
        roles.forget();
        assert_eq!(roles.role_here(ws, admin), RoleHere::Unknown);
    }
}
