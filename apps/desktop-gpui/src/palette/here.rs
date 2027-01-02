//! What decides which actions make sense now.

use gpui::{App, Context};
use yapp_client_core::composer::sources::{Builtin, PLAY_GAME, START_PRIVATE_ROOM, START_ROOM};
use yapp_domain::{Power, UserId};
use yapp_protocol::share::ShareSlot;

use crate::camera::CameraAction;
use crate::share::{ShareAction, share_action};
use crate::shell::Shell;

/// Someone in your call to talk aside to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToAside {
    pub user: UserId,
    pub name: String,
    /// What their menu calls it.
    pub label: String,
}

/// Where you are, as far as actions care.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Here {
    /// You're in voice.
    pub in_voice: bool,
    /// Your call has sounds to play, and you may.
    pub sounds: bool,
    /// Your call is up, this device can share, and your role may there.
    pub may_share: bool,
    pub sharing: bool,
    /// You share one, and could share another beside it now.
    pub may_share_another: bool,
    /// Whether the first and the second share could show something else now.
    pub may_switch: [bool; 2],
    /// The second of two is on, or on its way.
    pub sharing_second: bool,
    /// A terminal of yours could be shared in your call from this app.
    pub terminal: bool,
    /// The sound of a program may be shared alone in your call, and one of yours is.
    pub only_sound: bool,
    pub sharing_only_sound: bool,
    /// Someone else shares one you don't hear now, and you hear one.
    pub more_to_hear: bool,
    pub listening: bool,
    /// The server has a game, and this app a window for it.
    pub games: bool,
    /// The open channel's field can ask an agent of yours.
    pub agents: bool,
    /// The server can stop all of your agents at once.
    pub stops_agents: bool,
    /// And you may stop everyone's in the workspace on screen.
    pub stops_agents_here: bool,
    /// You may add a bot's panel to the open channel.
    pub panels: bool,
    /// Someone's share or camera is large (`watch_and_talk.rs`).
    pub watching: bool,
    /// You may make a voice room in the workspace on screen.
    pub rooms: bool,
    /// You may invite people to it.
    pub invites: bool,
    /// This app offers a camera of yours.
    pub camera: bool,
    /// What the camera's button does now, in your call.
    pub camera_now: Option<CameraAction>,
    /// A terminal of yours asks, is shared or is being stopped.
    pub terminal_runs: bool,
    /// The call you're in is open on screen.
    pub call_open: bool,
    /// A tile of your call could be popped out now, and one is out.
    pub can_pop_out: bool,
    pub popped_out: bool,
    /// You put the call's picture away, and it could be in the corner now.
    pub call_put_away: bool,
    /// Those in your call you could talk aside to, too, and whether you've chosen anyone.
    pub to_aside: Vec<ToAside>,
    pub talking_aside: bool,
    /// This app takes a picture of part of the screen.
    pub capture: bool,
    /// What the server has.
    pub friends: bool,
    pub requests: bool,
    pub activity: bool,
    pub events: bool,
    /// The server has docs.
    pub docs: bool,
    pub threads: bool,
    pub reminders: bool,
    pub sentences: bool,
    /// A new version waits for a restart, and nothing holds the restart up.
    pub restart: bool,
    /// The composer's own actions that work where you write.
    pub in_composer: Vec<Builtin>,
}

impl Shell {
    /// Where you are now, for every list of actions there is; `in_composer` is what the
    /// composer offers. All of it is written out here, so that a new field can't be left out.
    pub(crate) fn here(&self, in_composer: &[Builtin], cx: &App) -> Here {
        let client = &self.client;
        let workspace = self.workspace_and_standing();
        let share = share_action(client);
        // Starting a room or a game is the app's own action already.
        let own =
            |builtin: &&Builtin| ![START_ROOM, START_PRIVATE_ROOM, PLAY_GAME].contains(*builtin);
        let community = self.channel.and_then(|channel| self.workspace_of(channel));
        Here {
            in_voice: client.my_voice_channel().is_some(),
            sounds: client.call_sounds().is_some() && client.microphone_held_back().is_none(),
            may_share: matches!(
                share,
                Some(ShareAction::SystemPicker | ShareAction::OurPicker)
            ),
            sharing: client.your_share(ShareSlot::First).target().is_some(),
            may_share_another: self.may_share_another(),
            may_switch: ShareSlot::BOTH.map(|slot| self.may_switch(slot)),
            sharing_second: client.your_share(ShareSlot::Second).target().is_some(),
            terminal: crate::terminal_start::offered(client, cx),
            only_sound: crate::only_sound::offered(client) && self.call_is_connected(),
            sharing_only_sound: self.shares_only_sound(),
            more_to_hear: self.sharers().iter().any(|sharer| !sharer.heard),
            listening: self.sharers().iter().any(|sharer| sharer.heard),
            games: crate::games::offered(client, community, cx),
            agents: self.offers_ai(),
            stops_agents: self.can_stop_agents(),
            stops_agents_here: workspace.is_some_and(|(ws, _)| self.may_stop_agents_in(ws)),
            panels: self.channel.is_some_and(|ch| self.manages_panels(ch)),
            watching: self.watching_large(),
            rooms: workspace.is_some_and(|(ws, _)| client.may_start_rooms(ws)),
            invites: workspace.is_some_and(|(_, me)| me.may(Power::ManageInvites)),
            camera: self.camera_offered(),
            camera_now: self.camera_action(crate::camera::camera_shown()),
            terminal_runs: self.terminal_runs(),
            call_open: self.call_in_view(),
            can_pop_out: self.next_to_pop_out().is_some(),
            popped_out: self.any_popped_out(),
            call_put_away: self.call_picture_is_away(),
            to_aside: self.to_aside(),
            talking_aside: self.talks_aside(),
            capture: crate::quick_capture::available(cx),
            friends: client.server_has_friends(),
            requests: client.server_has_dm_requests(),
            activity: client.server_has_inbox(),
            events: client.server_has_events(),
            docs: client.server_has_docs(),
            threads: client.server_has_threads(),
            reminders: client.server_has_reminders(),
            sentences: client.server_has_profile_extras(),
            restart: crate::updates::restart_waits(cx)
                && !self.signing_out
                && !self.restart_has_to_wait(),
            in_composer: in_composer.iter().filter(own).copied().collect(),
        }
    }

    /// Before each draw: what the open search offers fits what's true now. A camera or a
    /// terminal may end while it's open.
    pub(crate) fn settle_search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = self.search_overlay() else {
            return;
        };
        let in_composer = search.read(cx).here().in_composer.clone();
        let here = self.here(&in_composer, cx);
        search.update(cx, |search, cx| search.offer(here, cx));
    }
}
