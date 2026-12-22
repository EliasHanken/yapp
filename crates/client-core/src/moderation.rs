//! Moderation from the client (M1 slice 9): workspace bans and the audit log for
//! moderators, blocking people for everyone, and rate-limit hits for instance admins.
//! The people you block are kept here (fetched after each connection) so the app can
//! hide their messages without asking the server.

use std::collections::HashSet;
use std::sync::Mutex;

use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::http::{AuditAction, AuditLogResponse, BanDto, RateLimitHitDto};

use crate::client::{ClientEvent, ClientHandle};
use crate::error::ClientError;

/// The people you've blocked.
#[derive(Default)]
pub(crate) struct Blocks {
    users: Mutex<HashSet<UserId>>,
}

impl Blocks {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashSet<UserId>> {
        self.users.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn contains(&self, user: UserId) -> bool {
        self.lock().contains(&user)
    }

    pub(crate) fn all(&self) -> HashSet<UserId> {
        self.lock().clone()
    }

    /// Returns whether it changed.
    pub(crate) fn set(&self, user: UserId, on: bool) -> bool {
        let mut users = self.lock();
        if on {
            users.insert(user)
        } else {
            users.remove(&user)
        }
    }

    /// Returns whether it changed.
    pub(crate) fn replace(&self, users: HashSet<UserId>) -> bool {
        let mut held = self.lock();
        let changed = *held != users;
        *held = users;
        changed
    }
}

impl ClientHandle {
    /// Have you blocked `user`?
    pub fn is_blocked(&self, user: UserId) -> bool {
        self.shared.blocks.contains(user)
    }

    /// Pretend you've blocked `user`, as the server's list would say, for an app's tests
    /// with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_blocked(&self, user: UserId) {
        self.shared.blocks.set(user, true);
    }

    /// Block `user`: a one-to-one conversation with them takes no new messages either
    /// way, and your app hides their messages elsewhere. Only you know.
    pub async fn block(&self, user: UserId) -> Result<(), ClientError> {
        self.shared.api.set_block(user, true).await?;
        if self.shared.blocks.set(user, true) {
            let _ = self.shared.events.send(ClientEvent::BlocksChanged);
        }
        // A block ends a friendship and takes requests both ways off the lists: read
        // them again now, as every friends change does, rather than wait to be told.
        if self.server_has_friends()
            && let Err(e) = self.shared.refresh_friends().await
        {
            tracing::debug!(error = %e, "fetching friends after a block failed");
        }
        Ok(())
    }

    pub async fn unblock(&self, user: UserId) -> Result<(), ClientError> {
        self.shared.api.set_block(user, false).await?;
        if self.shared.blocks.set(user, false) {
            let _ = self.shared.events.send(ClientEvent::BlocksChanged);
        }
        Ok(())
    }

    /// The people you've blocked, with their names, from the server.
    pub async fn blocked_people(&self) -> Result<Vec<yapp_protocol::http::UserDto>, ClientError> {
        Ok(self.shared.api.blocks().await?)
    }

    /// Remove `user` from `workspace` and keep them out until unbanned.
    pub async fn ban(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        reason: &str,
    ) -> Result<(), ClientError> {
        Ok(self.shared.api.ban(workspace, user, reason).await?)
    }

    pub async fn unban(&self, workspace: WorkspaceId, user: UserId) -> Result<(), ClientError> {
        Ok(self.shared.api.unban(workspace, user).await?)
    }

    pub async fn bans(&self, workspace: WorkspaceId) -> Result<Vec<BanDto>, ClientError> {
        Ok(self.shared.api.bans(workspace).await?)
    }

    /// What moderators did in `workspace`, newest first (owner, admins and moderators):
    /// only `kinds` of it, if any are given and the server can filter (`moderation.v1`;
    /// an older one gets no filter, which it wouldn't know).
    pub async fn audit_log(
        &self,
        workspace: WorkspaceId,
        before: Option<i64>,
        kinds: &[AuditAction],
    ) -> Result<AuditLogResponse, ClientError> {
        let kinds = if self.server_has_moderation() {
            kinds
        } else {
            &[]
        };
        Ok(self.shared.api.audit_log(workspace, before, kinds).await?)
    }

    /// Who hit a rate limit lately (instance admins).
    pub async fn rate_limit_hits(&self) -> Result<Vec<RateLimitHitDto>, ClientError> {
        Ok(self.shared.api.rate_limit_hits().await?)
    }
}
