//! Keeping the peace from the client (beta slice 5b, `moderation.v1`): what the server
//! says about slow mode, lockdowns and your own time-outs, kept in memory from the
//! workspace list and the live frames, so the app can show them without asking; and
//! the moderators' calls. The server enforces all of it: this only shows it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, Power, Standing, UserId, WorkspaceId};
use yapp_protocol::http::ListWorkspacesResponse;
use yapp_protocol::peace::{
    LOCKDOWN_SLOW_MODE_S, LockdownDto, LockdownRequest, SetSlowModeRequest, TimeOutRequest,
    TimeoutDto, TimeoutsResponse,
};

use crate::client::{ClientEvent, ClientHandle};
use crate::error::ClientError;

/// What the server last said, per workspace and channel.
#[derive(Default)]
pub(crate) struct Peace(Mutex<Known>);

#[derive(Default)]
struct Known {
    /// Where you stand in each workspace: those who may set slow mode are exempt from it.
    standings: HashMap<WorkspaceId, Standing>,
    lockdowns: HashMap<WorkspaceId, LockdownDto>,
    timed_out: HashMap<WorkspaceId, OffsetDateTime>,
    /// Each channel's own slow mode, and its workspace.
    channels: HashMap<ChannelId, (WorkspaceId, u32)>,
    /// When you may post in a slow channel again.
    next_post: HashMap<ChannelId, Instant>,
}

impl Known {
    /// Seconds between your posts in `channel`: its slow mode, at least 30 during a
    /// lockdown; none if you may set it.
    fn slow_mode(&self, channel: ChannelId) -> u32 {
        let Some(&(ws, own)) = self.channels.get(&channel) else {
            return 0;
        };
        if self
            .standings
            .get(&ws)
            .is_some_and(|me| me.may(Power::SetSlowMode))
        {
            return 0;
        }
        match self.lockdowns.contains_key(&ws) {
            true => own.max(LOCKDOWN_SLOW_MODE_S),
            false => own,
        }
    }
}

impl Peace {
    fn lock(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take what the workspace list says. Returns the workspaces whose lockdown or
    /// time-out changed.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) -> Vec<WorkspaceId> {
        let mut known = self.lock();
        let mut changed = Vec::new();
        let listed: Vec<WorkspaceId> = dir.workspaces.iter().map(|w| w.id).collect();
        known.standings.clear();
        known.channels.clear();
        for ws in &dir.workspaces {
            known.standings.insert(ws.id, ws.my_standing());
            for ch in &ws.channels {
                known.channels.insert(ch.id, (ws.id, ch.slow_mode_s));
            }
            let lockdown = ws.lockdown.clone();
            if known.lockdowns.get(&ws.id) != lockdown.as_ref() {
                changed.push(ws.id);
            }
            match lockdown {
                Some(l) => known.lockdowns.insert(ws.id, l),
                None => known.lockdowns.remove(&ws.id),
            };
            if known.timed_out.get(&ws.id) != ws.timed_out_until.as_ref() {
                changed.push(ws.id);
            }
            match ws.timed_out_until {
                Some(until) => known.timed_out.insert(ws.id, until),
                None => known.timed_out.remove(&ws.id),
            };
        }
        known.lockdowns.retain(|ws, _| listed.contains(ws));
        known.timed_out.retain(|ws, _| listed.contains(ws));
        changed.dedup();
        changed
    }

    /// A lockdown of `ws` started or was lifted (`workspace.lockdown`).
    pub(crate) fn set_lockdown(&self, ws: WorkspaceId, lockdown: Option<LockdownDto>) {
        let mut known = self.lock();
        match lockdown {
            Some(l) => known.lockdowns.insert(ws, l),
            None => known.lockdowns.remove(&ws),
        };
    }

    /// You were timed out in `ws` until then, or no longer (`moderation.you`).
    pub(crate) fn set_timed_out(&self, ws: WorkspaceId, until: Option<OffsetDateTime>) {
        let mut known = self.lock();
        match until {
            Some(until) => known.timed_out.insert(ws, until),
            None => known.timed_out.remove(&ws),
        };
    }

    /// You posted in `channel` at `now`: under slow mode, the next post waits.
    pub(crate) fn posted(&self, channel: ChannelId, now: Instant) {
        let mut known = self.lock();
        let slow = known.slow_mode(channel);
        if slow > 0 {
            known
                .next_post
                .insert(channel, now + Duration::from_secs(u64::from(slow)));
        }
    }

