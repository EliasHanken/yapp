//! Moderation from the client (M1 slice 9): workspace bans and the audit log for
//! moderators, blocking people for everyone, and rate-limit hits for instance admins.
//! The people you block are kept here (fetched after each connection, and held in the
//! cache in between) so the app can hide their messages without asking the server.

use std::collections::HashSet;
use std::sync::Mutex;

use yapp_domain::{UserId, WorkspaceId};
use yapp_protocol::http::{AuditAction, AuditLogResponse, BanDto, RateLimitHitDto};

use crate::cache::Cache;
use crate::call::{person_volume, share};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

/// The preference that holds the people you've blocked, until the server is reached.
const KEPT: &str = "blocks";

/// The people you've blocked.
#[derive(Default)]
pub(crate) struct Blocks {
    held: Mutex<Held>,
    /// One read of the list at a time, so an older answer never replaces a newer one.
    reading: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Held {
    users: HashSet<UserId>,
    /// How many changes were made here: a read of the server's list that began before
    /// one may not have it, so it's read again.
    changes: u64,
    /// The server's list was read, now or kept from last time.
    known: bool,
}

impl Blocks {
    /// Those `cache` kept from last time.
    pub(crate) fn restored(cache: &Cache) -> Self {
        let kept = cache.pref(KEPT).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "reading the people you blocked failed");
            None
        });
        let users: Option<_> = kept.and_then(|json| serde_json::from_str(&json).ok());
        Blocks {
            held: Mutex::new(Held {
                known: users.is_some(),
                users: users.unwrap_or_default(),
                changes: 0,
            }),
            ..Blocks::default()
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn contains(&self, user: UserId) -> bool {
        self.lock().users.contains(&user)
    }

    /// Whether the list was ever read on this device: until then nobody seems blocked.
    pub(crate) fn known(&self) -> bool {
        self.lock().known
    }

    pub(crate) fn all(&self) -> HashSet<UserId> {
        self.lock().users.clone()
    }
}

impl Shared {
    /// Change who is blocked as `change` does; keep that and say so if it did anything.
    fn change_blocks(&self, change: impl FnOnce(&mut Held) -> bool) {
        let mut held = self.blocks.lock();
        let before = held.users.clone();
        if !change(&mut held) {
            return;
        }
        self.forget_people(&before ^ &held.users);
        // Queued before letting go, so the cache gets changes in the order made.
        let kept = serde_json::to_string(&held.users)
            .map_err(|e| ClientError::Corrupt(format!("encoding blocks: {e}")))
            .and_then(|json| self.cache.queue_pref(KEPT, &json));
        drop(held);
        if let Err(e) = kept {
            tracing::warn!(error = %e, "keeping the people you blocked failed");
        }
        person_volume::blocks_changed(self);
        share::blocks_changed(self);
        let _ = self.events.send(ClientEvent::BlocksChanged);
    }

    /// You blocked `user` (`on`) or unblocked them.
    pub(crate) fn set_blocked(&self, user: UserId, on: bool) {
        self.change_blocks(|held| {
            held.changes += 1;
            match on {
                true => held.users.insert(user),
                false => held.users.remove(&user),
            }
        });
    }

    /// Read the list from the server, keep it, and say if it changed.
    pub(crate) async fn refresh_blocks(&self) -> Result<(), ClientError> {
        let _turn = self.blocks.reading.lock().await;
        loop {
            let began = self.blocks.lock().changes;
            let users: HashSet<UserId> = (self.api.blocks().await?.iter()).map(|u| u.id).collect();
            let mut newer_here = false;
            self.change_blocks(|held| {
                newer_here = held.changes != began;
                held.known |= !newer_here;
                let changed = !newer_here && held.users != users;
                if changed {
                    held.users = users;
                }
                changed
            });
            if !newer_here {
                return Ok(());
            }
        }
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
        self.shared.blocks.lock().users.insert(user);
        share::blocks_changed(&self.shared);
    }

    /// And that you unblocked them.
    #[cfg(feature = "testing")]
    pub fn pretend_unblocked(&self, user: UserId) {
        self.shared.blocks.lock().users.remove(&user);
    }

    /// Pretend the people you've blocked were never read on this device, as on a new one
    /// that is only just connecting.
    #[cfg(feature = "testing")]
    pub fn pretend_blocks_unread(&self) {
        *self.shared.blocks.lock() = Held::default();
    }

    /// Block `user`: a one-to-one conversation with them takes no new messages either
    /// way, and your app hides their messages elsewhere. In calls it mutes them for you
    /// ([`Self::person_volume`]) and shows neither their camera nor what they share. Only you
    /// know, and they still hear and see you.
    ///
    /// A direct connection with them ends at once, before the server is told.
    pub async fn block(&self, user: UserId) -> Result<(), ClientError> {
        self.ensure_not_trying_out()?;
        let _off = self.shared.call_off_direct(Some(user));
        self.shared.api.set_block(user, true).await?;
        self.shared.set_blocked(user, true);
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
        self.shared.set_blocked(user, false);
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
