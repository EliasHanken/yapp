//! Templates and the welcome page from the client (beta slice 6, `welcome.v1`): which
//! workspaces have rules waiting for you, kept in memory from the workspace list; the
//! page itself, fetched when shown; agreeing; and the owners' and admins' editor. The
//! server enforces the rules: this only shows them.

use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use yapp_domain::{ChannelId, WorkspaceId, WorkspaceName, WorkspaceTemplate};
use yapp_protocol::http::{
    CreateWorkspaceRequest, CreateWorkspaceResponse, ListWorkspacesResponse, WorkspaceDto,
};
use yapp_protocol::look::LookDto;
use yapp_protocol::welcome::{AcceptRulesRequest, SetWelcomeRequest, WelcomeDto};

use crate::api::transport;
use crate::client::{ClientEvent, ClientHandle};
use crate::error::ClientError;

/// The workspaces where something waits for you, as the server last said.
#[derive(Debug, Default, PartialEq, Eq)]
struct Waiting {
    /// Rules to agree to.
    rules: HashSet<WorkspaceId>,
    /// A welcome page you haven't seen.
    pages: HashSet<WorkspaceId>,
}

#[derive(Default)]
pub(crate) struct Welcome {
    waiting: Mutex<Waiting>,
    /// The server says what to do in a channel, and whose welcome page waits.
    to_do: AtomicBool,
}

impl Welcome {
    /// The server said what it has, on connecting.
    pub(crate) fn connected(&self, to_do: bool) {
        self.to_do.store(to_do, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take what the workspace list says. Returns the workspaces whose answer changed.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) -> Vec<WorkspaceId> {
        let those = |waits: fn(&WorkspaceDto) -> bool| {
            let there = dir.workspaces.iter().filter(|w| waits(w));
            there.map(|w| w.id).collect()
        };
        let now = Waiting {
            rules: those(|w| w.rules_pending),
            pages: those(|w| w.welcome_waits),
        };
        let mut waiting = self.lock();
        let rules = waiting.rules.symmetric_difference(&now.rules);
        let pages = waiting.pages.symmetric_difference(&now.pages);
        let changed: HashSet<_> = rules.chain(pages).copied().collect();
        *waiting = now;
        changed.into_iter().collect()
    }
}

/// Tell the app `workspace`'s rules or its welcome page started or stopped waiting for you.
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
        self.shared.welcome.lock().rules.contains(&workspace)
    }

    /// Pretend `workspace`'s rules wait for you, as the workspace list would say, for an
    /// app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_rules_pending(&self, workspace: WorkspaceId) {
        self.shared.welcome.lock().rules.insert(workspace);
    }

    /// Pretend `workspace`'s welcome page waits for you, and that the server has welcome
    /// pages, likewise.
    #[cfg(feature = "testing")]
    pub fn pretend_welcome_waits(&self, workspace: WorkspaceId) {
        self.shared.server_welcome.store(true, Ordering::Relaxed);
        self.shared.welcome.connected(true);
        self.shared.welcome.lock().pages.insert(workspace);
    }

    /// Whether a welcome page can say what to do in a channel (`welcome.v2`): offer it only
    /// then.
    pub fn server_has_to_do(&self) -> bool {
        self.shared.welcome.to_do.load(Ordering::Relaxed)
    }

    /// Whether you're new in `workspace` and haven't seen its welcome page: show it once,
    /// and say so ([`welcome_seen`](Self::welcome_seen)).
    pub fn welcome_waits(&self, workspace: WorkspaceId) -> bool {
        self.shared.welcome.lock().pages.contains(&workspace)
    }

    /// You saw `workspace`'s welcome page: it doesn't open by itself again.
    pub async fn welcome_seen(&self, workspace: WorkspaceId) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/welcome/seen");
        let none = serde_json::json!({});
        (self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &none))
        .await?;
        self.shared.welcome.lock().pages.remove(&workspace);
        Ok(())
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
    /// version, which everyone else agrees to again. `to_do` says what to do in those
    /// `suggested`; a server without that ([`Self::server_has_to_do`]) isn't told.
    pub async fn set_welcome(
        &self,
        workspace: WorkspaceId,
        description: &str,
        rules: &str,
        suggested: Vec<ChannelId>,
        to_do: BTreeMap<ChannelId, String>,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/welcome");
        let body = SetWelcomeRequest {
            description: description.to_owned(),
            rules: rules.to_owned(),
            suggested,
            to_do: self.server_has_to_do().then_some(to_do),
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
                    welcome_waits: false,
                    everyone_moves: false,
                    may_start_rooms: false,
                    may_make_events: false,
                    everyone_starts_rooms: false,
                    everyone_makes_events: false,
                    link_cards_off: false,
                    youtube_cards_off: false,
                    games_off: false,
                    kept_out: Vec::new(),
                    tone: Default::default(),
                    soundboard: false,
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
        assert!(welcome.lock().rules.contains(&id(1)));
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
    #[test]
    fn a_page_that_waits_follows_the_directory_too() {
        let welcome = Welcome::default();
        let mut waits = list(&[(1, false)]);
        waits.workspaces[0].welcome_waits = true;
        let id = waits.workspaces[0].id;
        assert_eq!(welcome.take_directory(&waits), [id]);
        assert!(welcome.lock().pages.contains(&id));
        // Rules as well now: the answer changed once more, and is told once.
        waits.workspaces[0].rules_pending = true;
        assert_eq!(welcome.take_directory(&waits), [id]);
        waits.workspaces[0].welcome_waits = false;
        waits.workspaces[0].rules_pending = false;
        assert_eq!(
            welcome.take_directory(&waits),
            [id],
            "seen on another device"
        );
        assert_eq!(*welcome.lock(), Waiting::default());
    }
}
