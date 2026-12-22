//! The driver's part in camera ([`crate::call::camera`]): your camera told to the server,
//! then published, then followed; others' cameras received as the app draws them.

use std::collections::HashMap;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::Instant;

use super::{Driver, FromCall, Live, SHARE_STOP_TIMEOUT, answer_of};
use crate::api::ApiError;
use crate::call::announce::Refusal;
use crate::call::camera::to_receive;
use crate::call::camera_settings::settings;
use crate::call::{
    BoxFuture, CallError, CameraError, CameraStop, CameraView, ShareFrames, ShareStop, YourCamera,
};
use crate::call::{camera_preview, effects};
use crate::client::ClientEvent;
use crate::engine::Shared;

/// Opening the camera and publishing it; past this something is stuck, and the camera
/// is turned off again.
const CAMERA_START_TIMEOUT: Duration = Duration::from_secs(15);

/// Your camera in a call that is up.
pub(super) enum LiveCamera {
    Off,
    /// The person is being asked for the camera by the system, if it hasn't asked
    /// before. That takes as long as they take, so it comes before anything is said or
    /// timed: until they say yes, nobody is told, nothing is published and no camera
    /// opens.
    Asking {
        done: BoxFuture<'static, Result<(), CallError>>,
        reply: oneshot::Sender<Result<(), CameraError>>,
    },
    /// The server is being told it's on: nothing is published until it agrees, as that
    /// is where the room's cap is counted.
    Announcing {
        done: BoxFuture<'static, Result<(), ApiError>>,
        reply: oneshot::Sender<Result<(), CameraError>>,
    },
    /// Told; the camera opens and is published.
    Starting {
        done: BoxFuture<'static, Result<(), CallError>>,
        reply: oneshot::Sender<Result<(), CameraError>>,
    },
    On,
}

impl LiveCamera {
    /// The next step of turning it on, once there is one.
    pub(super) async fn next(&mut self) -> FromCall {
        match self {
            LiveCamera::Asking { done, .. } => FromCall::CameraAllowed(done.as_mut().await),
            LiveCamera::Announcing { done, .. } => FromCall::CameraAnnounced(done.as_mut().await),
            LiveCamera::Starting { done, .. } => FromCall::CameraStarted(done.as_mut().await),
            LiveCamera::Off | LiveCamera::On => std::future::pending().await,
        }
    }
}

impl Driver {
    /// Turn your camera on: [`Self::camera_allowed`], [`Self::camera_announced`] and
    /// [`Self::camera_started`] finish it, in that order.
    pub(super) fn start_camera(&mut self, reply: oneshot::Sender<Result<(), CameraError>>) {
        let Some(live) = self.live.as_mut() else {
            let _ = reply.send(Err(CameraError::NotInCall));
            return;
        };
        match live.camera {
            LiveCamera::Off => {}
            LiveCamera::On => {
                let _ = reply.send(Ok(()));
                return;
            }
            LiveCamera::Asking { .. }
            | LiveCamera::Announcing { .. }
            | LiveCamera::Starting { .. } => {
                let _ = reply.send(Err(CameraError::Busy));
                return;
            }
        }
        live.camera = LiveCamera::Asking {
            done: self.engine.allow_camera(),
            reply,
        };
        set(&self.sh, YourCamera::Starting);
    }

    /// The person may have been asked, and the camera may be used or not: tell the
    /// server it's on, or say why not.
    pub(super) fn camera_allowed(&mut self, allowed: Result<(), CallError>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let LiveCamera::Asking { reply, .. } = std::mem::replace(&mut live.camera, LiveCamera::Off)
        else {
            return;
        };
        if let Err(e) = allowed {
            let (error, stop) = failed(e);
            set(&self.sh, YourCamera::Stopped(stop));
            let _ = reply.send(Err(error));
            return;
        }
        let sh = self.sh.clone();
        live.camera = LiveCamera::Announcing {
            done: Box::pin(async move { sh.api.start_camera().await }),
            reply,
        };
    }

    /// The server answered that your camera is on: publish it, or say why not.
    pub(super) fn camera_announced(&mut self, said: Result<(), ApiError>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let LiveCamera::Announcing { reply, .. } =
            std::mem::replace(&mut live.camera, LiveCamera::Off)
        else {
            return;
        };
        if let Err(e) = said {
            let (error, stop) = refused(e);
            set(&self.sh, YourCamera::Stopped(stop));
            let _ = reply.send(Err(error));
            return;
        }
        self.camera_announcer.accepted(true, Instant::now());
        let starting = live.call.start_camera(settings(&self.sh).setup());
        let done = Box::pin(async move {
            tokio::time::timeout(CAMERA_START_TIMEOUT, starting)
                .await
                .unwrap_or_else(|_| {
                    Err(CallError::Camera("opening the camera took too long".into()))
                })
        });
        live.camera = LiveCamera::Starting { done, reply };
    }

