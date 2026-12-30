//! Blur and backgrounds, applied on this device before any frame is sent (camera plan,
//! "Effects", slice 5). Every camera frame passes through [`Effects::apply`] in the
//! stage ([`super::stage`]), the one door to the track.
//!
//! **Per frame**, with an effect on: the frame becomes I420 (scaled down if the machine
//! is slow, [`ladder`]); if the mask thread ([`masks`]) is idle and a mask is due (10 a
//! second to start), it gets the model's small input from this frame; the frame is
//! composited at once with the newest mask ([`compositor`]), never waiting for one: the
//! mask is carried along with the person from the frame it was made of ([`carry`]) and
//! fitted to the picture's own edges ([`matte`]).
//!
//! **Never unblurred.** Only [`CameraLook::None`], chosen by the person, sends frames
//! as captured. Otherwise a frame goes out composited with a mask made from a frame at
//! most [`ladder::FRESH`] (250 ms) older, or else *fully* blurred (an image background:
//! the image alone): before the first mask, after the frame's size changed, when masks
//! come late, when the segmenter is stuck, failed or panicked, after giving up, and right
//! after switching from None. So the room is never sent without the effect, whatever the
//! mask thread does; the tests in `tests.rs` check that against slow, stuck, panicking
//! and silent segmenters.

mod blur;
mod carry;
mod compositor;
#[cfg(test)]
mod edge_check;
mod frame;
mod ladder;
pub(crate) mod masks;
mod matte;
pub(crate) mod model;
mod scale;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::VideoBuffer;
use yapp_client_core::call::{BackgroundPicture, BlurStrength, CameraEffectFallback, CameraLook};

use super::FPS;
use crate::capture::preview::next_due_every;
use compositor::{Background, Compositor, LIGHT, STRONG, model_input};
pub(crate) use frame::I420;
use ladder::{FRESH, Ladder, STEPS};
use masks::{MakeSegmenter, Mask, MaskThread, Of};
use model::Selfie;

/// The look for a camera's frames, shared by the call (which sets it) and each camera's
/// stage (which follows it from its next frame). Strong blur until set. Cheap to clone.
#[derive(Clone, Default)]
pub(crate) struct Looks(Arc<Mutex<(u64, CameraLook)>>);

impl Looks {
    pub(crate) fn set(&self, look: CameraLook) {
        let mut now = self.lock();
        *now = (now.0 + 1, look);
    }

    /// The look, if it changed since `seen` (its number then).
    fn newer_than(&self, seen: Option<u64>) -> Option<(u64, CameraLook)> {
        let now = self.lock();
        (Some(now.0) != seen).then(|| now.clone())
    }

    fn lock(&self) -> MutexGuard<'_, (u64, CameraLook)> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Says why the effect isn't running as chosen (`None`: it is again), when that changes.
pub(crate) type Tell = Arc<dyn Fn(Option<CameraEffectFallback>) + Send + Sync>;

/// The published model, loaded on the mask thread.
pub(crate) fn selfie() -> MakeSegmenter {
    Arc::new(|| Ok(Box::new(Selfie::load()?)))
}

/// What became of a frame.
pub(crate) enum Applied<'a> {
    /// Send it as captured: the person chose no effect.
    AsCaptured,
    /// Send this instead.
    Made(&'a I420),
    /// Send nothing: too small a picture to work on.
    Nothing,
}

enum Look {
    None,
    Blur { radius: usize },
    Image(Arc<BackgroundPicture>),
}

/// One camera's effect: its mask thread, compositor, buffers and fallback state. Lives
/// in the camera's stage, used from the camera's thread.
pub(crate) struct Effects {
    looks: Looks,
    /// The look's number when last read.
    seen: Option<u64>,
    look: Look,
    make: MakeSegmenter,
    masks: Option<MaskThread>,
    /// The newest mask taken from the thread.
    mask: Option<Mask>,
    /// The size frames are captured and worked on at, and how often that changed: what a
    /// mask must have been made of to be used.
    sizes: [(usize, usize); 2],
    framing: u64,
    /// When the mask thread may next be handed a picture.
    next_input: Option<Instant>,
    ladder: Ladder,
    /// How long it is since a moment: tests say so themselves.
    took: fn(Instant) -> Duration,
    compositor: Option<Compositor>,
    /// The background picture at the frame's size.
    image: Option<I420>,
    frame: I420,
    out: I420,
    told: Option<CameraEffectFallback>,
    tell: Tell,
}

impl Effects {
    /// Follows `looks`; masks come from segmenters `make` makes.
    pub(crate) fn new(looks: Looks, make: MakeSegmenter, tell: Tell) -> Self {
        Effects {
            looks,
            seen: None,
            look: Look::None,
            make,
            masks: None,
            mask: None,
            sizes: [(0, 0); 2],
            framing: 0,
            next_input: None,
            took: |from| from.elapsed(),
            ladder: Ladder::default(),
            compositor: None,
            image: None,
            frame: I420::new(0, 0),
            out: I420::new(0, 0),
            told: None,
            tell,
        }
    }

