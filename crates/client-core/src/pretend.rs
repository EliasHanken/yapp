//! What a connection would have said, for an app's tests with an offline client: here
//! what goes for more than one thing the server may have.

use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, Repository, Standing, Tone, WorkspaceId};
use yapp_protocol::link_cards::LinkCardDto;

use crate::ClientHandle;

impl ClientHandle {
    /// The server has all there is to run a workspace with, and `me` is where you stand in
    /// `workspace`.
    pub fn pretend_all_to_run(&self, workspace: WorkspaceId, me: Standing) {
        let shared = &self.shared;
        for has in [
            &shared.server_moderation,
            &shared.server_roles,
            &shared.server_rooms,
            &shared.server_webhooks,
            &shared.server_welcome,
            &shared.server_docs,
            &shared.server_doc_pictures,
            &shared.server_doc_trees,
            &shared.server_doc_access,
            &shared.server_mcp,
            &shared.server_soundboard,
        ] {
            has.store(true, Ordering::Relaxed);
        }
        shared.link_cards.connected(true, true);
        shared.repositories.connected(true);
        shared.looks.connected(true);
        self.pretend_hosting(workspace, me, false);
        self.pretend_tone(workspace, Tone::Mixed);
        self.pretend_events(Some(Vec::new()), &[workspace]);
        self.pretend_game_seats(Vec::new());
        self.pretend_play_cards(true);
    }

    /// The repository of `channel` is this one.
    pub fn pretend_repository(&self, channel: ChannelId, repository: Option<&Repository>) {
        self.shared.repositories.pretend(channel, repository);
    }

    /// The server just said what `#number` in `channel` leads to.
    pub fn pretend_number(&self, channel: ChannelId, number: u32, card: Option<LinkCardDto>) {
        self.shared
            .repositories
            .pretend_answer((channel, number), card);
    }
}
