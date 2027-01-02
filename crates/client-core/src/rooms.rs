//! Temporary voice rooms from the client (`rooms.v1`,
//! docs/plans/2026-12-22-temporary-rooms.md): which channels are rooms and where you may
//! make one, kept in memory from the workspace list, making, naming and ending one, and
//! the admins' setting. In every other way a room is a voice channel. The server decides
//! who may do what: this only shows it.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{ChannelId, Power, WorkspaceId};
use yapp_protocol::http::{ListWorkspacesResponse, RenameChannelRequest};
use yapp_protocol::rooms::{
    RoomDto, RoomSettingsDto, StartRoomRequest, StartRoomResponse, UpdateRoomSettingsRequest,
};

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// The rooms open now and where you may make one, as the server last said.
#[derive(Default)]
pub(crate) struct Rooms(Mutex<Known>);

#[derive(Default)]
struct Known {
    open: HashMap<ChannelId, (WorkspaceId, RoomDto)>,
    /// Every room listed since the app started, those that ended too.
    seen: HashSet<ChannelId>,
    may_start: HashSet<WorkspaceId>,
    /// Where every member may.
    everyone_starts: HashSet<WorkspaceId>,
}

impl Rooms {
    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let channels = dir.workspaces.iter().flat_map(|w| &w.channels);
        let open = channels
            .filter_map(|c| Some((c.id, (c.workspace_id, c.room?))))
            .collect::<HashMap<_, _>>();
        let may_start = dir.workspaces.iter().filter(|w| w.may_start_rooms);
        let everyone = (dir.workspaces.iter()).filter(|w| w.everyone_starts_rooms);
        let mut known = self.lock();
        known.seen.extend(open.keys());
        known.open = open;
        known.may_start = may_start.map(|w| w.id).collect();
        known.everyone_starts = everyone.map(|w| w.id).collect();
    }
}

impl ClientHandle {
    /// Whether the server has temporary rooms (`rooms.v1`), as of the last connection:
    /// offer them only then; false until connected once.
    pub fn server_has_rooms(&self) -> bool {
        self.shared.server_rooms.load(Ordering::Relaxed)
    }

    /// Asked of a server without them, nothing is sent.
    fn need_rooms(&self) -> Result<()> {
        match self.server_has_rooms() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// What makes `channel` a temporary room; `None` for a channel that stays.
    pub fn room(&self, channel: ChannelId) -> Option<RoomDto> {
        let known = self.shared.rooms.lock();
        known.open.get(&channel).map(|(_, room)| *room)
    }

    /// Whether `channel` is a temporary room or was one: what to call it once it's gone.
    pub fn was_room(&self, channel: ChannelId) -> bool {
        self.shared.rooms.lock().seen.contains(&channel)
    }

    /// The room you made in `workspace`, while it's open.
    pub fn my_room(&self, workspace: WorkspaceId) -> Option<ChannelId> {
        let me = Some(self.shared.user.id);
        let known = self.shared.rooms.lock();
        let mut open = known.open.iter();
        open.find(|(_, (ws, room))| *ws == workspace && room.made_by == me)
            .map(|(channel, _)| *channel)
    }

    /// Whether `workspace` lets you make a room, whether or not you have one now.
    pub fn may_start_rooms(&self, workspace: WorkspaceId) -> bool {
        let trying = self.shared.api.trying_out().standing_in(workspace);
        let known = self.shared.rooms.lock();
        // Trying out a role, those who host rooms may where you may, and anyone where
        // everyone may.
        let holds = trying.is_none_or(|standing| standing.may(Power::EndRooms));
        self.server_has_rooms()
            && (holds && known.may_start.contains(&workspace)
                || trying.is_some() && known.everyone_starts.contains(&workspace))
    }

    /// As if the server had them, for tests of apps built on this.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_rooms(&self) {
        self.shared.server_rooms.store(true, Ordering::Relaxed);
    }

    /// As if the server had them, and you might start one in `workspace`.
    #[cfg(feature = "testing")]
    pub fn pretend_may_start_rooms(&self, workspace: WorkspaceId) {
        self.pretend_server_has_rooms();
        self.shared.rooms.lock().may_start.insert(workspace);
    }

    /// Make a voice room in `workspace` that ends once everyone has left, `private` to the
    /// people you add or open to the workspace; the one you have open there already, if
    /// you do. In [`workspaces`](Self::workspaces) when this returns; join it with
    /// [`join_voice`](Self::join_voice).
    pub async fn start_room(&self, workspace: WorkspaceId, private: bool) -> Result<ChannelId> {
        self.need_rooms()?;
        let path = format!("/v1/workspaces/{workspace}/rooms");
        let body = StartRoomRequest { private };
        let made: StartRoomResponse = self.shared.api.ask_json(Method::POST, &path, &body).await?;
        self.refresh_workspaces().await?;
        Ok(made.channel.id)
    }

    /// Rename the room `channel` (its maker, and those who manage channels).
    pub async fn rename_room(&self, channel: ChannelId, name: &str) -> Result<()> {
        self.need_rooms()?;
        let path = format!("/v1/rooms/{channel}/name");
        let body = RenameChannelRequest { name: name.into() };
        self.shared.api.send_json(Method::PUT, &path, &body).await?;
        self.refresh_workspaces().await
    }

    /// End the room `channel` now, for everyone in it, with its messages and files (its
    /// maker, and moderators).
    pub async fn end_room(&self, channel: ChannelId) -> Result<()> {
        self.need_rooms()?;
        let path = format!("/v1/rooms/{channel}");
        self.shared.api.send(Method::DELETE, &path).await?;
        self.refresh_workspaces().await
    }

    /// Who may make rooms in `workspace`, and how many may be open (owners and admins).
    pub async fn room_settings(&self, workspace: WorkspaceId) -> Result<RoomSettingsDto> {
        self.need_rooms()?;
        let path = format!("/v1/workspaces/{workspace}/room-settings");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Set who may make rooms in `workspace`, and how many may be open (owners and
    /// admins). Those open already go on. Returns what the server holds now.
    pub async fn set_room_settings(
        &self,
        workspace: WorkspaceId,
        settings: RoomSettingsDto,
    ) -> Result<RoomSettingsDto> {
        self.need_rooms()?;
        let path = format!("/v1/workspaces/{workspace}/room-settings");
        let body = UpdateRoomSettingsRequest {
            who: settings.who,
            max_open: settings.max_open,
        };
        let kept = self.shared.api.ask_json(Method::PUT, &path, &body).await?;
        self.refresh_workspaces().await?;
        Ok(kept)
    }
}
