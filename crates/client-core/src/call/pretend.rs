//! For tests of an app's views: a call going on without a server or an engine.

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::mpsc;

use super::aside::{self, AsideWay, AsideWord, TalkingAside};
use super::camera_ask::is_wanted;
use super::{
    CallCommand, CallEngine, CallState, CameraAsk, CameraError, CameraSetup, CameraStop,
    ChosenCamera, MicrophoneState, PreviewOf, ScreenShare, ShareError, ShareFrame, ShareStarted,
    ShareStop, ShareTarget, YourCamera, microphone,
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
        }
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

    /// The server has side talk, or not, and this app speaks it.
    pub fn pretend_server_has_asides(&self, has: bool) {
        let calls = &self.shared.calls;
        calls.server_asides.store(has, Ordering::Relaxed);
    }

    /// You talk aside as `yours` says, or to nobody.
    pub fn pretend_talking_aside(&self, yours: Option<TalkingAside>) {
        aside::show(&self.shared, |shown| {
            std::mem::replace(&mut shown.yours, yours.clone()) != yours
        });
    }

    /// Those in your call you should hear and can't are `unheard`.
    pub fn pretend_unheard(&self, unheard: Vec<UserId>) {
        aside::show(&self.shared, |shown| {
            std::mem::replace(&mut shown.unheard, unheard.clone()) != unheard
        });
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
}

impl PretendCall {
    /// What your camera is on as, if it is.
    pub fn camera(&self) -> Option<&CameraSetup> {
        self.camera.as_ref().map(|ask| &ask.setup)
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
                CallCommand::Aside(word) => self.aside(word),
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

    /// As a server that agrees to everyone, and an engine that's ready at once.
    fn aside(&self, word: AsideWord) {
        let held = self.client.shared.calls.aside_key.now().is_down();
        let now = self.client.talking_aside();
        let to = match word {
            AsideWord::Choose(to, reply) => {
                let _ = reply.send(Ok(()));
                Some(to.into_iter().collect())
            }
            AsideWord::End => None,
            AsideWord::Key => now.map(|now| now.to),
        };
        self.client.pretend_talking_aside(to.map(|to| TalkingAside {
            to,
            held,
            way: match held {
                true => AsideWay::Open,
                false => AsideWay::Ready,
            },
            refused: None,
        }));
    }
}
