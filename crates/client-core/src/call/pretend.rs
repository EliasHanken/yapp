//! For tests of an app's views: a call going on without a server or an engine.

use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::VoiceStateDto;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{CallEngine, CallState, PreviewOf, ShareFrame, YourCamera};
use crate::client::ClientHandle;

impl ClientHandle {
    /// This app's engine is `engine`, and the server carries cameras. Calls still go
    /// nowhere: only what an engine does outside a call works.
    pub fn pretend_engine(&self, engine: Arc<dyn CallEngine>) {
        drop(self.shared.calls.set_engine(engine));
        self.shared.server_camera.store(true, Ordering::Relaxed);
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

    /// What a preview's picture would show now, for one made up in a test.
    pub fn pretend_preview_of(&self) -> PreviewOf {
        super::camera_preview::now_showing(&self.shared)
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
}
