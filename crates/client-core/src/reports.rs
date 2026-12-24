//! Reports (beta slice 5b): anyone reports a message or a person; moderators see a
//! workspace's queue, grouped by what it's about, and resolve it. The server says how
//! many groups wait for each moderator (`reports.changed`, also as the app connects and
//! when their role changes), kept here for a badge.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, MessageId, ReportId, UserId, WorkspaceId};
use yapp_protocol::reports::{
    ReportGroupDto, ReportReason, ReportRequest, ReportedMessage, ReportedUser, ReportsResponse,
    ResolveAction, ResolveReportRequest,
};

use crate::api::{Api, ApiError};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

/// How many report groups wait for you, per workspace you moderate.
#[derive(Default)]
pub(crate) struct OpenReports {
    counts: Mutex<HashMap<WorkspaceId, u32>>,
}

impl OpenReports {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<WorkspaceId, u32>> {
        self.counts.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// What the server said on this connection; `None` if nothing yet.
    fn told(&self, workspace: WorkspaceId) -> Option<u32> {
        self.lock().get(&workspace).copied()
    }

    fn get(&self, workspace: WorkspaceId) -> u32 {
        self.told(workspace).unwrap_or(0)
    }

    pub(crate) fn all(&self) -> HashMap<WorkspaceId, u32> {
        self.lock().clone()
    }

    /// Forget every count. Returns the workspaces whose count that changed.
    fn clear(&self) -> Vec<WorkspaceId> {
        let mut counts = self.lock();
        let had: Vec<_> = counts
            .iter()
            .filter(|(_, open)| **open > 0)
            .map(|(ws, _)| *ws)
            .collect();
        counts.clear();
        had
    }

    /// Returns whether it changed.
    fn set(&self, workspace: WorkspaceId, open: u32) -> bool {
        self.lock().insert(workspace, open).unwrap_or(0) != open
    }
}

/// `reports.changed`: `open` groups wait for you in `workspace`.
pub(crate) fn changed(sh: &Shared, workspace: WorkspaceId, open: u32) {
    sh.hidden_reports_told(workspace, sh.open_reports.told(workspace), open);
    if sh.open_reports.set(workspace, open) {
        let _ = sh.events.send(ClientEvent::ReportsChanged {
            workspace_id: workspace,
        });
    }
}

/// Every count this connection starts with has come: a server that says nothing about a
/// workspace whose row you hid has none waiting there (a newer one says so).
pub(crate) fn all_told(sh: &Shared) {
    for workspace in sh.workspaces_with_hidden_reports() {
        if sh.open_reports.told(workspace).is_none() {
            changed(sh, workspace, 0);
        }
    }
}

/// Connected again (`ready`): the counts are the server's to tell anew, as it does right
/// after, so the ones held may be stale (a role lost while away, a server without
/// moderation now).
pub(crate) fn reconnected(sh: &Shared) {
    for workspace in sh.open_reports.clear() {
        let _ = sh.events.send(ClientEvent::ReportsChanged {
            workspace_id: workspace,
        });
    }
}

impl ClientHandle {
    /// Whether the server takes reports and has moderators (`moderation.v1`): offer
    /// Report, the queue and the moderator role only then.
    pub fn server_has_moderation(&self) -> bool {
        self.shared.server_moderation.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether the server has moderation, for an app's
    /// tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_moderation(&self, has: bool) {
        self.shared.server_moderation.store(has, Ordering::Relaxed);
    }

    /// How many report groups wait for you in `workspace`, as last told.
    pub fn open_reports(&self, workspace: WorkspaceId) -> u32 {
        self.shared.open_reports.get(workspace)
    }

    /// `open` report groups wait for you in `workspace`, as if just told, for an app's tests.
    #[cfg(feature = "testing")]
    pub fn pretend_open_reports(&self, workspace: WorkspaceId, open: u32) {
        self.shared.open_reports.set(workspace, open);
    }

    /// Report `message` in `channel` to its workspace's moderators. Reporting it again
    /// while your report is open does nothing.
    pub async fn report_message(
        &self,
        channel: ChannelId,
        message: MessageId,
        reason: ReportReason,
        note: &str,
    ) -> Result<(), ClientError> {
        let req = ReportRequest {
            message: Some(ReportedMessage {
                channel_id: channel,
                message_id: message,
            }),
            user: None,
            friend_request: None,
            reason,
            note: note.trim().to_owned(),
            to_instance: false,
            look: None,
        };
        Ok(self.shared.api.report(&req).await?)
    }

    /// Report `user` in `workspace`: to its moderators, or with `to_instance` to the
    /// server's admins.
    pub async fn report_person(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        reason: ReportReason,
        note: &str,
        to_instance: bool,
    ) -> Result<(), ClientError> {
        let req = ReportRequest {
            message: None,
            user: Some(ReportedUser {
                user_id: user,
                workspace_id: workspace,
            }),
            friend_request: None,
            reason,
            note: note.trim().to_owned(),
            to_instance,
            look: None,
        };
        Ok(self.shared.api.report(&req).await?)
    }

    /// `workspace`'s report groups shown to you, newest first: the `open` ones, or
    /// the closed ones.
    pub async fn reports(
        &self,
        workspace: WorkspaceId,
        open: bool,
    ) -> Result<Vec<ReportGroupDto>, ClientError> {
        Ok(self.shared.api.reports(workspace, open).await?.groups)
    }

    /// Resolve the group of report `id` with `action` (`reason` for a ban).
    pub async fn resolve_report(
        &self,
        id: ReportId,
        action: ResolveAction,
        reason: &str,
    ) -> Result<(), ClientError> {
        let req = ResolveReportRequest {
            action,
            reason: reason.trim().to_owned(),
        };
        Ok(self.shared.api.resolve_report(id, &req).await?)
    }
}

impl Api {
    pub(crate) async fn report(&self, req: &ReportRequest) -> Result<(), ApiError> {
        self.send_json(reqwest::Method::POST, "/v1/reports", req)
            .await?;
        Ok(())
    }

    pub(crate) async fn reports(
        &self,
        workspace: WorkspaceId,
        open: bool,
    ) -> Result<ReportsResponse, ApiError> {
        let status = if open { "open" } else { "closed" };
        let path = format!("/v1/workspaces/{workspace}/reports");
        self.get_json_query(&path, &[("status", status.to_owned())])
            .await
    }

    pub(crate) async fn resolve_report(
        &self,
        id: ReportId,
        req: &ResolveReportRequest,
    ) -> Result<(), ApiError> {
        let path = format!("/v1/reports/{id}/resolve");
        self.send_json(reqwest::Method::POST, &path, req).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_changes_only_when_it_changes() {
        let open = OpenReports::default();
        let ws = WorkspaceId::new();
        assert_eq!(open.get(ws), 0);
        assert!(!open.set(ws, 0), "nothing waiting, as before");
        assert!(open.set(ws, 2));
        assert!(!open.set(ws, 2));
        assert_eq!(open.get(ws), 2);
    }

    #[test]
    fn clearing_forgets_every_count_and_says_which_went() {
        let open = OpenReports::default();
        let (busy, quiet) = (WorkspaceId::new(), WorkspaceId::new());
        open.set(busy, 3);
        open.set(quiet, 0);
        assert_eq!(open.clear(), [busy]);
        assert_eq!(open.get(busy), 0);
        assert!(open.clear().is_empty());
    }
}
