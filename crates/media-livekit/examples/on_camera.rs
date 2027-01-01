//! One made-up person in a call who's seen and heard, for trying what the others see of them
//! (scripts/try-call/cameras.py): a drawn camera, a drawn window to share and a tone for a
//! voice. No real camera, screen, microphone or speakers.
//!
//! ```sh
//! on_camera <server> <folder> <room> <name> <password> <red|blue>
//! ```
//!
//! They join muted by silence, with nothing on. Each line they're given is something to do:
//! `camera on`, `camera off`, `share on`, `share off`, `speak`, `quiet`, `turns <ms> <first|second>`
//! (they speak every other time so long, by the clock, so that two of them take turns) and
//! `leave`. Each is answered with `<milliseconds> <name> <line>: ok`, once it's done.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use livekit::webrtc::prelude::{I420Buffer, VideoBuffer};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use yapp_client_core::call::{
    CallState, CameraEffect, CameraHold, NoiseSuppression, SharePicking, ShareSource, ShareSupport,
    ShareTarget,
};
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_media_livekit::capture::{
    CameraIn, CameraInfo, CameraPermission, CameraSource, Capture, CaptureError, FrameOut,
    FrameSize, OpenSource, ScreenSource,
};
use yapp_media_livekit::{Headless, LiveKitEngine, Pace};

const SIZE: FrameSize = FrameSize {
    width: 1280,
    height: 720,
};
/// Pictures a second, and how many there are before they begin again.
const FPS: u32 = 30;
const PICTURES: usize = 60;

/// Brightness and the two parts of the colour. Nothing in YAPP is this red, blue or green.
const RED: [u8; 3] = [81, 90, 240];
const BLUE: [u8; 3] = [41, 240, 110];
const GREEN: [u8; 3] = [145, 54, 34];
/// Whoever sits there.
const SOMEBODY: [u8; 3] = [60, 128, 128];

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(now.as_millis()).unwrap()
}

/// Somebody who sways from side to side in front of one colour.
struct Pictures(Arc<Vec<I420Buffer>>);

impl Clone for Pictures {
    fn clone(&self) -> Self {
        Pictures(self.0.clone())
    }
}

impl fmt::Debug for Pictures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pictures")
    }
}

impl Pictures {
    fn of(colour: [u8; 3]) -> Self {
        Pictures(Arc::new((0..PICTURES).map(|n| draw(colour, n)).collect()))
    }

