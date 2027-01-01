//! A soundboard's sound on your own speakers, those chosen for calls: while nobody else is
//! heard in your call, which plays nothing then (`SoundRoute::Speakers`), or one you hear for
//! yourself. Each on a thread of its own, until it's over or stopped.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{CallQuiet, QuietCall, SoundToPlay};
use yapp_media_livekit::soundboard::{EvenSound, Sounding};

use crate::sounds::Sounds;
use crate::voice_message::LAST_SOUND;
use crate::voice_message::devices::{Devices, WaitsFor};
use crate::voice_message::patience::Patience;

/// How often it's looked at whether it's over.
const TICK: Duration = Duration::from_millis(20);
/// Speakers that took no sound for this long, opening them included, won't.
const STUCK_AFTER: Duration = Duration::from_secs(3);

/// Play one of your call's.
pub(crate) fn play(client: &ClientHandle, sound: SoundToPlay) {
    let devices = Devices::chosen(client);
    let playing = in_a_thread(move || {
        if let Err(e) = patiently(devices, sound, Arc::default()) {
            log::warn!("a sound wasn't played: {e}");
        }
    });
    if let Err(e) = playing {
        log::warn!("a sound wasn't played: {e}");
    }
}

/// Hear one for yourself, and how it went once it's over or stopped. A call you're in doesn't
/// hear you until the last of it has left the speakers, whoever still waits for the answer,
/// or it would hear the sound through your microphone.
pub(crate) fn hear(
    client: &ClientHandle,
    sound: SoundToPlay,
) -> impl Future<Output = Result<(), String>> + Send + use<> {
    let (over, wait) = oneshot::channel();
    let moved = Arc::default();
    #[cfg(test)]
    HEARD.set(Arc::clone(&moved));
    let started = devices_to_hear_with(client).and_then(|devices| {
        let quiet = client.quiet_call(CallQuiet::Microphone);
        in_a_thread(move || {
            // Nobody may wait any more.
            let _ = over.send(quietly(devices, sound, moved, quiet));
        })
    });
    async move {
        started?;
        wait.await.unwrap_or_else(|_| Err(WENT_WRONG.into()))
    }
}

const WENT_WRONG: &str = "something went wrong";

#[cfg(test)]
thread_local! {
    /// The blocks the speakers took of what this test asked to hear last.
    static HEARD: std::cell::RefCell<Arc<AtomicU64>> = std::cell::RefCell::default();
}

/// Whether the speakers have some of what this test asked to hear last.
#[cfg(test)]
pub(crate) fn sounds() -> bool {
    HEARD.with_borrow(|moved| moved.load(Ordering::SeqCst) > 0)
}

/// The call hears you again before anyone is told that it's over.
fn quietly(
    devices: Devices,
    sound: SoundToPlay,
    moved: Arc<AtomicU64>,
    _quiet: QuietCall,
) -> Result<(), String> {
    patiently(devices, sound, moved)
}

/// What plays a sound you ask to hear, unless this run opens no speakers.
fn devices_to_hear_with(client: &ClientHandle) -> Result<Devices, String> {
    let devices = Devices::chosen(client);
    match Sounds::allowed_by_env() || devices.is_pretend() {
        true => Ok(devices),
        false => Err("YAPP was started without sounds".into()),
    }
}

fn in_a_thread(work: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let thread = std::thread::Builder::new().name("yapp-sound".into());
    thread.spawn(work).map(drop).map_err(|e| e.to_string())
}

