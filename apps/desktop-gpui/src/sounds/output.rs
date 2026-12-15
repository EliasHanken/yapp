//! Playing through the speakers, with cpal. One thread owns the output stream (cpal
//! streams can't move between threads on every platform) and the [`Mixer`] it feeds.
//!
//! The stream is opened only while something plays and closed a few seconds after,
//! so an idle app keeps no audio device busy and spends no CPU on silence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};

use super::Sound;
use super::mixer::Mixer;
use super::ring::Ring;

/// How long the stream stays open after the last sound ends.
const LINGER: Duration = Duration::from_secs(3);

/// What the app asks of the output thread.
#[derive(Debug, Clone)]
enum Command {
    Play(Sound, f32),
    Ring(Ring, f32),
    Stop(Ring),
    /// The speakers calls use, by name; `None` follows the system default.
    Device(Option<String>),
}

/// The way to the output thread. Dropping it ends the thread.
pub struct Output {
    tx: Sender<Command>,
}

impl Output {
    /// Start the output thread. Nothing is opened until something plays.
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        // Detached on purpose: it ends by itself when `tx` is dropped.
        let spawned = std::thread::Builder::new()
            .name("yapp-sounds".into())
            .spawn(move || run(rx));
        if let Err(e) = spawned {
            log::warn!("sounds: couldn't start the output thread: {e}");
        }
        Output { tx }
    }

    pub fn play(&self, sound: Sound, gain: f32) {
        self.send(Command::Play(sound, gain));
    }

    pub fn ring(&self, ring: Ring, gain: f32) {
        self.send(Command::Ring(ring, gain));
    }

    pub fn stop(&self, ring: Ring) {
        self.send(Command::Stop(ring));
    }

    pub fn use_device(&self, name: Option<String>) {
        self.send(Command::Device(name));
    }

    fn send(&self, command: Command) {
        // A thread that couldn't start or died: no sound, nothing else breaks.
        let _ = self.tx.send(command);
    }
}

/// The output thread: apply commands, open the stream when there is something to
/// play, close it once everything has been quiet for [`LINGER`].
fn run(rx: Receiver<Command>) {
    let mixer = Arc::new(Mutex::new(Mixer::new(48_000)));
    let mut stream: Option<Speakers> = None;
    let mut device: Option<String> = None;
    // The open stream is on speakers that are no longer the pick: it closes as soon
    // as it falls quiet (not mid-ring), and the next sound opens the new ones.
    let mut stale = false;
    let mut quiet_since: Option<Instant> = None;
    loop {
        let command = match stream {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) => rx.recv_timeout(Duration::from_millis(500)),
        };
        // Speakers that went away (unplugged, Bluetooth dropped) stop asking for
        // samples, so what was playing would never finish: drop them, and the next
        // sound opens what's there.
        if stream.as_ref().is_some_and(Speakers::is_broken) {
            stream = None;
            lock(&mixer).reset(48_000);
        }
        match command {
            Ok(Command::Device(name)) => {
                if name != device {
                    device = name;
                    stale = stream.is_some();
                }
            }
            // Nothing plays without a stream: nothing to stop, and no reason to open one.
            Ok(Command::Stop(ring)) => {
                if stream.is_some() {
                    lock(&mixer).stop(ring);
                }
            }
            Ok(command) => {
                if stream.is_none() {
                    stream = open(device.as_deref(), &mixer);
                    stale = false;
                }
                if stream.is_some() {
                    apply(&mut lock(&mixer), command);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if stream.is_none() || !lock(&mixer).is_idle() {
            quiet_since = None;
            continue;
        }
        let since = *quiet_since.get_or_insert_with(Instant::now);
        if stale || since.elapsed() >= LINGER {
            stream = None;
            stale = false;
            quiet_since = None;
        }
    }
}

fn apply(mixer: &mut Mixer, command: Command) {
    match command {
        Command::Play(sound, gain) => mixer.play(sound.pcm(), gain),
        Command::Ring(ring, gain) => mixer.ring(ring, ring.sound().pcm(), gain),
        Command::Stop(ring) => mixer.stop(ring),
        // Handled by the thread itself.
        Command::Device(_) => {}
    }
}

fn lock(mixer: &Mutex<Mixer>) -> std::sync::MutexGuard<'_, Mixer> {
    // The mixer holds no invariant a panic mid-fill could break.
    mixer.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An open output stream, and whether it has failed for good.
struct Speakers {
    _stream: cpal::Stream,
    broken: Arc<AtomicBool>,
}

impl Speakers {
    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

/// Open the named speakers (or the default when they aren't there) and start feeding
/// them from `mixer`. `None` when there is no output to be had; that is logged once
/// per attempt and the sound is skipped.
fn open(name: Option<&str>, mixer: &Arc<Mutex<Mixer>>) -> Option<Speakers> {
    let host = cpal::default_host();
    let named = name.and_then(|name| {
        host.output_devices()
            .ok()?
            .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
    });
    let device = named.or_else(|| host.default_output_device())?;
    let config = match device.default_output_config() {
        Ok(config) => config,
        Err(e) => {
            log::warn!("sounds: no output configuration: {e}");
            return None;
        }
    };
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    lock(mixer).reset(config.sample_rate);
    let broken = Arc::new(AtomicBool::new(false));
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, mixer, &broken),
        SampleFormat::I16 => build::<i16>(&device, &config, mixer, &broken),
        SampleFormat::I32 => build::<i32>(&device, &config, mixer, &broken),
        other => Err(format!("unsupported sample format {other}")),
    };
    match stream.and_then(|s| s.play().map(|()| s).map_err(|e| e.to_string())) {
        Ok(stream) => Some(Speakers {
            _stream: stream,
            broken,
        }),
        Err(e) => {
            log::warn!("sounds: couldn't open the speakers: {e}");
            None
        }
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mixer: &Arc<Mutex<Mixer>>,
    broken: &Arc<AtomicBool>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mixer = Arc::clone(mixer);
    let broken = Arc::clone(broken);
    let mut scratch: Vec<f32> = Vec::new();
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |out: &mut [T], _| {
                scratch.resize(out.len(), 0.0);
                lock(&mixer).fill(&mut scratch, channels);
                for (o, s) in out.iter_mut().zip(&scratch) {
                    *o = T::from_sample(*s);
                }
            },
            move |e: cpal::Error| {
                // Glitches and the system's default changing are passing; anything
                // else means the stream is done.
                let passing = matches!(
                    e.kind(),
                    ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied
                );
                if !passing {
                    log::warn!("sounds: output stream failed: {e}");
                    broken.store(true, Ordering::Relaxed);
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}