    /// The server said to wait `retry_after_s` before posting in `channel` again: it
    /// knows best.
    pub(crate) fn told_to_wait(&self, channel: ChannelId, now: Instant, retry_after_s: u64) {
        self.lock()
            .next_post
            .insert(channel, now + Duration::from_secs(retry_after_s));
    }

    fn wait(&self, channel: ChannelId, now: Instant) -> Option<Duration> {
        let known = self.lock();
        if known.slow_mode(channel) == 0 {
            return None;
        }
        known
            .next_post
            .get(&channel)
            .and_then(|at| at.checked_duration_since(now))
            .filter(|d| !d.is_zero())
    }
}

impl ClientHandle {
    /// Seconds between your posts in `channel` (its slow mode, at least 30 during a
    /// lockdown), as of the last workspace list; 0 when off, or when you may set it.
    pub fn slow_mode(&self, channel: ChannelId) -> u32 {
        self.shared.peace.lock().slow_mode(channel)
    }

    /// `channel`'s own slow mode in seconds, as its settings show it (0: off), whoever
    /// you are; not raised by a lockdown.
    pub fn channel_slow_mode(&self, channel: ChannelId) -> u32 {
        self.shared
            .peace
            .lock()
            .channels
            .get(&channel)
            .map_or(0, |&(_, own)| own)
    }

    /// How long until you may post in `channel` again under slow mode; `None` now.
    pub fn slow_mode_wait(&self, channel: ChannelId) -> Option<Duration> {
        self.shared.peace.wait(channel, Instant::now())
    }

    /// The lockdown of `workspace`, if one is going on.
    pub fn lockdown(&self, workspace: WorkspaceId) -> Option<LockdownDto> {
        self.shared.peace.lock().lockdowns.get(&workspace).cloned()
    }

    /// Until when you are timed out in `workspace`, if you are now.
    pub fn timed_out_until(&self, workspace: WorkspaceId) -> Option<OffsetDateTime> {
        let until = *self.shared.peace.lock().timed_out.get(&workspace)?;
        (until > OffsetDateTime::now_utc()).then_some(until)
    }

    /// Pretend you're timed out in `workspace`, where `channel` is, for an hour, for an
    /// app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_timed_out(&self, workspace: WorkspaceId, channel: ChannelId) {
        let until = OffsetDateTime::now_utc() + time::Duration::hours(1);
        let mut known = self.shared.peace.lock();
        known.channels.insert(channel, (workspace, 0));
        known.timed_out.insert(workspace, until);
    }

    /// [`Self::timed_out_until`] the workspace `channel` is in.
    pub fn timed_out_in(&self, channel: ChannelId) -> Option<OffsetDateTime> {
        let ws = self.shared.peace.lock().channels.get(&channel)?.0;
        self.timed_out_until(ws)
    }

    /// Set `channel`'s slow mode to `seconds` (0 is off; 5 s to 6 h). Those with the
    /// power to set it: moderators, admins and the owner.
    pub async fn set_slow_mode(&self, channel: ChannelId, seconds: u32) -> Result<(), ClientError> {
        let path = format!("/v1/channels/{channel}/slow-mode");
        let body = SetSlowModeRequest { seconds };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, &path, &body)
            .await?;
        self.refresh_workspaces().await
    }

    /// Time `user` out in `workspace` for `minutes` (5 minutes to a week).
    pub async fn time_out(
        &self,
        workspace: WorkspaceId,
        user: UserId,
        minutes: u32,
        reason: &str,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/timeouts/{user}");
        let body = TimeOutRequest {
            minutes,
            reason: reason.into(),
        };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, &path, &body)
            .await?;
        Ok(())
    }

    /// Lift `user`'s time-out in `workspace` early.
    pub async fn lift_timeout(
        &self,
        workspace: WorkspaceId,
        user: UserId,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/timeouts/{user}");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }

    /// Time-outs going on in `workspace`, ending soonest first (moderators).
    pub async fn timeouts(&self, workspace: WorkspaceId) -> Result<Vec<TimeoutDto>, ClientError> {
        let r: TimeoutsResponse = self
            .shared
            .api
            .get_json(&format!("/v1/workspaces/{workspace}/timeouts"))
            .await?;
        Ok(r.timeouts)
    }

    /// Lock `workspace` down: pause every invite, make the last hour's joiners
    /// read-only, slow every channel to at least 30 s.
    pub async fn start_lockdown(
        &self,
        workspace: WorkspaceId,
        reason: &str,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/lockdown");
        let body = LockdownRequest {
            reason: reason.into(),
        };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, &path, &body)
            .await?;
        self.refresh_workspaces().await
    }

    /// Lift `workspace`'s lockdown.
    pub async fn lift_lockdown(&self, workspace: WorkspaceId) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/lockdown");
        self.shared.api.send(reqwest::Method::DELETE, &path).await?;
        self.refresh_workspaces().await
    }
}