/// [`run`], given up once the speakers do nothing: opening them may never come back. `moved`
/// counts the blocks they took.
fn patiently(devices: Devices, sound: SoundToPlay, moved: Arc<AtomicU64>) -> Result<(), String> {
    let stop = sound.stop.clone();
    let (over, wait) = mpsc::channel();
    let blocks = moved.clone();
    let stuck_after = devices.patience(WaitsFor::Speakers, STUCK_AFTER);
    in_a_thread(move || {
        let _ = over.send(run(&devices, sound, &blocks));
    })?;
    let mut patience = Patience::new(Instant::now());
    loop {
        match wait.recv_timeout(TICK) {
            Ok(end) => return end,
            Err(RecvTimeoutError::Disconnected) => return Err(WENT_WRONG.into()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let stopped = stop.is_stopped();
        let moved = moved.load(Ordering::SeqCst);
        // Nothing sounded yet, and nothing will.
        if stopped && moved == 0 {
            return Ok(());
        }
        if patience.is_over(moved, stuck_after, Instant::now()) {
            stop.stop();
            return Err("no sound got to the speakers".into());
        }
    }
}

/// Plays `sound` until it's over or stopped, counting the blocks the speakers took.
fn run(devices: &Devices, sound: SoundToPlay, moved: &Arc<AtomicU64>) -> Result<(), String> {
    let even = EvenSound::read(&sound.file)?;
    let over = Arc::new(AtomicBool::new(false));
    let speakers = devices.open_speakers(|rate| {
        let stop = sound.stop.clone();
        let mut sounding = Sounding::new(even.at_rate(rate)?, sound.volume, sound.stop);
        let (over, moved) = (over.clone(), moved.clone());
        Ok(move |out: &mut [f32], channels: usize| {
            // Speakers that open only now have nothing to fade. Counted before it's looked at:
            // whoever stops it and finds nothing counted knows that nothing will sound.
            if moved.fetch_add(1, Ordering::SeqCst) == 0 && stop.is_stopped() {
                out.fill(0.0);
                return over.store(true, Ordering::Relaxed);
            }
            sounding.play(out, channels);
            over.store(sounding.is_over(), Ordering::Relaxed);
        })
    })?;
    while !over.load(Ordering::Relaxed) {
        if speakers.is_broken() {
            return Err("the speakers stopped".into());
        }
        std::thread::sleep(TICK);
    }
    // What the speakers have taken they still play.
    if moved.load(Ordering::Relaxed) > 0 {
        std::thread::sleep(LAST_SOUND);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use yapp_client_core::call::{NoiseSuppression, StopSound};

    use super::*;
    use crate::voice_message::pretend::Pretend;

    /// A second and a half.
    fn sound() -> SoundToPlay {
        let mut file = yapp_ogg_opus::Writer::new(0);
        for _ in 0..75 {
            file.push(&[31 << 3; 80]).unwrap();
        }
        SoundToPlay {
            file: file.finish(72_000).unwrap().into(),
            volume: 1.0,
            stop: StopSound::default(),
        }
    }

    fn speakers(pretend: Pretend) -> Devices {
        Devices {
            input: None,
            output: None,
            preset: NoiseSuppression::Off,
            pretend: Some(pretend),
        }
    }

    #[test]
    fn alone_it_plays_to_its_end_or_until_its_stopped() {
        let began = Instant::now();
        assert_eq!(
            patiently(speakers(Pretend::Speech), sound(), Arc::default()),
            Ok(())
        );
        assert!(began.elapsed() >= Duration::from_millis(1_400), "all of it");

        // Speakers this slow take at least fifteen seconds for all of it.
        let began = Instant::now();
        let slow = sound();
        let stop = slow.stop.clone();
        let playing =
            std::thread::spawn(move || patiently(speakers(Pretend::Slow), slow, Arc::default()));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!playing.is_finished());
        stop.stop();
        assert_eq!(playing.join().unwrap(), Ok(()));
        assert!(began.elapsed() < Duration::from_secs(14), "well before");
    }

    #[test]
    fn without_speakers_or_a_sound_it_says_why() {
        assert!(patiently(speakers(Pretend::None), sound(), Arc::default()).is_err());
        let bad = SoundToPlay {
            file: Arc::from(*b"no sound"),
            ..sound()
        };
        assert!(patiently(speakers(Pretend::Speech), bad, Arc::default()).is_err());
    }
}
