//! For tests of an app's views: a call going on without a server or an engine.

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::{mpsc, oneshot};

use super::aside::{self, AsideError, AsideWay, AsideWord, TalkingAside};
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
            asides_wait: false,
            choosing: None,
            aside_held: false,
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

/// Whoever chose, waiting to hear how it went.
type Reply = oneshot::Sender<Result<(), AsideError>>;

/// Stands in for the driver of a call: it does what the app asked for its camera and its
/// share, but only when told to, as one that has something else to do first.
pub struct PretendCall {
    client: ClientHandle,
    commands: mpsc::UnboundedReceiver<CallCommand>,
    /// What the camera is on for, if it is.
    camera: Option<CameraAsk>,
    /// Whom you choose to talk aside to waits for an answer, and here it does.
    asides_wait: bool,
    choosing: Option<(BTreeSet<UserId>, Reply)>,
    /// You hold the key, and had chosen someone by then.
    aside_held: bool,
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
        // As the real one, all of it ends with your seat, and as you sign out.
        // A key still down is, in the next call too.
        let to = self.client.talking_aside().map(|yours| yours.to);
        if self.client.voice_here().is_none() || self.aside_held && to.is_none() {
            self.show_aside(None);
        }
        if (self.camera.as_ref()).is_some_and(|ask| !is_wanted(&sh, ask)) {
            self.camera = None;
            sh.calls.set_camera(YourCamera::Stopped(CameraStop::Left));
        }
        let _ = sh.events.send(ClientEvent::CameraChanged);
        self.camera.is_some()
    }

    /// Whom you choose to talk aside to is agreed to only with [`Self::answer_aside`].
    pub fn hold_asides_up(&mut self) {
        self.asides_wait = true;
    }

    /// The server agrees to those you chose last, or says `no`.
    pub fn answer_aside(&mut self, no: Option<AsideError>) {
        self.asides_wait = false;
        let Some((to, reply)) = self.choosing.take() else {
            return;
        };
        match no {
            Some(no) => {
                let _ = reply.send(Err(no));
            }
            None => self.aside(AsideWord::Choose(to, reply)),
        }
    }

    /// Whether the app says that you hold the key for talking aside.
    pub fn holds_aside(&self) -> bool {
        self.client.shared.calls.aside_key.now().is_down()
    }

    /// As a server that agrees to everyone, and an engine that's ready at once.
    fn aside(&mut self, word: AsideWord) {
        let now = self.client.talking_aside();
        let mut to = now.map(|now| now.to).filter(|to| !to.is_empty());
        let mut answered = None;
        match word {
            AsideWord::Choose(chosen, reply) if self.asides_wait => {
                if let Some((_, before)) = self.choosing.replace((chosen, reply)) {
                    let _ = before.send(Err(AsideError::Replaced));
                }
            }
            AsideWord::Choose(chosen, reply) => {
                to = Some(chosen.into_iter().collect());
                answered = Some(reply);
            }
            AsideWord::End => to = None,
            AsideWord::Key => {
                let chose = to.is_some() || self.choosing.is_some();
                self.aside_held = self.holds_aside() && chose;
            }
        }
        self.show_aside(to);
        if let Some(reply) = answered {
            let _ = reply.send(Ok(()));
        }
    }

    fn show_aside(&self, to: Option<Vec<UserId>>) {
        let held = self.aside_held;
        let is_there = self.client.voice_here().is_some() && (to.is_some() || held);
        let yours = is_there.then(|| TalkingAside {
            way: match (&to, held) {
                (None, _) => AsideWay::Off,
                (_, true) => AsideWay::Open,
                (_, false) => AsideWay::Ready,
            },
            to: to.unwrap_or_default(),
            held,
            refused: None,
        });
        self.client.pretend_talking_aside(yours);
    }
}
