//! Listening to a recording before it's sent, on a thread of its own. It stops when the
//! [`Playing`] is dropped.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use yapp_media_livekit::clips::{Player, Recorded};

use super::devices::Devices;

/// How often it decodes ahead: less than the player decodes at once.
const TICK: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Shared {
    millis: AtomicU64,
    /// Set once: it played to its end, or why it couldn't.
    end: OnceLock<Result<(), String>>,
}

pub(super) struct Playing {
    shared: Arc<Shared>,
    /// Closed as this is dropped, which ends the thread.
    _wanted: Sender<()>,
}

impl Playing {
    /// Play `recorded` from its start.
    pub(super) fn start(devices: Devices, recorded: Arc<Recorded>) -> Playing {
        let shared = Arc::new(Shared::default());
        let (wanted, dropped) = mpsc::channel();
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("yapp-voice-playing".into())
                .spawn(move || {
                    let _ = shared
                        .end
                        .set(run(&devices, &recorded.file, &shared, &dropped));
                })
        };
        if let Err(e) = thread {
            let _ = shared.end.set(Err(e.to_string()));
        }
        Playing {
            shared,
            _wanted: wanted,
        }
    }

    pub(super) fn position(&self) -> Duration {
        Duration::from_millis(self.shared.millis.load(Ordering::Relaxed))
    }

    /// How it ended, once it has.
    pub(super) fn end(&self) -> Option<&Result<(), String>> {
        self.shared.end.get()
    }
}

fn run(
    devices: &Devices,
    file: &[u8],
    shared: &Shared,
    dropped: &Receiver<()>,
) -> Result<(), String> {
    let mut made = None;
    let speakers = devices.open_speakers(|rate| {
        let (mut player, mut speakers) = Player::new(file, rate)?;
        // Something to play from the first block on.
        player.decode_ahead();
        made = Some(player);
        Ok(move |out: &mut [f32], channels: usize| speakers.play(out, channels))
    })?;
    let mut player = made.ok_or("nothing plays on them")?;
    while !player.is_finished() {
        if speakers.is_broken() {
            return Err("the speakers stopped".into());
        }
        player.decode_ahead();
        let millis = u64::try_from(player.position().as_millis()).unwrap_or(u64::MAX);
        shared.millis.store(millis, Ordering::Relaxed);
        if dropped.recv_timeout(TICK) == Err(RecvTimeoutError::Disconnected) {
            break;
        }
    }
    Ok(())
}
