//! A pretend microphone and speakers, for tests and for walking on screen through voice
//! messages, Settings › Voice and calls in silence: debug builds only. They stand in
//! whenever this run may touch no real ones ([`real_devices`]), as something like speech
//! unless `YAPP_TEST_MICROPHONE` says what else:
//! - `1`: something like speech, for as long as it's open;
//! - `silent`: nothing but silence, as from a microphone the system doesn't let us have;
//! - `unplug`: speech, and it's pulled out after three seconds, as the speakers are;
//! - `none`: there's no microphone (and no speakers);
//! - `stuck`: the microphone opens and never gives a sound, not even silence, and the
//!   speakers never take one;
//! - `hangs`: neither opens before twenty seconds have passed;
//! - `asks`: the system hasn't asked about the microphone yet, and is told yes ten seconds
//!   after it does;
//! - `denied`: it has been told no.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use yapp_media_livekit::capture::Permission;
use yapp_media_livekit::{Headless, SAMPLE_RATE, SAMPLES_PER_FRAME, Say};

use super::streams::denied;
#[cfg(not(test))]
use crate::real_devices;

/// The variable that says which.
pub(crate) const VAR: &str = "YAPP_TEST_MICROPHONE";

pub(crate) const RATE: u32 = SAMPLE_RATE;
/// 10 ms, as devices give and take sound.
const BLOCK: usize = SAMPLES_PER_FRAME;
const BLOCK_TIME: Duration = Duration::from_millis(10);
const UNPLUGGED_AFTER: Duration = Duration::from_secs(3);
/// [`Pretend::Late`] opens once this is set. One test uses it.
#[cfg(test)]
pub(crate) static MAY_OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pretend {
    Speech,
    Silent,
    Unplug,
    None,
    Stuck,
    /// Speech, and all but the last second of a whole recording is there from the start.
    #[cfg(test)]
    NearlyFull,
    /// Speech, and encoding it takes longer than saying it.
    #[cfg(test)]
    SlowToEncode,
    /// Speech, and the line you set for your microphone fails.
    #[cfg(test)]
    LineFails,
    /// Speakers at a tenth of the speed: what plays on them outlasts a slow machine's test.
    #[cfg(test)]
    Slow,
    /// They hang in opening: for good in tests.
    Hanging,
    Asks,
    Denied,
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

/// How long `hangs` does.
const HANGS_FOR: Duration = Duration::from_secs(20);
/// How long `asks` waits for its answer.
#[cfg(not(test))]
const ANSWERED_AFTER: Duration = Duration::from_secs(10);

thread_local! {
    /// What the pretend system is told about the microphone, and when.
    static ANSWER: Cell<Option<(Instant, bool)>> = const { Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    static IN_THIS_TEST: Cell<Pretend> = const { Cell::new(Pretend::Speech) };
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

/// Answer the system's question in this test, which must have been asked.
#[cfg(test)]
pub(crate) fn answer(yes: bool) {
    assert!(ASKED.get(), "nobody asked");
    ANSWER.set(Some((Instant::now(), yes)));
}

/// A pretend device at work, until it's dropped.
pub(crate) struct Running {
    stop: Arc<AtomicBool>,
    broken: Arc<AtomicBool>,
    #[cfg(test)]
    kind: Pretend,
}

impl Running {
    pub(crate) fn is_broken(&self) -> bool {
        let broken = self.broken.load(Ordering::Relaxed);
        #[cfg(test)]
        assert!(!broken || self.kind != Pretend::PanickingLater, "asked for");
        broken
    }
}

#[cfg(test)]
impl Running {
    /// What says whether it's open still.
    pub(crate) fn is_open(&self) -> impl Fn() -> bool + use<> {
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
    pub(crate) fn in_this_test(self) {
        IN_THIS_TEST.set(self);
    }

    /// What stands in, if real ones may not be touched: what the environment asks for, or
    /// speech. In tests what [`Self::in_this_test`] did, else speech.
    pub(crate) fn wanted() -> Option<Pretend> {
        #[cfg(test)]
        return Some(IN_THIS_TEST.get());
        #[cfg(not(test))]
        (!real_devices::allowed()).then(|| {
            let asked = std::env::var(VAR).unwrap_or_default();
            Self::named(&asked).unwrap_or(Pretend::Speech)
        })
    }

    /// Anything unknown is speech rather than nothing: a typing error must not open the
    /// real microphone.
    pub(crate) fn named(value: &str) -> Option<Pretend> {
        match value.trim() {
            "" | "0" => None,
            "silent" => Some(Pretend::Silent),
            "unplug" => Some(Pretend::Unplug),
            "none" => Some(Pretend::None),
            "stuck" => Some(Pretend::Stuck),
            "hangs" => Some(Pretend::Hanging),
            "asks" => Some(Pretend::Asks),
            "denied" => Some(Pretend::Denied),
            _ => Some(Pretend::Speech),
        }
    }

    /// What it hears, for a call too.
    pub(crate) fn says(self) -> Say {
        match self {
            Pretend::Silent | Pretend::None | Pretend::Stuck | Pretend::Denied => {
                Arc::new(|_, frame| frame.fill(0))
            }
            _ => Headless::speech(),
        }
    }

    pub(crate) fn permission(self) -> Permission {
        match (self, ANSWER.get()) {
            (Pretend::Denied, _) => Permission::Denied,
            (Pretend::Asks, Some((at, yes))) if at <= Instant::now() => match yes {
                true => Permission::Granted,
                false => Permission::Denied,
            },
            (Pretend::Asks, _) => Permission::NotAsked,
            _ => Permission::Granted,
        }
    }

    pub(crate) fn ask(self) {
        #[cfg(test)]
        ASKED.set(true);
        #[cfg(not(test))]
        if ANSWER.get().is_none() {
            ANSWER.set(Some((Instant::now() + ANSWERED_AFTER, true)));
        }
    }

    pub(crate) fn open_microphone(
        self,
        mut heard: impl FnMut(&[f32], usize) + Send + 'static,
    ) -> Result<Running, String> {
        match self {
            Pretend::None => return Err("there's no microphone".into()),
            Pretend::Denied => return Err(denied(std::env::consts::OS).to_owned()),
            _ => {}
        }
        self.before_it_opens();
        let (say, mut n) = (self.says(), 0);
        self.run("yapp-pretend-mic", move || {
            if self == Pretend::Stuck {
                return;
            }
            let mut block = [0; BLOCK];
            say(n, &mut block);
            n += 1;
            heard(&block.map(|s| f32::from(s) / 32_768.0), 1);
        })
    }

    pub(crate) fn open_speakers(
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
            Pretend::Hanging if cfg!(test) => hang(),
            Pretend::Hanging => std::thread::sleep(HANGS_FOR),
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
                // One at a time: a slow computer may never catch up.
                if done <= start.elapsed() {
                    block();
                    done += BLOCK_TIME;
                } else {
                    std::thread::sleep(BLOCK_TIME);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Where each block takes longer than its 10 ms, there's always one more to catch up on.
    #[test]
    fn a_slow_computer_can_still_unplug_and_close_it() {
        let wait_until = |done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(20), "it goes on");
                std::thread::sleep(BLOCK_TIME);
            }
        };
        let slow = || std::thread::sleep(BLOCK_TIME * 3 / 2);
        let unplugged = Pretend::PanickingLater.run("unplugged", slow);
        let unplugged = unplugged.expect("a thread");
        wait_until(&|| unplugged.broken.load(Ordering::Relaxed));

        let in_use = Arc::new(());
        let user = in_use.clone();
        let closed = Pretend::Speech.run("closed", move || {
            let _ = &user;
            slow();
        });
        std::thread::sleep(BLOCK_TIME * 5);
        drop(closed.expect("a thread"));
        wait_until(&|| Arc::strong_count(&in_use) == 1);
    }

    #[test]
    fn a_typing_error_never_opens_the_real_microphone() {
        assert_eq!(Pretend::named(""), None);
        assert_eq!(Pretend::named("0"), None);
        assert_eq!(Pretend::named("1"), Some(Pretend::Speech));
        assert_eq!(Pretend::named(" unplug "), Some(Pretend::Unplug));
        assert_eq!(Pretend::named("silnet"), Some(Pretend::Speech));
    }
}
