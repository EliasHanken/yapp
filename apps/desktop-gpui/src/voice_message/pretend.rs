//! A pretend microphone and speakers, for tests and for walking through voice messages
//! on screen in silence: debug builds only. `YAPP_TEST_MICROPHONE` switches them on, and
//! nothing real is opened then:
//! - `1`: something like speech, for as long as it's open;
//! - `silent`: nothing but silence, as from a microphone the system doesn't let us have;
//! - `unplug`: speech, and it's pulled out after three seconds, as the speakers are;
//! - `none`: there's no microphone (and no speakers);
//! - `stuck`: the microphone opens and never gives a sound, not even silence, and the
//!   speakers never take one;
//! - `hangs`: neither ever finishes opening.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) const RATE: u32 = 48_000;
/// 10 ms, as devices give and take sound.
const BLOCK: usize = RATE as usize / 100;
const BLOCK_TIME: Duration = Duration::from_millis(10);
const UNPLUGGED_AFTER: Duration = Duration::from_secs(3);
/// [`Pretend::Late`] opens once this is set. One test uses it.
#[cfg(test)]
pub(super) static MAY_OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pretend {
    Speech,
    Silent,
    Unplug,
    None,
    Stuck,
    /// Speech, and all but the last second of a whole recording is there from the start.
    #[cfg(test)]
    NearlyFull,
    /// Speakers at a tenth of the speed: what plays on them outlasts a slow machine's test.
    #[cfg(test)]
    Slow,
    /// They never finish opening.
    Hanging,
    /// They finish opening when [`MAY_OPEN`] says so.
    #[cfg(test)]
    Late,
    /// Opening them panics.
    #[cfg(test)]
    Panicking,
    /// Speech, and soon a panic in the thread that records it.
    #[cfg(test)]
    PanickingLater,
    /// A microphone that never finishes closing.
    #[cfg(test)]
    Unclosing,
}

#[cfg(test)]
thread_local! {
    static IN_THIS_TEST: std::cell::Cell<Pretend> = const { std::cell::Cell::new(Pretend::Speech) };
}

/// A pretend device at work, until it's dropped.
pub(super) struct Running {
    stop: Arc<AtomicBool>,
    broken: Arc<AtomicBool>,
    #[cfg(test)]
    kind: Pretend,
}

impl Running {
    pub(super) fn is_broken(&self) -> bool {
        let broken = self.broken.load(Ordering::Relaxed);
        #[cfg(test)]
        assert!(!broken || self.kind != Pretend::PanickingLater, "asked for");
        broken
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
        #[cfg(test)]
        if self.kind == Pretend::Unclosing {
            hang();
        }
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
            "hangs" => Some(Pretend::Hanging),
            _ => Some(Pretend::Speech),
        }
    }

    pub(super) fn open_microphone(
        self,
        mut heard: impl FnMut(&[f32], usize) + Send + 'static,
    ) -> Result<Running, String> {
        if self == Pretend::None {
            return Err("there's no microphone".into());
        }
        self.before_it_opens();
        let mut at = 0;
        self.run("yapp-pretend-mic", move || {
            let block: Vec<f32> = match self {
                Pretend::Stuck => return,
                Pretend::Silent => vec![0.0; BLOCK],
                _ => (at..at + BLOCK).map(speech).collect(),
            };
            at += BLOCK;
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
        self.before_it_opens();
        #[cfg(test)]
        let mut turn = 0;
        self.run("yapp-pretend-speakers", move || {
            #[cfg(test)]
            if self == Pretend::Slow {
                turn = (turn + 1) % 10;
                if turn != 0 {
                    return;
                }
            }
            if self != Pretend::Stuck {
                fill(&mut [0.0; BLOCK * 2], 2);
            }
        })
    }

    fn before_it_opens(self) {
        match self {
            Pretend::Hanging => hang(),
            #[cfg(test)]
            Pretend::Late => {
                while !MAY_OPEN.load(Ordering::Relaxed) {
                    std::thread::sleep(BLOCK_TIME);
                }
            }
            #[cfg(test)]
            Pretend::Panicking => panic!("asked for"),
            _ => {}
        }
    }

    fn broken_after(self) -> Option<Duration> {
        match self {
            Pretend::Unplug => Some(UNPLUGGED_AFTER),
            #[cfg(test)]
            Pretend::PanickingLater => Some(Duration::from_millis(300)),
            _ => None,
        }
    }

    /// Runs `block` every 10 ms, catching up when it's late, as a device does.
    fn run(self, name: &str, mut block: impl FnMut() + Send + 'static) -> Result<Running, String> {
        let running = Running {
            stop: Arc::default(),
            broken: Arc::default(),
            #[cfg(test)]
            kind: self,
        };
        let (stop, broken) = (running.stop.clone(), running.broken.clone());
        let work = move || {
            let start = Instant::now();
            let mut done = Duration::ZERO;
            while !stop.load(Ordering::Relaxed) {
                if self.broken_after().is_some_and(|after| done >= after) {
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
}

/// Never comes back.
fn hang() -> ! {
    loop {
        std::thread::park();
    }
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
