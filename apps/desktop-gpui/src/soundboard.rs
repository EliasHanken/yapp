//! A soundboard's sound while nobody else is heard in your call: the call plays nothing
//! then (`SoundRoute::Speakers`), so it plays here, on the speakers chosen for calls and
//! as loud as it would there. Each on a thread of its own, until it's over or the core
//! stops it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use yapp_client_core::ClientHandle;
use yapp_client_core::call::SoundToPlay;
use yapp_media_livekit::soundboard::{EvenSound, Sounding};

use crate::voice_message::devices::Devices;

/// How often it's looked at whether it's over.
const TICK: Duration = Duration::from_millis(20);
/// Speakers that haven't played it this long after it should have ended won't.
const STUCK_AFTER: Duration = Duration::from_secs(3);
/// How long the speakers stay open for the last of it to be heard.
const LAST_SOUND: Duration = Duration::from_millis(200);

pub(crate) fn play(client: &ClientHandle, sound: SoundToPlay) {
    let devices = Devices::chosen(client);
    let thread = std::thread::Builder::new()
        .name("yapp-sound".into())
        .spawn(move || {
            if let Err(e) = run(&devices, sound) {
                log::warn!("a sound wasn't played: {e}");
            }
        });
    if let Err(e) = thread {
        log::warn!("a sound wasn't played: {e}");
    }
}

/// Plays `sound` until it's over or stopped.
fn run(devices: &Devices, sound: SoundToPlay) -> Result<(), String> {
    let even = EvenSound::read(&sound.file)?;
    let latest = Instant::now() + even.length() + STUCK_AFTER;
    let over = Arc::new(AtomicBool::new(false));
    let speakers = devices.open_speakers(|rate| {
        let mut sounding = Sounding::new(even.at_rate(rate)?, sound.volume, sound.stop);
        let over = over.clone();
        Ok(move |out: &mut [f32], channels: usize| {
            sounding.play(out, channels);
            over.store(sounding.is_over(), Ordering::Relaxed);
        })
    })?;
    while !over.load(Ordering::Relaxed) {
        if speakers.is_broken() || Instant::now() > latest {
            return Err("no sound got to the speakers".into());
        }
        std::thread::sleep(TICK);
    }
    std::thread::sleep(LAST_SOUND);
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
        assert_eq!(run(&speakers(Pretend::Speech), sound()), Ok(()));
        assert!(began.elapsed() >= Duration::from_millis(1_400), "all of it");

        // Speakers this slow would take fifteen seconds for all of it.
        let slow = sound();
        let stop = slow.stop.clone();
        let playing = std::thread::spawn(move || run(&speakers(Pretend::Slow), slow));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!playing.is_finished());
        stop.stop();
        assert_eq!(playing.join().unwrap(), Ok(()));
        assert!(began.elapsed() < Duration::from_secs(5), "well before");
    }

    #[test]
    fn without_speakers_or_a_sound_it_says_why() {
        assert!(run(&speakers(Pretend::None), sound()).is_err());
        let bad = SoundToPlay {
            file: Arc::from(*b"no sound"),
            ..sound()
        };
        assert!(run(&speakers(Pretend::Speech), bad).is_err());
    }
}
