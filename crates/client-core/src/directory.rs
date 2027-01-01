//! Fetching the workspace and conversation list. Several fetches can overlap (after
//! connecting, after `directory.changed`, after joining or creating something); each
//! takes a ticket when it starts, and its result is stored only if no fetch that started
//! later has been stored, so an older list can't replace a newer one.

use std::sync::atomic::{AtomicU64, Ordering};

use yapp_domain::{ChannelMedium, Known};
use yapp_protocol::http::ListWorkspacesResponse;

use crate::api::{ApiError, Page};
use crate::cache::Timeline;
use crate::engine::Shared;
use crate::error::ClientError;

/// Orders overlapping fetches of one list.
#[derive(Default)]
pub(crate) struct FetchOrder {
    started: AtomicU64,
    /// The ticket of the result stored last; held while storing, so stores don't overlap.
    stored: tokio::sync::Mutex<u64>,
}

/// When a fetch started, relative to the others.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ticket(u64);

impl FetchOrder {
    pub(crate) fn start(&self) -> Ticket {
        Ticket(self.started.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Run `store` for the fetch `ticket` started, unless one that started later has been
    /// stored. Returns whether it ran.
    pub(crate) async fn store_if_newest<E>(
        &self,
        ticket: Ticket,
        store: impl AsyncFnOnce() -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut stored = self.stored.lock().await;
        if ticket.0 < *stored {
            return Ok(false);
        }
        store().await?;
        *stored = ticket.0;
        Ok(true)
    }
}

/// Why refreshing the list failed.
pub(crate) enum DirectoryError {
    Fetch(ApiError),
    Store(ClientError),
}

impl From<DirectoryError> for ClientError {
    fn from(e: DirectoryError) -> Self {
        match e {
            DirectoryError::Fetch(e) => e.into(),
            DirectoryError::Store(e) => e,
        }
    }
}

impl Shared {
    /// Fetch the workspace and conversation list and store it (unless a fetch that
    /// started later already has been).
    pub(crate) async fn refresh_directory(&self) -> Result<(), DirectoryError> {
        let ticket = self.directory_order.start();
        let dir = self.api.workspaces().await.map_err(DirectoryError::Fetch)?;
        self.directory_order
            .store_if_newest(ticket, async || self.store_directory(dir).await)
            .await
            .map_err(DirectoryError::Store)?;
        Ok(())
    }

    /// Fetch the newest page of each conversation that has messages but none held here.
    ///
    /// A conversation that becomes yours while connected (a message request you
    /// accepted, on this device or another) brings only what's written from then on:
    /// the connection's resume, which would bring the rest, ran before it was yours.
    /// Call after storing a list that may have gained one; holding something already
    /// (or nothing being there) costs no request.
    pub(crate) async fn catch_up_new_directs(&self) -> Result<(), ClientError> {
        let held = self.cache.resume_map()?;
        for direct in self.cache.directs(self.user.id, |_| false)? {
            let empty_here = held.get(&direct.id).is_none_or(|s| s.get() == 0)
                && !self.cache.has_sent_messages(direct.id)?;
            if direct.latest_seq.get() == 0 || !empty_here {
                continue;
            }
            let page = self.api.history(direct.id, Page::Latest).await?;
            self.cache
                .adopt_latest_page(Timeline::Channel(direct.id), page.messages)
                .await?;
            self.messages_changed(direct.id);
        }
        Ok(())
    }
}

/// The list as this build can show it (the compatibility rule, ADR-0007): a channel
/// of a kind or medium a newer server added is left out, as one you can't see, so
/// nothing downstream meets it and its frames find no channel to land in; your role, if
/// this build doesn't know it, is a member's.
pub(crate) fn as_this_build_sees_it(mut dir: ListWorkspacesResponse) -> ListWorkspacesResponse {
    for ws in &mut dir.workspaces {
        ws.role = ws.role.shown();
        ws.channels
            .retain(|ch| ch.kind.is_known() && shown_medium(ch.medium));
    }
    dir
}

/// A medium this build shows: text, voice and forums.
fn shown_medium(medium: ChannelMedium) -> bool {
    match medium {
        ChannelMedium::Text | ChannelMedium::Voice | ChannelMedium::Forum => true,
        ChannelMedium::Unknown => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Role, Seq, WorkspaceId};
    use yapp_protocol::http::{ChannelDto, WorkspaceDto};

    fn channel(n: u128, kind: ChannelKind, medium: ChannelMedium) -> ChannelDto {
        ChannelDto {
            id: ChannelId::from_uuid(uuid::Uuid::from_u128(n)),
            workspace_id: WorkspaceId::from_uuid(uuid::Uuid::from_u128(100)),
            name: format!("c{n}"),
            kind,
            medium,
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: false,
            muted_until: None,
            slow_mode_s: 0,
            room: None,
            access: Default::default(),
            repository: None,
        }
    }

    #[test]
    fn channels_of_a_kind_or_medium_from_a_newer_server_are_hidden() {
        let dir = ListWorkspacesResponse {
            workspaces: vec![WorkspaceDto {
                id: WorkspaceId::from_uuid(uuid::Uuid::from_u128(100)),
                name: "w".into(),
                role: Role::Unknown,
                sign_up_allowed: false,
                channels: vec![
                    channel(1, ChannelKind::Public, ChannelMedium::Text),
                    channel(2, ChannelKind::Public, ChannelMedium::Unknown),
                    channel(3, ChannelKind::Unknown, ChannelMedium::Text),
                    channel(4, ChannelKind::Private, ChannelMedium::Voice),
                    channel(5, ChannelKind::Public, ChannelMedium::Forum),
                ],
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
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
            }],
            direct: Vec::new(),
        };
        let seen = as_this_build_sees_it(dir);
        let ws = &seen.workspaces[0];
        let names: Vec<&str> = ws.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["c1", "c4", "c5"], "forums shown");
        assert_eq!(ws.role, Role::Member, "a role this build doesn't know");
    }

    #[tokio::test]
    async fn an_older_fetch_is_not_stored_over_a_newer_one() {
        let order = FetchOrder::default();
        let (older, newer) = (order.start(), order.start());
        let ok = async || Ok::<(), ()>(());
        assert_eq!(order.store_if_newest(newer, ok).await, Ok(true));
        assert_eq!(order.store_if_newest(older, ok).await, Ok(false), "older");
        let newest = order.start();
        assert_eq!(order.store_if_newest(newest, ok).await, Ok(true));
    }
}
