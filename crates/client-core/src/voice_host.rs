//! Hosting voice from the client (`voice.host.v1`, T84): moving people between a
//! workspace's voice rooms, disconnecting them and muting them for everyone, and why your
//! own microphone isn't let in. The server decides all of it: what's here is so the app
//! offers only what it would allow. Being moved is [`crate::voice`]'s side of it.

use std::collections::HashMap;
use std::sync::Mutex;

use reqwest::Method;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, Level, Power, Standing, UserId, WorkspaceId};
use yapp_protocol::http::ListWorkspacesResponse;
#[cfg(feature = "testing")]
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::MediaSource;
use yapp_protocol::voice_host::{
    HeldBackBy, MoveOutcome, MovePeopleRequest, MovePeopleResponse, VoiceMuteRequest,
    VoiceSettingsRequest,
};

use crate::api::transport;
use crate::client::ClientHandle;
use crate::error::ClientError;

/// Why your microphone isn't let into the call you're in, and until when, if known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldBack {
    pub by: HeldBackBy,
    pub until: Option<OffsetDateTime>,
}

impl HeldBack {
    /// What `voice.rights` says of your microphone: `None` if it may be sent.
    pub(crate) fn from_rights(
        sources: &[MediaSource],
        reason: Option<HeldBackBy>,
        until: Option<OffsetDateTime>,
    ) -> Option<HeldBack> {
        (!sources.contains(&MediaSource::Microphone)).then_some(HeldBack {
            by: reason.unwrap_or(HeldBackBy::Unknown),
            until,
        })
    }

    /// Whether it holds back what else you'd share too, and not your microphone alone.
    pub(crate) fn holds_back_all(&self) -> bool {
        !matches!(self.by, HeldBackBy::Mute | HeldBackBy::Limited)
    }

    /// What unmuting says meanwhile.
    pub(crate) fn refusal(&self) -> ClientError {
        let why = match self.by {
            HeldBackBy::TimeOut => "You're timed out here for now",
            HeldBackBy::Mute => "A moderator muted you here for now",
            HeldBackBy::Lockdown => "You can speak once the lockdown is lifted",
            HeldBackBy::Rules => "Agree to the rules to speak",
            HeldBackBy::Limited => "Only some roles may do that in this channel",
            HeldBackBy::Unknown => return ClientError::Forbidden,
        };
        ClientError::Refused(why.into())
    }
}

/// What you may do with someone in a workspace's voice rooms.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoicePowers {
    pub move_to: bool,
    pub disconnect: bool,
    pub mute: bool,
}

/// What the server last said of who may do what.
#[derive(Default)]
pub(crate) struct Hosting(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// The server has `voice.host.v1`.
    offered: bool,
    /// In each workspace, where you stand and whether everyone may move people.
    workspaces: HashMap<WorkspaceId, (Standing, bool)>,
}

impl Hosting {
    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn server_has(&self, offered: bool) {
        self.lock().offered = offered;
    }

    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let said = dir.workspaces.iter();
        self.lock().workspaces = said
            .map(|w| (w.id, (w.my_standing(), w.everyone_moves)))
            .collect();
    }

    /// What you may do in `workspace` with someone who stands at `them` there (`None`:
    /// not a member any more), or could at the standing you're `trying` out.
    fn powers(
        &self,
        workspace: WorkspaceId,
        them: Option<Level>,
        trying: Option<Standing>,
    ) -> VoicePowers {
        let known = self.lock();
        // What everyone may do is in a standing that's tried out.
        let here = trying.map(|standing| (standing, false));
        let Some((me, everyone_moves)) = here.or(known.workspaces.get(&workspace).copied()) else {
            return VoicePowers::default();
        };
        if !known.offered {
            return VoicePowers::default();
        }
        VoicePowers {
            move_to: me.may_on(Power::MovePeople, them)
                || everyone_moves && me.level().reaches_in_voice(them),
            disconnect: me.may_on(Power::DisconnectFromVoice, them),
            mute: me.may_on(Power::MuteInVoice, them),
        }
    }
}

impl ClientHandle {
    /// Whether the server lets people host voice (`voice.host.v1`), as of the last
    /// connection: offer none of it otherwise.
    pub fn server_has_voice_host(&self) -> bool {
        self.shared.hosting.lock().offered
    }

    /// Whether every member of `workspace` may move people between its voice rooms.
    pub fn everyone_moves(&self, workspace: WorkspaceId) -> bool {
        let known = self.shared.hosting.lock();
        known.workspaces.get(&workspace).is_some_and(|w| w.1)
    }

