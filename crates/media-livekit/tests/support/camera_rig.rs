//! A camera to measure with, and calls straight into a LiveKit, without YAPP's server: a
//! painted picture that moves and has grain (something for an encoder to do), a headless
//! call that says nothing, the pass into a room, and a process's CPU time.

use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use livekit::webrtc::video_frame::I420Buffer;
use time::OffsetDateTime;
use yapp_client_core::NoiseSuppression;
use yapp_client_core::call::{
    Call, CallControls, CallEngine as _, CallEvents, CameraHold, DeviceSelection, MediaPass,
    PersonVolumes,
};
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::capture::{
    CameraIn, CameraInfo, CameraPermission, CameraSource, Capture, CaptureError, FrameSize,
};
use yapp_media_livekit::{Headless, LiveKitEngine, Pace};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend as _, Pass};

use super::LiveKitEnv;

/// A camera on something that moves, with a sensor's grain.
#[derive(Debug)]
pub struct Busy;

impl CameraSource for Busy {
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
        Ok(vec![CameraInfo {
            id: "busy".into(),
            name: "Busy".into(),
            is_default: true,
        }])
    }

    fn permission(&self) -> CameraPermission {
        CameraPermission::Granted
    }

    fn start(
        &self,
        _: Option<&str>,
        into: CameraIn,
        hold: CameraHold,
    ) -> Result<Capture, CaptureError> {
        let (running, stop) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _hold = hold;
            let every = Duration::from_secs(1) / into.fps().max(1);
            let mut random = fastrand::Rng::with_seed(7);
            let grain: Vec<u8> = (0..1 << 20).map(|_| random.u8(0..40)).collect();
            let spots: Vec<u8> = (0..64 * 64).map(|_| random.u8(40..200)).collect();
            let mut n = 0;
            while stop.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                into.frame(busy_picture(into.size(), n, &spots, &grain));
                n += 1;
            }
        });
        Ok(Capture::new(running))
    }
}

/// Picture `n`: 40-pixel spots that sway to and fro, under `grain` other than the last had,
/// 8 pixels each so that the small layer shows it too.
fn busy_picture(size: FrameSize, n: usize, spots: &[u8], grain: &[u8]) -> I420Buffer {
    let mut buffer = I420Buffer::new(size.width, size.height);
    let (stride, _, _) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    let sway = ((n as f64 / 12.0).sin() * 60.0 + 60.0) as usize;
    for (at, line) in y.chunks_mut(stride as usize).enumerate() {
        let spots = &spots[(at + sway / 2) / 40 * 64..][..64];
        let from = (n * 7919 + at / 8 * 1283) % (grain.len() - line.len());
        for (x, dot) in line.iter_mut().enumerate() {
            *dot = spots[(x + sway) / 40 % 64] + grain[from + x / 8];
        }
    }
    u.fill(120);
    v.fill(136);
    buffer
}

pub async fn call(pass: MediaPass) -> Box<dyn Call> {
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::Live,
    })
    .with_cameras(Arc::new(Busy));
    let controls = CallControls {
        send: true,
        deafened: false,
        noise_suppression: NoiseSuppression::Off,
        even_voices: false,
    };
    let (devices, people) = (DeviceSelection::default(), PersonVolumes::default());
    let (events, _) = CallEvents::channel();
    let connected = engine.connect(pass, controls, people, devices, events);
    connected.await.unwrap().call
}

pub fn media(lk: &LiveKitEnv) -> LiveKit {
    LiveKit::new(LiveKitConfig {
        public_url: lk.url.clone(),
        api_url: lk.api_url.clone(),
        api_key: lk.key.clone(),
        api_secret: ApiSecret::new(lk.secret.clone()),
    })
    .unwrap()
}

pub fn pass(media: &LiveKit, user: UserId, channel: ChannelId) -> MediaPass {
    let now = OffsetDateTime::now_utc();
    let pass = media.admit(&Pass {
        user,
        channel,
        not_before: now,
        expires_at: now + time::Duration::minutes(5),
        sources: vec![MediaSource::Microphone, MediaSource::Camera],
    });
    MediaPass {
        url: pass.url,
        token: pass.token,
        microphone: true,
    }
}

/// CPU time process `id` has used so far, from `ps`.
pub fn cpu_time(id: u32) -> Duration {
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &id.to_string()])
        .output()
        .unwrap();
    // "[[hh:]mm:]ss.cc"
    let text = String::from_utf8_lossy(&out.stdout);
    let seconds = text.trim().split(':').fold(0.0, |total, part| {
        total * 60.0 + part.parse::<f64>().unwrap()
    });
    Duration::from_secs_f64(seconds)
}
