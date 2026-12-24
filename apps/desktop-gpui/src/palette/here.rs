//! What decides which actions make sense now.

use gpui::App;
use yapp_client_core::ClientHandle;
use yapp_client_core::composer::sources::Builtin;
use yapp_domain::{Power, Standing, WorkspaceId};

use crate::camera::CameraAction;
use crate::share::{ShareAction, share_action};

/// Where you are, as far as actions care.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Here {
    /// You're in voice.
    pub in_voice: bool,
    /// Your call is up, this device can share, and your role may there.
    pub may_share: bool,
    pub sharing: bool,
    /// A terminal of yours could be shared in your call from this app.
    pub terminal: bool,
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
    /// This app takes a picture of part of the screen.
    pub capture: bool,
    /// What the server has.
    pub friends: bool,
    pub requests: bool,
    pub activity: bool,
    pub events: bool,
    pub threads: bool,
    pub reminders: bool,
    pub sentences: bool,
    /// A new version waits for a restart, and nothing holds the restart up.
    pub restart: bool,
    /// The composer's own actions that work where you write.
    pub in_composer: Vec<Builtin>,
}

impl Here {
    /// Asked each time a list is made: you may join or leave a call while it's open.
    /// `workspace` is the one on screen and where you stand there, and `in_composer` what
    /// the composer offers. What only the shell knows of your call is its own to add.
    pub fn now(
        client: &ClientHandle,
        workspace: Option<(WorkspaceId, Standing)>,
        in_composer: &[Builtin],
        cx: &App,
    ) -> Here {
        let share = share_action(client);
        Here {
            in_voice: client.my_voice_channel().is_some(),
            may_share: matches!(
                share,
                Some(ShareAction::SystemPicker | ShareAction::OurPicker)
            ),
            sharing: share == Some(ShareAction::Stop),
            terminal: crate::terminal_start::offered(client, cx),
            watching: false,
            camera_now: None,
            terminal_runs: false,
            call_open: false,
            rooms: workspace.is_some_and(|(ws, _)| client.may_start_rooms(ws)),
            invites: workspace.is_some_and(|(_, me)| me.may(Power::ManageInvites)),
            camera: crate::camera::camera_shown() && client.has_camera(),
            capture: crate::quick_capture::available(cx),
            friends: client.server_has_friends(),
            requests: client.server_has_dm_requests(),
            activity: client.server_has_inbox(),
            events: client.server_has_events(),
            threads: client.server_has_threads(),
            reminders: client.server_has_reminders(),
            sentences: client.server_has_profile_extras(),
            restart: crate::updates::restart_waits(cx)
                && crate::updates::restart_blocked(client.call_state(), &client.screen_share())
                    .is_none(),
            in_composer: in_composer.to_vec(),
        }
    }
}