    /// What you may do in `workspace`'s voice rooms with someone who stands at `them` there
    /// (`None`: not a member any more). For someone else than yourself.
    pub fn voice_powers(&self, workspace: WorkspaceId, them: Option<Level>) -> VoicePowers {
        let trying = self.shared.api.trying_out().standing_in(workspace);
        self.shared.hosting.powers(workspace, them, trying)
    }

    /// Why nobody can hear you in the call this device is in, whatever your mute button
    /// says: a moderator muted you, or you may not speak there now. Unmuting won't work
    /// until it's over, and then takes a press.
    pub fn microphone_held_back(&self) -> Option<HeldBack> {
        self.shared.voice.held_back()
    }

    /// Move `user`, who is in the voice room `from`, to `to`, another of its workspace.
    /// What became of it: anything but [`MoveOutcome::Moved`] and they're where they were.
    pub async fn move_in_voice(
        &self,
        user: UserId,
        from: ChannelId,
        to: ChannelId,
    ) -> Result<MoveOutcome, ClientError> {
        let path = format!("/v1/channels/{from}/voice/move");
        let body = MovePeopleRequest {
            to,
            user_ids: vec![user],
        };
        let api = &self.shared.api;
        let resp = api.send_json(Method::POST, &path, &body).await?;
        let became: MovePeopleResponse = resp.json().await.map_err(transport)?;
        let theirs = became.people.iter().find(|p| p.user_id == user);
        Ok(theirs.map_or(MoveOutcome::Unknown, |p| p.outcome))
    }

    /// End `user`'s place in the voice room `room`. They may come straight back.
    pub async fn disconnect_from_voice(
        &self,
        user: UserId,
        room: ChannelId,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/channels/{room}/voice/{user}");
        Ok(self.shared.api.send(Method::DELETE, &path).await?)
    }

    /// Mute `user` for everyone in `workspace`'s voice rooms for `minutes` (one of
    /// [`yapp_protocol::voice_host::VOICE_MUTE_MINUTES`]), from now.
    pub async fn mute_in_voice(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        minutes: u32,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/voice-mutes/{user}");
        let body = VoiceMuteRequest { minutes };
        let api = &self.shared.api;
        api.send_json(Method::PUT, &path, &body).await?;
        Ok(())
    }

    /// End [`Self::mute_in_voice`] early: they may unmute again.
    pub async fn unmute_in_voice(
        &self,
        workspace: WorkspaceId,
        user: UserId,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/voice-mutes/{user}");
        Ok(self.shared.api.send(Method::DELETE, &path).await?)
    }

    /// Whether every member of `workspace` may move people, not only moderators and up:
    /// for the owner and admins to say.
    pub async fn set_everyone_moves(
        &self,
        workspace: WorkspaceId,
        everyone_moves: bool,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/voice-settings");
        let body = VoiceSettingsRequest { everyone_moves };
        let api = &self.shared.api;
        api.send_json(Method::PUT, &path, &body).await?;
        self.refresh_workspaces().await
    }
}

/// What a connection would have said, for an app's tests with an offline client.
#[cfg(feature = "testing")]
impl ClientHandle {
    /// The server has voice hosting, you stand at `me` in `workspace`, and everyone there
    /// may move people or not.
    pub fn pretend_hosting(&self, workspace: WorkspaceId, me: Standing, everyone_moves: bool) {
        let mut known = self.shared.hosting.lock();
        known.offered = true;
        known.workspaces.insert(workspace, (me, everyone_moves));
    }

    /// Someone is in voice as `seat` says; your own is this device's.
    pub fn pretend_my_seat(&self, seat: VoiceStateDto) {
        let (voice, me) = (&self.shared.voice, self.shared.user.id);
        if seat.user_id == me {
            voice.set_here(Some(seat.channel_id));
        }
        voice.joined(me, seat);
    }

    /// The server is gone, and with it who sits where.
    pub fn pretend_server_away(&self) {
        use crate::client::ConnectionState;
        let offline = ConnectionState::Offline { retry_in_ms: 0 };
        self.shared.set_state(offline);
        self.shared.voice.forget();
    }

    /// It's back after a restart, with those in `seats` in their seats again so far.
    pub fn pretend_server_restarted(&self, seats: Vec<VoiceStateDto>) {
        (self.shared).set_state(crate::client::ConnectionState::Online);
        self.shared
            .voice
            .restarted_for_tests(self.shared.user.id, seats);
    }