    /// Sends them, one after another, until what's returned is dropped. `kept` is dropped after
    /// the last.
    fn send(&self, kept: impl Send + 'static, to: impl Fn(Picture) + Send + 'static) -> Capture {
        let (stop, pictures) = (Arc::new(AtomicBool::new(false)), self.clone());
        let until = stop.clone();
        std::thread::spawn(move || {
            let _kept = kept;
            let began = Instant::now();
            for n in 0u32.. {
                if until.load(Ordering::SeqCst) {
                    return;
                }
                to(Picture(pictures.clone(), n as usize % PICTURES));
                let next = began + Duration::from_secs(1) * (n + 1) / FPS;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        Capture::new(Stops(stop))
    }
}

/// One of them.
struct Picture(Pictures, usize);

impl AsRef<dyn VideoBuffer> for Picture {
    fn as_ref(&self) -> &(dyn VideoBuffer + 'static) {
        &self.0.0[self.1]
    }
}

struct Stops(Arc<AtomicBool>);

impl Drop for Stops {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn draw(colour: [u8; 3], n: usize) -> I420Buffer {
    let (width, height) = (SIZE.width as usize, SIZE.height as usize);
    let sway = (n as f64 / PICTURES as f64 * std::f64::consts::TAU).sin() * 80.0;
    let middle = width as f64 / 2.0 + sway;
    // A head, and shoulders under it.
    let inside = |x: usize, y: usize| {
        let oval = |down: f64, wide: f64, high: f64| {
            let (x, y) = ((x as f64 - middle) / wide, (y as f64 - down) / high);
            x * x + y * y <= 1.0
        };
        oval(290.0, 100.0, 130.0) || oval(720.0, 260.0, 260.0)
    };
    let at = |x, y| if inside(x, y) { SOMEBODY } else { colour };
    let mut picture = I420Buffer::new(SIZE.width, SIZE.height);
    let (wide_y, wide_u, wide_v) = picture.strides();
    let (y, u, v) = picture.data_mut();
    for line in 0..height {
        for x in 0..width {
            y[line * wide_y as usize + x] = at(x, line)[0];
        }
    }
    for line in 0..height / 2 {
        for x in 0..width / 2 {
            let [_, blue, red] = at(x * 2, line * 2);
            u[line * wide_u as usize + x] = blue;
            v[line * wide_v as usize + x] = red;
        }
    }
    picture
}

/// The camera.
impl CameraSource for Pictures {
    fn cameras(&self) -> Result<Vec<CameraInfo>, CaptureError> {
        Ok(vec![CameraInfo {
            id: "drawn".into(),
            name: "Drawn".into(),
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
        Ok(self.send(hold, move |picture| into.frame(picture)))
    }
}

/// The window.
impl ScreenSource for Pictures {
    fn support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }

    fn sources(&self) -> Result<Vec<ShareSource>, CaptureError> {
        Ok(vec![ShareSource {
            target: ShareTarget::Window(1),
            title: "Green kettle".into(),
        }])
    }

    fn open(
        &self,
        _: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(self.clone()))
    }
}

impl OpenSource for Pictures {
    fn size(&self) -> FrameSize {
        SIZE
    }

    fn shows_this_app(&self) -> bool {
        false
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        Ok(self.send((), move |picture| out.frame(picture)))
    }
}

/// When they speak.
#[derive(Clone, Copy)]
enum Speaks {
    No,
    Yes,
    /// Every other time so many milliseconds, from the first or the second on.
    Turns(u64, u64),
}

impl Speaks {
    fn now(self) -> bool {
        match self {
            Speaks::No => false,
            Speaks::Yes => true,
            Speaks::Turns(each, which) => now() / each % 2 == which,
        }
    }
}

async fn until(mut done: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "{what}: not in 30 s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [server, folder, room, name, password, colour] = args.as_slice() else {
        panic!("on_camera <server> <folder> <room> <name> <password> <red|blue>");
    };
    let colour = match colour.as_str() {
        "red" => RED,
        "blue" => BLUE,
        other => panic!("{other}: red or blue"),
    };
    let speaks = Arc::new(Mutex::new(Speaks::No));
    let (tone, when) = (Headless::tone(440.0), speaks.clone());
    // The tone's own frames, so that it goes on where it was.
    let said = AtomicU64::new(0);
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new(move |_, frame: &mut [i16]| {
            if when.lock().unwrap().now() {
                tone(said.fetch_add(1, Ordering::Relaxed), frame);
            } else {
                frame.fill(0);
            }
        }),
        hear: None,
        // Said when it's meant to be, not up to 100 ms later.
        pace: Pace::Live,
    })
    .with_cameras(Arc::new(Pictures::of(colour)))
    .with_screens(Arc::new(Pictures::of(GREEN)));
    let config = ClientConfig {
        call_engine: Some(Arc::new(engine)),
        ..ClientConfig::new(server.parse().unwrap(), Path::new(folder).join(name))
    };
    let client = ClientHandle::login(config, name, password, None)
        .await
        .unwrap();
    // It would take a steady tone for noise.
    client.set_noise_suppression(NoiseSuppression::Off);
    // An effect may send a smaller picture.
    client.set_camera_effect(CameraEffect::None);
    let online = || client.connection() == ConnectionState::Online;
    until(online, "online").await;
    let mut channels = client.workspaces().unwrap().into_iter();
    let channel = channels.find_map(|w| w.channels.into_iter().find(|c| c.name == *room));
    let channel = channel.expect("no such room").id;
    client.join_voice(channel).await.unwrap();
    let connected = || client.call_state() == CallState::Connected;
    until(connected, "in the call").await;
    let tell = |what: &str| println!("{} {name} {what}: ok", now());
    tell("joined");

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await.unwrap() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["camera", "on"] => client.start_camera().await.unwrap(),
            ["camera", "off"] => client.stop_camera().await,
            ["share", "on"] => {
                let shared = client.share_screen(ShareTarget::Window(1)).await;
                shared.unwrap();
            }
            ["share", "off"] => client.stop_screen_share().await,
            ["speak"] => *speaks.lock().unwrap() = Speaks::Yes,
            ["quiet"] => *speaks.lock().unwrap() = Speaks::No,
            ["turns", each, which] => {
                let which = u64::from(*which == "second");
                *speaks.lock().unwrap() = Speaks::Turns(each.parse().unwrap(), which);
            }
            ["leave"] => break,
            _ => panic!("{line}: no such thing to do"),
        }
        tell(&line);
    }
    let _ = client.leave_voice().await;
    client.shutdown().await;
}