    /// Publishing your camera ended, either way. One that failed is withdrawn from the
    /// server by [`Self::announce_camera`].
    pub(super) async fn camera_started(&mut self, result: Result<(), CallError>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        let LiveCamera::Starting { reply, .. } =
            std::mem::replace(&mut live.camera, LiveCamera::Off)
        else {
            return;
        };
        match result {
            Ok(()) => {
                live.camera = LiveCamera::On;
                set(&self.sh, YourCamera::On);
                let _ = reply.send(Ok(()));
            }
            Err(e) => {
                tracing::warn!(error = %e, "couldn't turn the camera on");
                let _ = tokio::time::timeout(SHARE_STOP_TIMEOUT, live.call.stop_camera()).await;
                let (error, stop) = failed(e);
                set(&self.sh, YourCamera::Stopped(stop));
                let _ = reply.send(Err(error));
            }
        }
    }

    /// Turn your camera off, if it's on or turning on, for `why`: unpublished first,
    /// then [`Self::announce_camera`] tells the server.
    pub(super) async fn stop_camera(&mut self, why: CameraStop) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        match std::mem::replace(&mut live.camera, LiveCamera::Off) {
            LiveCamera::Off => return,
            // Nobody was told and nothing opened; a late yes to the system's question
            // goes nowhere.
            LiveCamera::Asking { reply, .. } => {
                let _ = reply.send(Err(CameraError::Stopped));
                set(&self.sh, YourCamera::Stopped(why));
                return;
            }
            // Nothing published yet; if the server took it, it's withdrawn.
            LiveCamera::Announcing { reply, .. } => {
                let _ = reply.send(Err(CameraError::Stopped));
            }
            LiveCamera::Starting { reply, .. } => {
                let _ = reply.send(Err(CameraError::Stopped));
            }
            LiveCamera::On => {}
        }
        if tokio::time::timeout(SHARE_STOP_TIMEOUT, live.call.stop_camera())
            .await
            .is_err()
        {
            tracing::warn!("turning the camera off took too long");
        }
        set(&self.sh, YourCamera::Stopped(why));
    }

    /// Tell the server about your camera if what it shows differs, once it's on (it was
    /// told before publishing) or off.
    pub(super) fn announce_camera(&mut self) {
        let sh = &self.sh;
        let want = match self.live.as_ref().map(|live| &live.camera) {
            Some(LiveCamera::On) => true,
            Some(LiveCamera::Announcing { .. } | LiveCamera::Starting { .. }) => return,
            Some(LiveCamera::Off | LiveCamera::Asking { .. }) | None => false,
        };
        // Only the device holding the seat knows what the server shows of it.
        let server = (sh.voice.here().is_some() && sh.voice.seats_known())
            .then(|| sh.voice.of(sh.user.id).is_some_and(|seat| seat.camera));
        let Some(on) = self.camera_announcer.next(want, server, Instant::now()) else {
            return;
        };
        let sh = self.sh.clone();
        self.camera_announcing = Some(Box::pin(async move {
            let said = if on {
                sh.api.start_camera().await
            } else {
                sh.api.stop_camera().await
            };
            answer_of(said)
        }));
    }

    /// Receive the cameras the app draws, at their size, and no others.
    pub(super) fn follow_cameras(&mut self) {
        let sh = &self.sh;
        if !sh.voice.seats_known() {
            // Offline: whose camera is on is unknown; leave things as they are.
            return;
        }
        let want = match self.live.as_ref() {
            Some(live) => to_receive(
                &sh.voice.in_channel(live.room),
                sh.user.id,
                match settings(sh).show_others {
                    true => sh.calls.camera_view(),
                    false => CameraView::Hidden,
                },
                self.recent.list(),
                |user| sh.blocks.contains(user),
            ),
            None => HashMap::new(),
        };
        if sh
            .calls
            .set_received_cameras(want.keys().copied().collect())
        {
            let _ = sh.events.send(ClientEvent::CamerasChanged);
        }
        let Some(live) = self.live.as_mut() else {
            return;
        };
        live.cameras.retain(|user, _| {
            let keep = want.contains_key(user);
            if !keep {
                live.call.unwatch_camera(&user.to_string());
                sh.calls.camera_frames.close(*user);
            }
            keep
        });
        for (user, size) in want {
            match live.cameras.get_mut(&user) {
                Some((_, drawn)) if *drawn == size => {}
                Some((_, drawn)) => {
                    *drawn = size;
                    live.call.resize_camera(&user.to_string(), size);
                }
                None => {
                    let watch = sh.calls.camera_frames.open(user);
                    live.cameras.insert(user, (watch, size));
                    live.call
                        .watch_camera(&user.to_string(), size, frames(sh, user, watch));
                }
            }
        }
    }

    /// Draw your own camera as the app shows it now: its frames, as sent, go to the app
    /// under your own id.
    pub(super) fn follow_camera_preview(&mut self) {
        let sh = &self.sh;
        let want = (sh.calls.camera_preview()).map(|size| camera_preview::view(sh, size));
        let Some(live) = self
            .live
            .as_mut()
            .filter(|live| live.camera_previewing != want)
        else {
            return;
        };
        let me = sh.user.id;
        live.camera_previewing = want;
        match want {
            Some(view) => {
                let watch = sh.calls.camera_frames.open(me);
                live.call
                    .camera_preview(Some((view, frames(sh, me, watch))));
            }
            None => {
                live.call.camera_preview(None);
                sh.calls.camera_frames.close(me);
            }
        }
    }
}

