//! For tests of an app's views: a call going on without a server or an engine.

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::mpsc;

use super::camera_ask::is_wanted;
use super::{
    CallCommand, CallEngine, CallState, CameraAsk, CameraError, CameraSetup, CameraStop,
    ChosenCamera, MicrophoneState, PreviewOf, PreviewSize, ScreenShare, ShareError, ShareFrame,
    ShareStarted, ShareStop, ShareTarget, YourCamera, microphone,
};
use crate::client::{ClientEvent, ClientHandle};

impl ClientHandle {
    /// This app's engine is `engine`, and the server carries cameras. Calls still go
    /// nowhere: what an engine does outside a call works, and [`PretendCall`] is asked for
    /// your camera in one.
    pub fn pretend_engine(&self, engine: Arc<dyn CallEngine>) -> PretendCall {
        let commands = self.shared.calls.set_engine(engine);
        self.shared.server_camera.store(true, Ordering::Relaxed);
        PretendCall {
            client: self.clone(),
            commands,
            camera: None,
            shares_started: 0,
        }
    }

    /// The size your own share is drawn at for you, as the app last said it
    /// ([`Self::show_your_share`]); none while it isn't shown.
    pub fn your_share_preview(&self) -> Option<PreviewSize> {
        self.shared.calls.preview()
    }

    /// This device knows `people` by name, as if the server had told of them.
    pub async fn pretend_people(&self, people: Vec<UserDto>) -> crate::error::Result<()> {
        for person in people {
            self.shared.cache.store_user(person).await?;
        }
        Ok(())
    }

    /// You are in `channel`'s call on this device with those in `seats` (yours among
    /// them), every camera there received, and yours `camera`.
    pub fn pretend_in_call(
        &self,
        channel: ChannelId,
        seats: Vec<VoiceStateDto>,
        camera: YourCamera,
    ) {
        let me = self.user_id();
        let cameras = (seats.iter().filter(|s| s.camera && s.user_id != me))
            .map(|s| s.user_id)
            .collect();
        let ticket = self.shared.voice.begin_join_as(channel, false);
        self.shared
            .voice
            .joined_room(me, channel, seats, None, ticket);
        let calls = &self.shared.calls;
        calls.set_state(CallState::Connected);
        calls.set_received_cameras(cameras);
        calls.set_camera(camera);
    }

    /// The cameras of `users` are the ones received now, as [`Self::pretend_in_call`] has
    /// them at first. For where a driver runs beside the made-up call (the picture tool),
    /// which takes them for unwanted with no call of its own.
    pub fn pretend_cameras_received(&self, users: impl IntoIterator<Item = UserId>) {
        let users = users.into_iter().collect();
        self.shared.calls.set_received_cameras(users);
    }

    /// `user` declined the call you're in in `channel`.
    pub fn pretend_declined(&self, channel: ChannelId, user: UserId) {
        crate::declines::declined(&self.shared, channel, user);
    }

    /// The connection of the call you're in is `state` now.
    pub fn pretend_call_state(&self, state: CallState) {
        self.shared.calls.set_state(state);
    }

    /// Your microphone in the call you're in is `state` now.
    pub fn pretend_microphone(&self, state: MicrophoneState) {
        microphone::set(&self.shared, state);
    }

    /// What a preview's picture would show now, for one made up in a test.
    pub fn pretend_preview_of(&self) -> PreviewOf {
        let camera = ChosenCamera {
            id: "pretend".into(),
            name: "Pretend".into(),
        };
        super::camera_preview::showing(&self.shared, camera)
    }

    /// You left the call.
    pub fn pretend_left_call(&self) {
        self.shared.voice.leave_here(self.user_id());
        self.shared.calls.set_state(CallState::Idle);
    }

    /// The next picture of `user`'s camera (yours included) is `frame`.
    pub fn pretend_camera_frame(&self, user: UserId, frame: ShareFrame) {
        let frames = &self.shared.calls.camera_frames;
        let watch = frames.open(user);
        frames.put(user, watch, frame);
    }

