//! The mask thread: the segmenter runs here, never on the camera's thread, which never
//! waits for it (camera plan, "Effects → The pipeline"), but for a moment where the system
//! finds the person ([`MaskThread::wait`]).
//!
//! One input slot, no queue: the camera hands a picture over only while the thread is
//! idle, and a newer one replaces one not yet taken. The newest mask waits to be taken.
//! The thread runs at normal priority (a Mac's own outline a little above, `apple.rs`), below
//! noise suppression's raised one: voice wins.
//! A segmenter that fails to load, errs or panics breaks the thread, which says so and
//! ends ([`MaskThread::broken`]); one that never returns is just never fresh, which the
//! caller notices by the age of the newest mask. Dropping a [`MaskThread`] never waits
//! for the segmenter.

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use super::frame::I420;

/// How much of each pixel is person (0 = background, 255 = person), at the size whoever
/// found them says: it covers the whole frame, whatever its shape.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Outline {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) pixels: Vec<u8>,
}

impl Outline {
    pub(crate) fn new(w: usize, h: usize, pixels: Vec<u8>) -> Self {
        assert_eq!(pixels.len(), w * h);
        Outline { w, h, pixels }
    }
}

/// What finds the person in a frame.
pub(crate) trait Segmenter: Send {
    fn segment(&mut self, frame: &I420, of: Of) -> Result<Outline, String>;
}

/// Makes a segmenter, on the mask thread.
pub(crate) type MakeSegmenter = Arc<dyn Fn() -> Result<Box<dyn Segmenter>, String> + Send + Sync>;

/// The frame a mask is made from.
#[derive(Clone, Copy)]
pub(crate) struct Of {
    /// When it was captured.
    pub(crate) at: Instant,
    /// Which framing it has: a mask fits no frame of another one.
    pub(crate) framing: u64,
}

/// A mask, and the frame it was made from.
pub(crate) struct Mask {
    pub(crate) outline: Outline,
    pub(crate) of: Of,
    /// How long it took, from when the frame was handed over.
    pub(crate) took: Duration,
}

#[derive(Default)]
struct Slots {
    /// The newest picture handed over and not yet taken, and its frame.
    input: Option<(I420, Of)>,
    /// The last input it's done with, to be filled again.
    spare: Option<I420>,
    /// The thread is making a mask.
    busy: bool,
    /// When the picture it holds or works on was handed over.
    since: Option<Instant>,
    /// When that one was captured.
    captured: Option<Instant>,
    /// The newest mask, not yet taken.
    mask: Option<Mask>,
    /// Why the thread ended, if it did by itself.
    broken: Option<String>,
    /// Asked to end.
    stop: bool,
}

#[derive(Default)]
struct Shared {
    slots: Mutex<Slots>,
    wake: Condvar,
    /// A mask is there, or never will be.
    made: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A mask thread, running until dropped or broken.
pub(crate) struct MaskThread {
    shared: Arc<Shared>,
}

impl MaskThread {
    /// Starts the thread, which makes its segmenter with `make` first. `took` says how long
    /// it is since a moment.
    pub(crate) fn start(make: MakeSegmenter, took: fn(Instant) -> Duration) -> MaskThread {
        let shared = Arc::new(Shared::default());
        let on_thread = shared.clone();
        let started = thread::Builder::new()
            .name("yapp-camera-mask".into())
            .spawn(move || run(&on_thread, &make, took));
        if let Err(e) = started {
            shared.lock().broken = Some(format!("starting its thread: {e}"));
        }
        MaskThread { shared }
    }

    /// Whether it would start on a picture now: neither busy nor holding one.
    pub(crate) fn idle(&self) -> bool {
        let slots = self.shared.lock();
        !slots.busy && slots.input.is_none() && slots.broken.is_none()
    }

    /// Hand over the frame `of`; it replaces one not yet taken.
    pub(crate) fn offer(&self, of: Of, frame: &I420) {
        let spare = self.shared.lock().spare.take();
        let mut input = spare.unwrap_or_else(|| I420::new(0, 0));
        input.clone_from(frame);
        let mut slots = self.shared.lock();
        slots.captured = Some(of.at);
        slots.input = Some((input, of));
        slots.since = Some(Instant::now());
        self.shared.wake.notify_one();
    }

    /// Waits for the mask of what was handed over last, `most` at the longest.
    pub(crate) fn wait(&self, most: Duration) {
        let slots = self.shared.lock();
        let waits = |slots: &mut Slots| slots.since.is_some() && slots.broken.is_none();
        drop(self.shared.made.wait_timeout_while(slots, most, waits));
    }

    /// How long before the picture captured `now` the one was that still has no mask.
    pub(crate) fn waiting(&self, now: Instant) -> Option<Duration> {
        let captured = self.shared.lock().captured;
        captured.map(|at| now.saturating_duration_since(at))
    }

    /// The newest mask, if one came since last asked.
    pub(crate) fn take(&self) -> Option<Mask> {
        self.shared.lock().mask.take()
    }

    /// Whether a mask came that hasn't been taken.
    #[cfg(test)]
    pub(super) fn has_mask(&self) -> bool {
        self.shared.lock().mask.is_some()
    }

    /// Why the thread ended by itself (its segmenter failed or panicked), if it did.
    pub(crate) fn broken(&self) -> Option<String> {
        self.shared.lock().broken.clone()
    }
}

impl Drop for MaskThread {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
    }
}

fn run(shared: &Shared, make: &MakeSegmenter, took: fn(Instant) -> Duration) {
    let made = panic::catch_unwind(AssertUnwindSafe(|| make()))
        .unwrap_or_else(|_| Err("it panicked while loading".into()));
    let mut segmenter = match made {
        Ok(segmenter) => segmenter,
        Err(e) => return break_with(shared, format!("the segmenter didn't load: {e}")),
    };
    loop {
        let (input, of) = {
            let mut slots = shared.lock();
            loop {
                if slots.stop {
                    return;
                }
                if let Some(input) = slots.input.take() {
                    slots.busy = true;
                    break input;
                }
                slots = shared.wake.wait(slots).unwrap_or_else(|p| p.into_inner());
            }
        };
        let ran = panic::catch_unwind(AssertUnwindSafe(|| segmenter.segment(&input, of)))
            .unwrap_or_else(|_| Err("it panicked".into()));
        let outline = match ran {
            Ok(outline) => outline,
            Err(e) => return break_with(shared, format!("the segmenter failed: {e}")),
        };
        let mut slots = shared.lock();
        slots.busy = false;
        let took = slots.since.map_or(Duration::ZERO, took);
        if slots.input.is_none() {
            (slots.since, slots.captured) = (None, None);
        }
        slots.spare = Some(input);
        slots.mask = Some(Mask { outline, of, took });
        shared.made.notify_all();
    }
}

fn break_with(shared: &Shared, why: String) {
    tracing::error!(error = %why, "camera effect: the mask thread stopped");
    let mut slots = shared.lock();
    slots.busy = false;
    slots.broken = Some(why);
    shared.made.notify_all();
}