/// Where the frames of `user`'s camera go, for watch number `watch`.
fn frames(sh: &Shared, user: yapp_domain::UserId, watch: u64) -> ShareFrames {
    let (slots, events) = (sh.calls.camera_frames.clone(), sh.events.clone());
    ShareFrames::new(move |frame| {
        if slots.put(user, watch, frame) {
            let _ = events.send(ClientEvent::CameraFrame { user_id: user });
        }
    })
}

/// The call is ending: its camera, turning on or on, is over, and its frames stop.
/// Returns whether there was one.
pub(super) fn forget(sh: &Shared, live: &mut Live) -> bool {
    for user in live.cameras.keys() {
        sh.calls.camera_frames.close(*user);
    }
    if live.camera_previewing.is_some() {
        sh.calls.camera_frames.close(sh.user.id);
    }
    match std::mem::replace(&mut live.camera, LiveCamera::Off) {
        LiveCamera::Off => false,
        LiveCamera::Asking { reply, .. }
        | LiveCamera::Announcing { reply, .. }
        | LiveCamera::Starting { reply, .. } => {
            let _ = reply.send(Err(CameraError::Stopped));
            true
        }
        LiveCamera::On => true,
    }
}

/// Your camera is `camera` now.
pub(super) fn set(sh: &Shared, camera: YourCamera) {
    if camera != YourCamera::On {
        effects::set_fallback(sh, None);
    }
    if sh.calls.set_camera(camera) {
        let _ = sh.events.send(ClientEvent::CameraChanged);
    }
}

/// Why a camera ends with the call.
pub(super) fn stop_for(why: &ShareStop) -> CameraStop {
    match why {
        ShareStop::CallLost => CameraStop::CallLost,
        _ => CameraStop::Left,
    }
}

/// Why a camera the server stopped showing ends.
pub(super) fn stop_of(why: Refusal) -> CameraStop {
    match why {
        Refusal::NotAllowed => CameraStop::NotAllowed,
        Refusal::Full => CameraStop::Full,
    }
}

/// What the engine's reason for not turning the camera on says, to the app and as the
/// camera's state.
fn failed(e: CallError) -> (CameraError, CameraStop) {
    match e {
        CallError::CameraDenied => (CameraError::Denied, CameraStop::Denied),
        e => {
            let why = e.to_string();
            (CameraError::Failed(why.clone()), CameraStop::Failed(why))
        }
    }
}

/// What a refusal to turn the camera on says, to the app and as the camera's state.
fn refused(e: ApiError) -> (CameraError, CameraStop) {
    use yapp_protocol::http::ErrorCode;
    match e {
        ApiError::Status {
            code: ErrorCode::CamerasFull,
            ..
        } => (CameraError::Full, CameraStop::Full),
        ApiError::Status {
            code: ErrorCode::Forbidden,
            ..
        } => (CameraError::NotAllowed, CameraStop::NotAllowed),
        e => {
            let why = e.to_string();
            (CameraError::Failed(why.clone()), CameraStop::Failed(why))
        }
    }
}
