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

    /// Start asking for `workspace`'s roles. Returns false if they're here or on their
    /// way already.
    fn ask(&mut self, workspace: WorkspaceId) -> bool {
        if self.workspace == Some(workspace) {
            return false;
        }
        *self = MemberRoles {
            workspace: Some(workspace),
            roles: None,
        };
        true
    }

    /// As if `workspace`'s roles had just arrived.
    #[cfg(test)]
    pub(crate) fn arrived_for_tests(&mut self, workspace: WorkspaceId, roles: &[(UserId, Role)]) {
        self.ask(workspace);
        self.arrived(workspace, Some(roles.iter().copied().collect()));
    }

    /// `workspace`'s roles arrived, or `None`: fetching them failed, so the next ask
    /// tries again. Kept only if no newer ask (another workspace, or after a change)
    /// owns the cache. Returns whether anything changed.
    fn arrived(&mut self, workspace: WorkspaceId, roles: Option<HashMap<UserId, Role>>) -> bool {
        if self.workspace != Some(workspace) {
            return false;
        }
        match roles {
            Some(roles) => self.roles = Some(roles),
            None => self.forget(),
        }
        true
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
        if role.may(Power::DeleteOthersMessages) {
            self.load_roles_of(ws, cx);
        }
    }

    /// Fetch the roles in `ws`, if they aren't here or on their way.
    pub(crate) fn load_roles_of(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        if self.fixture || !self.member_roles.ask(ws) {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.members(ws).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let roles = match result {
                Ok(Ok(members)) => Some(members.into_iter().map(|m| (m.user.id, m.role)).collect()),
                // Delete stays hidden on others' messages until the next switch asks again.
                Ok(Err(e)) => {
                    log::warn!("loading the workspace's roles: {e}");
                    None
                }
                Err(e) => {
                    log::warn!("loading the workspace's roles: {e}");
                    None
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.member_roles.arrived(ws, roles) {
                    cx.notify();
                }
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

    /// #274 re-review: a failed fetch is forgotten, so the next switch asks again
    /// rather than leaving Delete hidden until channels change.
    #[test]
    fn a_failed_fetch_is_asked_again() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let admin = UserId::new();
        let mut roles = MemberRoles::default();
        assert!(roles.ask(ws));
        assert!(!roles.ask(ws), "on its way");
        assert!(roles.arrived(ws, None));
        assert!(roles.ask(ws), "failed: asked again");
        assert!(
            !roles.arrived(other, None),
            "another workspace's answer is dropped"
        );
        assert!(roles.arrived(ws, Some(HashMap::from([(admin, Role::Admin)]))));
        assert_eq!(
            roles.role_here(ws, admin),
            RoleHere::Known(Some(Role::Admin))
        );
        assert!(!roles.ask(ws), "here");
    }
}