    /// `by` moved you from one voice room to another.
    pub fn pretend_moved(&self, by: UserId, from: ChannelId, to: ChannelId) {
        self.shared.voice.moved(by, from, to);
        self.pretend_my_seat(VoiceStateDto {
            user_id: self.shared.user.id,
            channel_id: to,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        });
    }

    /// Your microphone isn't let into the room you're in, for `why`.
    pub fn pretend_held_back(&self, why: HeldBack) {
        if let Some(room) = self.shared.voice.here() {
            self.shared.voice.set_held_back(room, Some(why));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{Role, Switch, Switches};

    fn role(role: Role) -> Standing {
        Standing::before_roles(role)
    }

    /// Someone `me` in a workspace where everyone may move people, or not.
    fn hosting(me: Standing, everyone_moves: bool) -> (Hosting, WorkspaceId) {
        let (hosting, ws) = (Hosting::default(), WorkspaceId::new());
        let mut known = hosting.lock();
        known.offered = true;
        known.workspaces.insert(ws, (me, everyone_moves));
        drop(known);
        (hosting, ws)
    }

    const ALL: VoicePowers = VoicePowers {
        move_to: true,
        disconnect: true,
        mute: true,
    };
    const MOVES: VoicePowers = VoicePowers {
        move_to: true,
        disconnect: false,
        mute: false,
    };

    #[test]
    fn a_moderator_may_do_all_of_it_with_anyone_not_above_them() {
        let (hosting, ws) = hosting(role(Role::Moderator), false);
        let on = |them| hosting.powers(ws, them, None);
        assert_eq!(on(Some(Level::Member)), ALL);
        assert_eq!(on(Some(Level::Staff)), ALL);
        assert_eq!(on(None), ALL, "someone who left the workspace");
        assert_eq!(on(Some(Level::Admin)), VoicePowers::default());
    }

    #[test]
    fn a_member_only_moves_people_and_only_where_everyone_may() {
        let (open, ws) = hosting(role(Role::Member), true);
        assert_eq!(open.powers(ws, Some(Level::Member), None), MOVES);
        assert_eq!(
            open.powers(ws, Some(Level::Staff), None),
            VoicePowers::default()
        );
        let (closed, ws) = hosting(role(Role::Member), false);
        assert_eq!(
            closed.powers(ws, Some(Level::Member), None),
            VoicePowers::default()
        );
    }

    #[test]
    fn a_game_host_moves_people_and_does_nothing_else() {
        let moves = Switches::of(&[Switch::MovePeople]);
        let host = Standing::said(Role::Member, Level::Member, moves);
        let (hosting, ws) = hosting(host, false);
        assert_eq!(hosting.powers(ws, Some(Level::Member), None), MOVES);
        let above = hosting.powers(ws, Some(Level::Staff), None);
        assert_eq!(above, VoicePowers::default());
    }

    #[test]
    fn a_role_tried_out_decides_instead_of_your_own() {
        let (hosting, ws) = hosting(role(Role::Owner), true);
        let moves = Switches::of(&[Switch::MovePeople]);
        let host = Standing::said(Role::Member, Level::Member, moves);
        let member = Some(Level::Member);
        assert_eq!(hosting.powers(ws, member, None), ALL);
        assert_eq!(hosting.powers(ws, member, Some(host)), MOVES);
        let nobody = Standing::said(Role::Member, Level::Member, Switches::NONE);
        let none = hosting.powers(ws, member, Some(nobody));
        assert_eq!(none, VoicePowers::default());
    }

    #[test]
    fn nothing_is_offered_on_a_server_without_it_or_a_workspace_not_known() {
        let (hosting, ws) = hosting(role(Role::Owner), true);
        let member = Some(Level::Member);
        assert_eq!(
            hosting.powers(WorkspaceId::new(), member, None),
            VoicePowers::default()
        );
        hosting.server_has(false);
        assert_eq!(hosting.powers(ws, member, None), VoicePowers::default());
    }

    #[test]
    fn a_microphone_that_may_be_sent_isnt_held_back() {
        let share = MediaSource::ScreenShare;
        let all = [MediaSource::Microphone, share];
        assert_eq!(HeldBack::from_rights(&all, None, None), None);
        let why = HeldBack::from_rights(&[share], Some(HeldBackBy::Mute), None);
        assert_eq!(why.map(|w| w.by), Some(HeldBackBy::Mute));
        let nameless = HeldBack::from_rights(&[], None, None);
        assert_eq!(nameless.map(|w| w.by), Some(HeldBackBy::Unknown));
    }
}