    /// Your share got as far as `share`, which isn't on.
    pub fn pretend_share(&self, share: ScreenShare) {
        self.shared.calls.set_share(share, ShareStarted::default());
        let _ = self.shared.events.send(ClientEvent::ShareChanged);
    }

    /// You share `target`, which captures of this app what `started` says.
    pub fn pretend_sharing(&self, target: ShareTarget, started: ShareStarted) {
        self.shared
            .calls
            .set_share(ScreenShare::On(target), started);
        let _ = self.shared.events.send(ClientEvent::ShareChanged);
    }

    /// Whose cameras the call you're in ([`Self::pretend_in_call`]) would receive, and at
    /// what size, from how the app says it draws them now: what a real call asks the
    /// media server for. Nobody has spoken.
    pub fn pretend_cameras_asked(&self) -> std::collections::HashMap<UserId, super::TileSize> {
        let sh = &self.shared;
        let Some(room) = sh.voice.here() else {
            return Default::default();
        };
        super::camera::to_receive(
            &sh.voice.in_channel(room),
            sh.user.id,
            sh.calls.camera_view(),
            &sh.calls.cameras_apart(),
            &[],
            |user| sh.blocks.contains(user),
        )
    }

    /// The next picture of `user`'s share is `frame`.
    pub fn pretend_share_frame(&self, user: UserId, frame: ShareFrame) {
        let frames = &self.shared.calls.frames;
        let watch = frames.open(user);
        frames.put(user, watch, frame);
    }
}

/// Stands in for the driver of a call: it does what the app asked for its camera and its
/// share, but only when told to, as one that has something else to do first.
pub struct PretendCall {
    client: ClientHandle,
    commands: mpsc::UnboundedReceiver<CallCommand>,
    /// What the camera is on for, if it is.
    camera: Option<CameraAsk>,
    /// How many shares it was asked to start.
    shares_started: usize,
}

impl PretendCall {
    /// What your camera is on as, if it is.
    pub fn camera(&self) -> Option<&CameraSetup> {
        self.camera.as_ref().map(|ask| &ask.setup)
    }

    /// How many times it was asked to start a share, and so to capture, until the last
    /// [`Self::catch_up`].
    pub fn shares_started(&self) -> usize {
        self.shares_started
    }

    /// Do what was asked until now. Returns whether your camera is on then.
    pub fn catch_up(&mut self) -> bool {
        let sh = self.client.shared.clone();
        while let Ok(command) = self.commands.try_recv() {
            match command {
                CallCommand::CameraOn(ask, reply) if is_wanted(&sh, &ask) => {
                    self.camera = Some(ask);
                    sh.calls.set_camera(YourCamera::On);
                    let _ = reply.send(Ok(()));
                }
                CallCommand::CameraOn(_, reply) => {
                    let off = YourCamera::Stopped(CameraStop::You);
                    sh.calls.settle_camera_ask(off);
                    let _ = reply.send(Err(CameraError::Stopped));
                }
                CallCommand::CameraOff(reply) => {
                    self.camera = None;
                    sh.calls.set_camera(YourCamera::Stopped(CameraStop::You));
                    let _ = reply.send(());
                }
                CallCommand::Start(ask, reply) if sh.calls.wants_share(&ask) => {
                    self.shares_started += 1;
                    let started = ShareStarted::default();
                    self.client.pretend_sharing(ask.target, started);
                    let _ = reply.send(Ok(()));
                }
                CallCommand::Start(_, reply) => {
                    let _ = reply.send(Err(ShareError::Stopped));
                }
                CallCommand::Stop(reply) => {
                    if sh.calls.share().target().is_some() {
                        (self.client).pretend_share(ScreenShare::Stopped(ShareStop::You));
                    }
                    let _ = reply.send(());
                }
                _ => {}
            }
        }
        // As the real one, it ends with your seat, and as you sign out.
        if (self.camera.as_ref()).is_some_and(|ask| !is_wanted(&sh, ask)) {
            self.camera = None;
            sh.calls.set_camera(YourCamera::Stopped(CameraStop::Left));
        }
        let _ = sh.events.send(ClientEvent::CameraChanged);
        self.camera.is_some()
    }
}
