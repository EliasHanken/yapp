//! A pretend microphone and speakers, for tests and for walking through voice messages
//! on screen in silence: debug builds only. `YAPP_TEST_MICROPHONE` switches them on, and
//! nothing real is opened then:
//! - `1`: something like speech, for as long as it's open;
//! - `silent`: nothing but silence, as from a microphone the system doesn't let us have;
//! - `unplug`: speech, and it's pulled out after three seconds, as the speakers are;
//! - `none`: there's no microphone (and no speakers);
//! - `stuck`: the microphone opens and never gives a sound, not even silence, and the
//!   speakers never take one.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) const RATE: u32 = 48_000;
/// 10 ms, as devices give and take sound.
const BLOCK: usize = RATE as usize / 100;
const BLOCK_TIME: Duration = Duration::from_millis(10);
const UNPLUGGED_AFTER: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pretend {
    Speech,
    Silent,
    Unplug,
    None,
    Stuck,
    /// Speech at fifty times its speed, for what takes minutes.
    #[cfg(test)]
    Hurried,
    /// Speakers that never finish opening.
    #[cfg(test)]
    Hanging,
    /// Speakers whose opening panics.
    #[cfg(test)]
    Panicking,
}

#[cfg(test)]
thread_local! {
    static IN_THIS_TEST: std::cell::Cell<Pretend> = const { std::cell::Cell::new(Pretend::Speech) };
}

/// A pretend device at work, until it's dropped.
pub(super) struct Running {
    stop: Arc<AtomicBool>,
    broken: Arc<AtomicBool>,
}

impl Running {
    pub(super) fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
impl Running {
    /// What says whether it's open still.
    pub(super) fn is_open(&self) -> impl Fn() -> bool + use<> {
        let stop = self.stop.clone();
        move || !stop.load(Ordering::Relaxed)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Pretend {
    /// What this test's thread gets from now on.
    #[cfg(test)]
    pub(super) fn in_this_test(self) {
        IN_THIS_TEST.set(self);
    }

    /// What the environment asks for; in tests what [`Self::in_this_test`] did, else
    /// speech.
    pub(super) fn wanted() -> Option<Pretend> {
        #[cfg(test)]
        return Some(IN_THIS_TEST.get());
        #[cfg(not(test))]
        Self::named(&std::env::var("YAPP_TEST_MICROPHONE").ok()?)
    }

    /// Anything unknown is speech rather than nothing: a typing error must not open the
    /// real microphone.
    pub(super) fn named(value: &str) -> Option<Pretend> {
        match value.trim() {
            "" | "0" => None,
            "silent" => Some(Pretend::Silent),
            "unplug" => Some(Pretend::Unplug),
            "none" => Some(Pretend::None),
            "stuck" => Some(Pretend::Stuck),
            _ => Some(Pretend::Speech),
        }
    }

    pub(super) fn open_microphone(
        self,
        mut heard: impl FnMut(&[f32], usize) + Send + 'static,
    ) -> Result<Running, String> {
        let unplugged = (self == Pretend::Unplug).then_some(UNPLUGGED_AFTER);
        if self == Pretend::None {
            return Err("there's no microphone".into());
        }
        let size = match self {
            #[cfg(test)]
            Pretend::Hurried => 50 * BLOCK,
            _ => BLOCK,
        };
        let mut at = 0;
        run("yapp-pretend-mic", unplugged, move || {
            let block: Vec<f32> = match self {
                Pretend::Stuck => return,
                Pretend::Silent => vec![0.0; size],
                _ => (at..at + size).map(speech).collect(),
            };
            at += size;
            heard(&block, 1);
        })
    }

    pub(super) fn open_speakers(
        self,
        mut fill: impl FnMut(&mut [f32], usize) + Send + 'static,
    ) -> Result<Running, String> {
        if self == Pretend::None {
            return Err("there are no speakers".into());
        }
        #[cfg(test)]
        match self {
            Pretend::Hanging => loop {
                std::thread::park();
            },
            Pretend::Panicking => panic!("as this test asked"),
            _ => {}
        }
        let unplugged = (self == Pretend::Unplug).then_some(UNPLUGGED_AFTER);
        run("yapp-pretend-speakers", unplugged, move || {
            if self != Pretend::Stuck {
                fill(&mut [0.0; BLOCK * 2], 2);
            }
        })
    }
}

/// Runs `block` every 10 ms, catching up when it's late, as a device does.
fn run(
    name: &str,
    broken_after: Option<Duration>,
    mut block: impl FnMut() + Send + 'static,
) -> Result<Running, String> {
    let running = Running {
        stop: Arc::default(),
        broken: Arc::default(),
    };
    let (stop, broken) = (running.stop.clone(), running.broken.clone());
    let work = move || {
        let start = Instant::now();
        let mut done = Duration::ZERO;
        while !stop.load(Ordering::Relaxed) {
            if broken_after.is_some_and(|after| done >= after) {
                return broken.store(true, Ordering::Relaxed);
            }
            while done <= start.elapsed() {
                block();
                done += BLOCK_TIME;
            }
            std::thread::sleep(BLOCK_TIME);
        }
    };
    (std::thread::Builder::new().name(name.into()))
        .spawn(work)
        .map_err(|e| e.to_string())?;
    Ok(running)
}

/// Sample `at` of something like speech: a voice's overtones in syllables, and a breath
/// after every few.
fn speech(at: usize) -> f32 {
    let t = at as f32 / RATE as f32;
    let voice: f32 = (1..=5)
        .map(|n| (TAU * 140.0 * n as f32 * t).sin() / n as f32)
        .sum();
    let syllable = (TAU * 2.2 * t).sin().max(0.0);
    let breath = if t % 3.0 < 2.3 { 1.0 } else { 0.0 };
    voice * syllable * breath * 0.2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typing_error_never_opens_the_real_microphone() {
        assert_eq!(Pretend::named(""), None);
        assert_eq!(Pretend::named("0"), None);
        assert_eq!(Pretend::named("1"), Some(Pretend::Speech));
        assert_eq!(Pretend::named(" unplug "), Some(Pretend::Unplug));
        assert_eq!(Pretend::named("silnet"), Some(Pretend::Speech));
    }
}
