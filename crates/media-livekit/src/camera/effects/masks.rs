//! The mask thread: the segmenter runs here, never on the camera's thread, which never
//! waits for it (camera plan, "Effects → The pipeline").
//!
//! One input slot, no queue: the camera hands a picture over only while the thread is
//! idle, and a newer one replaces one not yet taken. The newest mask waits to be taken.
//! The thread runs at normal priority, below noise suppression's raised one: voice wins.
//! A segmenter that fails to load, errs or panics breaks the thread, which says so and
//! ends ([`MaskThread::broken`]); one that never returns is just never fresh, which the
//! caller notices by the age of the newest mask. Dropping a [`MaskThread`] never waits
//! for the segmenter.

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Instant;

use super::model::{MASK_H, MASK_W};

/// What turns the model's input (`MASK_W`×`MASK_H` RGB in 0..1) into a person mask
/// (0 = background, 255 = person).
pub(crate) trait Segmenter: Send {
    fn segment(&mut self, input: &[f32], mask: &mut [u8]) -> Result<(), String>;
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
    pub(crate) pixels: Vec<u8>,
    pub(crate) of: Of,
}

#[derive(Default)]
struct Slots {
    /// The newest picture handed over and not yet taken, and its frame.
    input: Option<(Vec<f32>, Of)>,
    /// The last input it's done with, to be filled again.
    spare: Vec<f32>,
    /// The thread is making a mask.
    busy: bool,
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
    /// Starts the thread, which makes its segmenter with `make` first.
    pub(crate) fn start(make: MakeSegmenter) -> MaskThread {
        let shared = Arc::new(Shared::default());
        let on_thread = shared.clone();
        let started = thread::Builder::new()
            .name("yapp-camera-mask".into())
            .spawn(move || run(&on_thread, &make));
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

    /// Hand over a picture of the frame `of`, which `fill` puts into the model's input; it
    /// replaces one not yet taken.
    pub(crate) fn offer(&self, of: Of, fill: impl FnOnce(&mut [f32])) {
        let mut input = std::mem::take(&mut self.shared.lock().spare);
        input.resize(MASK_W * MASK_H * 3, 0.0);
        fill(&mut input);
        self.shared.lock().input = Some((input, of));
        self.shared.wake.notify_one();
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

fn run(shared: &Shared, make: &MakeSegmenter) {
    let made = panic::catch_unwind(AssertUnwindSafe(|| make()))
        .unwrap_or_else(|_| Err("it panicked while loading".into()));
    let mut segmenter = match made {
        Ok(segmenter) => segmenter,
        Err(e) => return break_with(shared, format!("the segmenter didn't load: {e}")),
    };
    let mut mask = vec![0u8; MASK_W * MASK_H];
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
        let ran = panic::catch_unwind(AssertUnwindSafe(|| segmenter.segment(&input, &mut mask)))
            .unwrap_or_else(|_| Err("it panicked".into()));
        if let Err(e) = ran {
            return break_with(shared, format!("the segmenter failed: {e}"));
        }
        let mut slots = shared.lock();
        slots.busy = false;
        slots.spare = input;
        slots.mask = Some(Mask {
            pixels: mask.clone(),
            of,
        });
    }
}

fn break_with(shared: &Shared, why: String) {
    tracing::error!(error = %why, "camera effect: the mask thread stopped");
    let mut slots = shared.lock();
    slots.busy = false;
    slots.broken = Some(why);
}
