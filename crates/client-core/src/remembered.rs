//! What was last seen of people and who's where (#835), for a screen to draw while it asks
//! for the newest: kept by every answer to asking, and read here without a connection.
//! While you try out a role nothing is kept: what you see then is worked out for that role.

use std::time::Instant;

use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::http::{MemberDto, ProfileDto, UserDto};
use yapp_protocol::roles::RoleDto;

use crate::cache::RememberedPeople;
use crate::client::ClientHandle;
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// What's kept is there to draw sooner: without it all works, only later.
fn or_nothing<T>(read: Result<Option<T>>) -> Option<T> {
    read.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "reading what was seen before failed");
        None
    })
}

fn or_later(kept: Result<()>) {
    if let Err(e) = kept {
        tracing::warn!(error = %e, "remembering what was seen failed");
    }
}

impl Shared {
    fn remembers(&self) -> bool {
        !self.api.trying_out().is_on()
    }

    /// Keep someone's profile as the server gave it when asked at `asked`.
    pub(crate) async fn keep_profile(&self, profile: &ProfileDto, asked: Instant) {
        if self.remembers() && !self.blocks.contains(profile.user.id) {
            or_later(
                self.cache
                    .remember_profile(profile, self.user.id, asked)
                    .await,
            );
            // Blocked while it was being kept.
            if self.blocks.contains(profile.user.id) {
                self.forget_people([profile.user.id]);
            }
        }
    }

    /// Forget what's remembered of `people`.
    pub(crate) fn forget_people(&self, people: impl IntoIterator<Item = UserId>) {
        let people: Vec<UserId> = people.into_iter().collect();
        if !people.is_empty() {
            or_later(self.cache.queue_forget_people(people));
        }
    }

    pub(crate) async fn keep_everyone(
        &self,
        workspace: WorkspaceId,
        members: &[MemberDto],
        asked: Instant,
    ) {
        if self.remembers() {
            or_later(
                self.cache
                    .remember_everyone(workspace, members, asked)
                    .await,
            );
        }
    }

    pub(crate) async fn keep_members(
        &self,
        workspace: WorkspaceId,
        people: &[UserId],
        found: &[MemberDto],
        asked: Instant,
    ) {
        if self.remembers() {
            or_later((self.cache.remember_members(workspace, people, found, asked)).await);
        }
    }

    pub(crate) async fn keep_roles(
        &self,
        workspace: WorkspaceId,
        roles: &[RoleDto],
        asked: Instant,
    ) {
        if self.remembers() {
            or_later(self.cache.remember_roles(workspace, roles, asked).await);
        }
    }

    pub(crate) async fn keep_readers(
        &self,
        channel: ChannelId,
        people: &[UserDto],
        asked: Instant,
    ) {
        if self.remembers() {
            or_later(self.cache.remember_readers(channel, people, asked).await);
        }
    }
}

impl ClientHandle {
    /// `user`'s profile as last seen on this device, with their name and picture as they are
    /// now; their status sentence comes with their presence.
    pub fn remembered_profile(&self, user: UserId) -> Option<ProfileDto> {
        let me = self.shared.user.id;
        or_nothing(self.shared.cache.remembered_profile(user, me))
    }

    /// The workspaces you shared with `user` when last asked.
    pub fn remembered_in_common(&self, user: UserId) -> Option<Vec<WorkspaceId>> {
        or_nothing(self.shared.cache.remembered_in_common(user))
    }

    /// Which of `workspaces` `user` is in, asking each about nobody else.
    pub async fn in_common(
        &self,
        user: UserId,
        workspaces: Vec<WorkspaceId>,
    ) -> Result<Vec<WorkspaceId>> {
        let (asked, mut shared) = (Instant::now(), Vec::new());
        for workspace in workspaces {
            match self.members_among(workspace, &[user]).await {
                Ok(found) if found.is_empty() => {}
                Ok(_) => shared.push(workspace),
                // Left while asking.
                Err(ClientError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        if self.shared.remembers() && !self.is_blocked(user) {
            or_later(
                self.shared
                    .cache
                    .remember_in_common(user, &shared, asked)
                    .await,
            );
            if self.is_blocked(user) {
                self.shared.forget_people([user]);
            }
        }
        Ok(shared)
    }

    /// `user` in `workspace` as last seen, and its roles: to draw, never to say what anyone
    /// may do.
    pub fn remembered_member(
        &self,
        workspace: WorkspaceId,
        user: UserId,
    ) -> Option<(MemberDto, Vec<RoleDto>)> {
        or_nothing(self.shared.cache.remembered_member(workspace, user))
    }

    /// Everyone in `workspace` as last seen, and its roles: to draw, as
    /// [`Self::remembered_member`].
    pub fn remembered_people(&self, workspace: WorkspaceId) -> Option<RememberedPeople> {
        or_nothing(self.shared.cache.remembered_people(workspace))
    }

    /// Who could read `channel` when last asked.
    pub fn remembered_readers(&self, channel: ChannelId) -> Option<Vec<UserDto>> {
        or_nothing(self.shared.cache.remembered_readers(channel))
    }
}
