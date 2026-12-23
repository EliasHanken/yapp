//! Templates and the welcome page from the client (beta slice 6, `welcome.v1`): which
//! workspaces have rules waiting for you, kept in memory from the workspace list; the
//! page itself, fetched when shown; agreeing; and the owners' and admins' editor. The
//! server enforces the rules: this only shows them.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, WorkspaceId, WorkspaceName, WorkspaceTemplate};
use yapp_protocol::http::{
    CreateWorkspaceRequest, CreateWorkspaceResponse, ListWorkspacesResponse,
};
use yapp_protocol::look::LookDto;
use yapp_protocol::welcome::{AcceptRulesRequest, SetWelcomeRequest, WelcomeDto};

use crate::api::transport;
use crate::client::{ClientEvent, ClientHandle};
use crate::error::ClientError;

/// The workspaces whose rules wait for you, as the server last said.
#[derive(Default)]
pub(crate) struct Welcome(Mutex<HashSet<WorkspaceId>>);

impl Welcome {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashSet<WorkspaceId>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take what the workspace list says. Returns the workspaces whose answer changed.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) -> Vec<WorkspaceId> {
        let now: HashSet<WorkspaceId> = dir
            .workspaces
            .iter()
            .filter(|w| w.rules_pending)
            .map(|w| w.id)
            .collect();
        let mut pending = self.lock();
        let changed = pending.symmetric_difference(&now).copied().collect();
        *pending = now;
        changed
    }
}

/// Tell the app `workspace`'s rules started or stopped waiting for you.
pub(crate) fn changed(
    events: &tokio::sync::broadcast::Sender<ClientEvent>,
    workspace: WorkspaceId,
) {
    let _ = events.send(ClientEvent::WelcomeChanged {
        workspace_id: workspace,
    });
}

impl ClientHandle {
    /// Whether the server has templates and welcome pages (`welcome.v1`): offer them only
    /// then.
    pub fn server_has_welcome(&self) -> bool {
        self.shared.server_welcome.load(Ordering::Relaxed)
    }

    /// Whether `workspace` has rules you must agree to before you post there, as of the
    /// last workspace list.
    pub fn rules_pending(&self, workspace: WorkspaceId) -> bool {
        self.shared.welcome.lock().contains(&workspace)
    }

    /// Pretend `workspace`'s rules wait for you, as the workspace list would say, for an
    /// app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_rules_pending(&self, workspace: WorkspaceId) {
        self.shared.welcome.lock().insert(workspace);
    }

    /// `workspace`'s welcome page.
    pub async fn welcome(&self, workspace: WorkspaceId) -> Result<WelcomeDto, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/welcome");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Agree to version `rules_version` of `workspace`'s rules: the one you were shown.
    /// `ClientError` with `conflict` if they changed meanwhile: show them again.
    pub async fn accept_rules(
        &self,
        workspace: WorkspaceId,
        rules_version: u32,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/welcome/accept");
        let body = AcceptRulesRequest { rules_version };
        self.shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await?;
        self.refresh_workspaces().await
    }

    /// Replace `workspace`'s welcome page (owners and admins). Changed rules are a new
    /// version, which everyone else agrees to again.
    pub async fn set_welcome(
        &self,
        workspace: WorkspaceId,
        description: &str,
        rules: &str,
        suggested: Vec<ChannelId>,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/welcome");
        let body = SetWelcomeRequest {
            description: description.to_owned(),
            rules: rules.to_owned(),
            suggested,
        };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, &path, &body)
            .await?;
        Ok(())
    }

    /// Create a workspace you own from `template`, which looks like `look` if that's given:
    /// only on a server that has looks ([`Self::server_has_looks`]), and without pictures,
    /// which are sent to a workspace that exists. Only on servers with `welcome.v1`
    /// ([`Self::server_has_welcome`]); others refuse the template. It is in
    /// [`workspaces`](Self::workspaces) when this returns.
    pub async fn create_workspace_from(
        &self,
        name: &str,
        template: WorkspaceTemplate,
        look: Option<LookDto>,
    ) -> Result<WorkspaceId, ClientError> {
        let name =
            WorkspaceName::parse(name).map_err(|e| ClientError::InvalidName(e.to_string()))?;
        let body = CreateWorkspaceRequest {
            name: name.as_str().to_owned(),
            template: Some(template),
            look,
        };
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, "/v1/workspaces", &body)
            .await?;
        let created: CreateWorkspaceResponse = resp.json().await.map_err(transport)?;
        self.refresh_workspaces().await?;
        Ok(created.workspace.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::Role;
    use yapp_protocol::http::WorkspaceDto;

    fn list(pending: &[(u128, bool)]) -> ListWorkspacesResponse {
        ListWorkspacesResponse {
            workspaces: pending
                .iter()
                .map(|&(n, rules_pending)| WorkspaceDto {
                    id: WorkspaceId::from_uuid(uuid::Uuid::from_u128(n)),
                    name: "w".into(),
                    role: Role::Member,
                    channels: Vec::new(),
                    sign_up_allowed: false,
                    lockdown: None,
                    timed_out_until: None,
                    rules_pending,
                    everyone_moves: false,
                    may_start_rooms: false,
                    may_make_events: false,
                    everyone_starts_rooms: false,
                    everyone_makes_events: false,
                    link_cards_off: false,
                    kept_out: Vec::new(),
                    tone: Default::default(),
                    standing: None,
                    sections: Vec::new(),
                    look: Default::default(),
                })
                .collect(),
            direct: Vec::new(),
        }
    }

    #[test]
    fn rules_pending_follows_the_directory() {
        let welcome = Welcome::default();
        let id = |n| WorkspaceId::from_uuid(uuid::Uuid::from_u128(n));
        assert_eq!(
            welcome.take_directory(&list(&[(1, true), (2, false)])),
            [id(1)]
        );
        assert!(welcome.lock().contains(&id(1)));
        assert!(
            welcome
                .take_directory(&list(&[(1, true), (2, false)]))
                .is_empty()
        );
        let mut changed = welcome.take_directory(&list(&[(1, false), (2, true)]));
        changed.sort_by_key(|w| w.as_uuid());
        assert_eq!(changed, [id(1), id(2)]);
        // A workspace you left is no longer waiting.
        assert_eq!(welcome.take_directory(&list(&[])), [id(2)]);
    }
}