/// Tell the app that `workspace`'s lockdown or your time-out there changed.
pub(crate) fn changed(
    events: &tokio::sync::broadcast::Sender<ClientEvent>,
    workspace: WorkspaceId,
) {
    let _ = events.send(ClientEvent::PeaceChanged {
        workspace_id: workspace,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{ChannelKind, ChannelMedium, Level, Role, Seq, Switch};
    use yapp_protocol::http::{ChannelDto, WorkspaceDto};

    fn dir(role: Role, slow: u32, lockdown: bool) -> (ListWorkspacesResponse, ChannelId) {
        let ws = WorkspaceId::new();
        let ch = ChannelId::new();
        let channel = ChannelDto {
            id: ch,
            workspace_id: ws,
            name: "general".into(),
            kind: ChannelKind::Public,
            medium: ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: false,
            muted_until: None,
            slow_mode_s: slow,
            room: None,
            access: Default::default(),
            repository: None,
        };
        let workspace = WorkspaceDto {
            id: ws,
            name: "A".into(),
            role,
            channels: vec![channel],
            sign_up_allowed: false,
            lockdown: lockdown.then(|| LockdownDto {
                since: OffsetDateTime::UNIX_EPOCH,
                reason: String::new(),
            }),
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
        };
        let list = ListWorkspacesResponse {
            workspaces: vec![workspace],
            direct: Vec::new(),
        };
        (list, ch)
    }

    #[test]
    fn a_post_in_a_slow_channel_waits_and_a_moderator_never_does() {
        let now = Instant::now();
        let peace = Peace::default();
        let (list, ch) = dir(Role::Member, 10, false);
        peace.take_directory(&list);
        assert_eq!(peace.wait(ch, now), None, "nothing posted yet");
        peace.posted(ch, now);
        assert_eq!(peace.wait(ch, now), Some(Duration::from_secs(10)));
        assert_eq!(peace.wait(ch, now + Duration::from_secs(10)), None);
        // The server knows better.
        peace.told_to_wait(ch, now, 4);
        assert_eq!(peace.wait(ch, now), Some(Duration::from_secs(4)));

        let (list, ch) = dir(Role::Moderator, 10, true);
        peace.take_directory(&list);
        peace.posted(ch, now);
        assert_eq!(peace.wait(ch, now), None);
    }

    #[test]
    fn a_role_that_sets_slow_mode_is_exempt_from_it_too() {
        let peace = Peace::default();
        let (mut list, ch) = dir(Role::Member, 10, false);
        let said = |switches| {
            Some(yapp_protocol::roles::StandingDto {
                level: Level::Staff,
                switches,
                roles: Vec::new(),
            })
        };
        list.workspaces[0].standing = said(vec![Switch::SlowDown]);
        peace.take_directory(&list);
        assert_eq!(peace.lock().slow_mode(ch), 0);
        list.workspaces[0].role = Role::Moderator;
        list.workspaces[0].standing = said(vec![Switch::TimeOut]);
        peace.take_directory(&list);
        let slowed = peace.lock().slow_mode(ch);
        assert_eq!(slowed, 10, "a moderator whose role no longer sets it");
    }

    #[test]
    fn a_lockdown_slows_every_channel_to_at_least_30_s() {
        let peace = Peace::default();
        let (list, ch) = dir(Role::Member, 0, true);
        peace.take_directory(&list);
        assert_eq!(peace.lock().slow_mode(ch), 30);
        let (list, ch) = dir(Role::Member, 600, true);
        peace.take_directory(&list);
        assert_eq!(peace.lock().slow_mode(ch), 600);
    }
}