    /// No effect, for tests of what isn't about effects.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        let looks = Looks::default();
        looks.set(CameraLook::None);
        Effects::new(looks, selfie(), Arc::new(|_| {}))
    }

    /// The frame `buffer`, captured `now`, as it is to be sent.
    pub(crate) fn apply(&mut self, buffer: &dyn VideoBuffer, now: Instant) -> Applied<'_> {
        self.follow_look();
        if matches!(self.look, Look::None) {
            self.masks = None;
            self.mask = None;
            self.say(None);
            return Applied::AsCaptured;
        }
        if self.ladder.retry_due(now) {
            // A fresh start: a stuck or broken thread is left behind.
            self.masks = None;
            self.mask = None;
        }
        if let Some(why) = self.masks.as_ref().and_then(MaskThread::broken) {
            tracing::debug!(%why, "camera effect: fully blurred until tried again");
            self.masks = None;
            self.mask = None;
            self.ladder.failed(now);
        }
        let step = self.ladder.step();
        let max = step.unwrap_or(STEPS[STEPS.len() - 1]).max;
        let began = Instant::now();
        if !self.frame.copy_from(buffer, max) {
            return Applied::Nothing;
        }
        self.fit((buffer.width() as usize, buffer.height() as usize));
        let mut asked = false;
        if let Some(step) = step {
            let make = &self.make;
            let masks = self
                .masks
                .get_or_insert_with(|| MaskThread::start(make.clone()));
            let idle = masks.idle();
            // Taken before the next one is asked for, so none is lost or mixed up.
            if let Some(mask) = masks.take()
                && mask.of.framing == self.framing
            {
                self.mask = Some(mask);
            }
            if idle && mask_due(&mut self.next_input, now, step.every) {
                let framing = self.framing;
                masks.offer(Of { at: now, framing }, |input| {
                    model_input(&self.frame, input);
                });
                asked = true;
            }
        }
        let fresh = match (&self.mask, step) {
            (Some(mask), Some(_)) => now.saturating_duration_since(mask.of.at) <= FRESH,
            _ => false,
        };
        self.ladder.note(now, !fresh);
        self.say(self.ladder.fallback());

        let background = match &self.look {
            Look::Blur { radius } => Background::Blur { radius: *radius },
            Look::Image(_) => match &self.image {
                Some(image) => Background::Image(image),
                None => Background::Blur { radius: STRONG },
            },
            Look::None => return Applied::AsCaptured,
        };
        let Some(compositor) = self.compositor.as_mut() else {
            return Applied::Nothing;
        };
        match &self.mask {
            Some(mask) if fresh => {
                compositor.composite(&self.frame, &mask.pixels, &background, &mut self.out)
            }
            _ => compositor.fully(&self.frame, &background, &mut self.out),
        }
        if asked {
            // After the mask in hand was used, which is of the frame asked about before.
            compositor.asked();
        }
        self.ladder.spent((self.took)(began));
        Applied::Made(&self.out)
    }

    /// Takes up a new look, if there is one.
    fn follow_look(&mut self) {
        let Some((seen, look)) = self.looks.newer_than(self.seen) else {
            return;
        };
        self.seen = Some(seen);
        self.look = match look {
            CameraLook::None => Look::None,
            CameraLook::Blur(BlurStrength::Light) => Look::Blur { radius: LIGHT },
            CameraLook::Blur(BlurStrength::Strong) => Look::Blur { radius: STRONG },
            CameraLook::Image(picture) => Look::Image(picture),
        };
        self.image = None;
        // Chosen anew: another chance at full speed, as noise suppression gives.
        self.ladder = Ladder::default();
        self.next_input = None;
    }

    /// The compositor and the background picture at the size of the frame, which was
    /// `captured` at another perhaps. Once either changes, no mask made before is used:
    /// its outline would lie elsewhere on the new picture and let the room through.
    fn fit(&mut self, captured: (usize, usize)) {
        let size = (self.frame.width, self.frame.height);
        if self.sizes != [captured, size] {
            self.sizes = [captured, size];
            self.framing += 1;
            self.mask = None;
            self.next_input = None;
        }
        if self.compositor.as_ref().map(Compositor::size) != Some(size) {
            self.compositor = Some(Compositor::new(size.0, size.1));
            self.out = I420::new(size.0, size.1);
            self.image = None;
        }
        if let (Look::Image(picture), None) = (&self.look, &self.image) {
            self.image = Some(I420::from_picture(picture, size.0, size.1));
        }
    }

    fn say(&mut self, fallback: Option<CameraEffectFallback>) {
        if self.told != fallback {
            self.told = fallback;
            (self.tell)(fallback);
        }
    }
}

/// Whether a mask of the frame captured `now` is due, one being wanted `every` so often.
/// If so, `next` is counted from when this one was due. A frame that comes less than half
/// a frame early counts as in time: the one after it would be later still.
fn mask_due(next: &mut Option<Instant>, now: Instant, every: Duration) -> bool {
    let half_a_frame = Duration::from_secs(1) / (2 * FPS);
    let due = next.is_none_or(|due| now + half_a_frame >= due);
    if due {
        *next = Some(next_due_every(*next, now, every));
    }
    due
}
