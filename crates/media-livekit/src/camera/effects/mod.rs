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
//! **On a Mac with macOS 12 or later** Apple's outline finds the person ([`apple`]), for
//! every picture, and a picture waits a moment for its own; our model takes over when
//! Apple's is late or fails, and gives way again when it's back ([`finder`]). Everything
//! after that is the same for both.
//!
//! **On Windows 11** the same can be had from the Windows ML that's part of it, which runs
//! our own model in a fraction of the time ([`windows_ml`]). Off for now: `windows_ml::ON`.
//!
//! **Never unblurred.** Only [`CameraLook::None`], chosen by the person, sends frames
//! as captured. Otherwise a frame goes out composited with a mask made from a frame at
//! most [`ladder::FRESH`] (250 ms) older, or else *fully* blurred (an image background:
//! the image alone): before the first mask, after the frame's size changed, when masks
//! come late, when the segmenter is stuck, failed or panicked, after giving up, and right
//! after switching from None, and after a Mac slept. On the way from one finder to
//! the other the last mask goes on, by the same rule. So the room is never sent without
//! the effect, whatever the mask thread does; the tests in `tests.rs` check that against
//! slow, stuck, panicking and silent segmenters.

#[cfg(target_os = "macos")]
mod apple;
mod blur;
mod carry;
mod compositor;
#[cfg(test)]
mod edge_check;
mod finder;
mod frame;
mod ladder;
pub(crate) mod masks;
mod matte;
pub(crate) mod model;
mod scale;
mod tally;
#[cfg(test)]
mod tests;
#[cfg(target_os = "windows")]
mod windows_ml;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::VideoBuffer;
use yapp_client_core::call::{BackgroundPicture, CameraEffectFallback, CameraFinding, CameraLook};

use super::FPS;
use crate::capture::preview::next_due_every;
use compositor::{Background, Compositor, STRONG, radius};
use finder::{By, Finder, OWN};
pub(crate) use frame::I420;
use ladder::{FRESH, Ladder, STEPS};
use masks::{MakeSegmenter, Mask, MaskThread, Of};
use model::Selfie;
use tally::{Sent, Tally};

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

/// Says how the effect goes, now and then.
type TellFinding = Box<dyn Fn(CameraFinding) + Send>;

/// Says why the effect isn't running as chosen (`None`: it is again), when that changes.
pub(crate) type Tell = Arc<dyn Fn(Option<CameraEffectFallback>) + Send + Sync>;

/// What can find the person in a picture. Cheap to clone; nothing is loaded before an effect
/// needs it.
#[derive(Clone)]
pub(crate) struct Finders {
    ours: MakeSegmenter,
    /// The system's own, asked first where there is one.
    system: Option<MakeSegmenter>,
}

/// Those of this computer.
pub(crate) fn finders() -> Finders {
    Finders {
        #[cfg(target_os = "macos")]
        system: apple::outline(),
        #[cfg(target_os = "windows")]
        system: windows_ml::outline(),
        ..selfie()
    }
}

/// The published model alone, loaded on the mask thread.
pub(crate) fn selfie() -> Finders {
    Finders {
        ours: Arc::new(|| Ok(Box::new(Selfie::load()?))),
        system: None,
    }
}

/// How long a Mac has slept: `Instant` stands still meanwhile. It does on Linux too, where
/// nothing says so here: there is no camera there yet.
#[cfg(target_os = "macos")]
use apple::asleep;
#[cfg(not(target_os = "macos"))]
fn asleep() -> Duration {
    Duration::ZERO
}
/// Asleep for longer than this, whoever is in the picture may sit elsewhere.
const NAP: Duration = Duration::from_millis(50);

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
    /// The strength chosen, and the box radius that makes.
    Blur {
        strength: u8,
        radius: usize,
    },
    Image(Arc<BackgroundPicture>),
}

/// What asking for a mask of a frame came to.
#[derive(Default)]
struct Asked {
    /// It was asked for, and is still to come.
    asked: bool,
    /// The newest mask is of this very frame.
    own: bool,
}

/// One camera's effect: its mask thread, compositor, buffers and fallback state. Lives
/// in the camera's stage, used from the camera's thread.
pub(crate) struct Effects {
    looks: Looks,
    /// The look's number when last read.
    seen: Option<u64>,
    look: Look,
    finders: Finders,
    /// Which of them it is now, and the thread it works on.
    finder: Finder,
    masks: Option<MaskThread>,
    /// The system's, on the side, while it's ours.
    trial: Option<MaskThread>,
    /// The newest mask taken from the thread.
    mask: Option<Mask>,
    /// The size frames are captured and worked on at, and how often that changed: what a
    /// mask must have been made of to be used.
    sizes: [(usize, usize); 2],
    framing: u64,
    /// How long the last frame waited for its own mask.
    waited: Duration,
    /// When the mask thread may next be handed a picture.
    next_input: Option<Instant>,
    ladder: Ladder,
    /// How long it is since a moment, and how long the computer has slept so far: tests say
    /// so themselves.
    took: fn(Instant) -> Duration,
    asleep: fn() -> Duration,
    slept: Duration,
    compositor: Option<Compositor>,
    /// The background picture at the frame's size.
    image: Option<I420>,
    frame: I420,
    out: I420,
    told: Option<CameraEffectFallback>,
    tell: Tell,
    tally: Tally,
    tell_finding: TellFinding,
}

impl Effects {
    /// Follows `looks`; masks come from `finders`.
    pub(crate) fn new(looks: Looks, finders: Finders, tell: Tell) -> Self {
        Effects {
            looks,
            seen: None,
            look: Look::None,
            finder: Finder::new(finders.system.is_some()),
            finders,
            masks: None,
            trial: None,
            mask: None,
            sizes: [(0, 0); 2],
            framing: 0,
            waited: Duration::ZERO,
            next_input: None,
            took: |from| from.elapsed(),
            asleep,
            slept: asleep(),
            ladder: Ladder::default(),
            compositor: None,
            image: None,
            frame: I420::new(0, 0),
            out: I420::new(0, 0),
            told: None,
            tell,
            tally: Tally::default(),
            tell_finding: Box::new(|_| {}),
        }
    }

    /// Has `tell` hear how the effect goes, too.
    pub(crate) fn telling_finding(mut self, tell: impl Fn(CameraFinding) + Send + 'static) -> Self {
        self.tell_finding = Box::new(tell);
        self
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
            self.trial = None;
            self.mask = None;
            self.finder = Finder::new(self.finders.system.is_some());
            self.tally.over();
            self.say(None);
            return Applied::AsCaptured;
        }
        if self.ladder.retry_due(now) {
            // A fresh start: a stuck or broken thread is left behind.
            self.masks = None;
            self.mask = None;
        }
        let max = self.ladder.step().unwrap_or(STEPS[STEPS.len() - 1]).max;
        let began = Instant::now();
        if !self.frame.copy_from(buffer, max) {
            return Applied::Nothing;
        }
        self.fit((buffer.width() as usize, buffer.height() as usize));
        self.wake_up();
        self.waited = Duration::ZERO;
        let mut seen = match self.finder.by() {
            By::Own | By::Beside => self.ask_the_system(now),
            By::Ours => Asked::default(),
        };
        // Also right after the system's was given up.
        if self.finder.by() == By::Ours {
            self.try_the_system(now);
        }
        if self.finder.by() == By::Ours {
            seen.asked = self.ask_ours(now);
        }
        let fresh = self
            .mask
            .as_ref()
            .is_some_and(|mask| now.saturating_duration_since(mask.of.at) <= FRESH)
            && (self.finder.by() != By::Ours || self.ladder.step().is_some());
        let ours_late = !fresh && self.finder.by() == By::Ours;
        self.ladder.note(now, ours_late);
        self.say(self.ladder.fallback());

        let background = match &self.look {
            Look::Blur { radius, .. } => Background::Blur { radius: *radius },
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
            Some(mask) if fresh && seen.own => {
                compositor.composite_own(&self.frame, &mask.outline, &background, &mut self.out)
            }
            Some(mask) if fresh => {
                compositor.composite(&self.frame, &mask.outline, &background, &mut self.out)
            }
            _ => compositor.fully(&self.frame, &background, &mut self.out),
        }
        if seen.asked {
            // After the mask in hand was used, which is of the frame asked about before.
            compositor.asked();
        }
        // Waiting is no work: a smaller picture wouldn't shorten it.
        let worked = (self.took)(began).saturating_sub(self.waited);
        self.ladder.spent(worked);
        let sent = Sent {
            by: self.finder.by(),
            own: seen.own && fresh,
            waited: self.waited,
            strength: match &self.look {
                Look::Blur { strength, .. } => Some(*strength),
                Look::Image(_) | Look::None => None,
            },
            size: (self.out.width, self.out.height),
        };
        if let Some(finding) = self.tally.sent(now, sent) {
            (self.tell_finding)(finding);
        }
        Applied::Made(&self.out)
    }

    /// Asks our model for a mask of this frame, if one is due. Whether it was asked.
    fn ask_ours(&mut self, now: Instant) -> bool {
        if let Some(why) = self.masks.as_ref().and_then(MaskThread::broken) {
            tracing::debug!(%why, "camera effect: fully blurred until tried again");
            self.masks = None;
            self.mask = None;
            self.ladder.failed(now);
        }
        let Some(step) = self.ladder.step() else {
            return false;
        };
        let masks = self
            .masks
            .get_or_insert_with(|| MaskThread::start(self.finders.ours.clone(), self.took));
        let idle = masks.idle();
        // Taken before the next one is asked for, so none is lost or mixed up.
        if let Some(mask) = masks.take()
            && mask.of.framing == self.framing
        {
            self.mask = Some(mask);
        }
        let asked = idle && mask_due(&mut self.next_input, now, step.every);
        if asked {
            let framing = self.framing;
            masks.offer(Of { at: now, framing }, &self.frame);
        }
        asked
    }

    /// Asks the system for the outline of this frame, unless it's still at another, and
    /// waits a moment for it if that's likely to be worth it.
    fn ask_the_system(&mut self, now: Instant) -> Asked {
        let mut seen = Asked::default();
        let Some(make) = &self.finders.system else {
            self.finder.failed(now);
            return seen;
        };
        let masks = self.masks.get_or_insert_with(|| {
            self.finder.began(now);
            MaskThread::start(make.clone(), self.took)
        });
        let idle = masks.idle();
        let mut newest = masks.take();
        if let Some(mask) = &newest {
            self.finder.made(now, mask.took);
        }
        if idle {
            let framing = self.framing;
            masks.offer(Of { at: now, framing }, &self.frame);
            seen.asked = true;
            if self.finder.waits() {
                let from = Instant::now();
                masks.wait(OWN);
                self.waited = from.elapsed();
                if let Some(mask) = masks.take() {
                    self.finder.made(now, mask.took);
                    newest = Some(mask);
                    (seen.own, seen.asked) = (true, false);
                }
            }
        }
        if let Some(mask) = newest
            && mask.of.framing == self.framing
        {
            self.mask = Some(mask);
        }
        if let Some(why) = masks.broken() {
            tracing::debug!(%why, "camera effect: the system's outline failed, ours takes over");
            self.finder.failed(now);
        } else if let Some(long) = masks.waiting(now) {
            self.finder.unanswered(now, long);
        }
        if self.finder.by() == By::Ours {
            // The mask in hand goes on until ours comes, or until it's too old.
            self.masks = None;
            self.next_input = None;
            seen.asked = false;
        }
        seen
    }

    /// While it's ours: has the system make an outline on the side now and then, which
    /// nobody sees, and goes back to it once those are quick.
    fn try_the_system(&mut self, now: Instant) {
        if let Some(trial) = &self.trial {
            let took = match (trial.take(), trial.waiting(now)) {
                (Some(mask), _) => Some(Some(mask.took)),
                (None, Some(long)) if self.finder.try_failed(long) => Some(None),
                _ => trial.broken().map(|_| None),
            };
            if let Some(took) = took {
                if self.finder.tried(now, took) {
                    self.masks = self.trial.take();
                    self.ladder = Ladder::default();
                    return;
                }
                if !self.finder.trying() {
                    self.trial = None;
                }
            }
        }
        let Some(make) = &self.finders.system else {
            return;
        };
        if self.trial.as_ref().is_none_or(MaskThread::idle) && self.finder.trial_due(now) {
            let framing = self.framing;
            self.trial
                .get_or_insert_with(|| MaskThread::start(make.clone(), self.took))
                .offer(Of { at: now, framing }, &self.frame);
        }
    }

    /// No mask from before a Mac slept is used: `Instant` stood still, so it would pass for a
    /// fresh one.
    fn wake_up(&mut self) {
        let slept = (self.asleep)();
        if slept.saturating_sub(self.slept) > NAP {
            self.reframe();
        }
        self.slept = slept;
    }

    /// The masks there are, and the one being made, fit no frame from here on.
    fn reframe(&mut self) {
        self.framing += 1;
        self.mask = None;
        self.next_input = None;
    }

    /// Takes up a new look, if there is one.
    fn follow_look(&mut self) {
        let Some((seen, look)) = self.looks.newer_than(self.seen) else {
            return;
        };
        self.seen = Some(seen);
        self.look = match look {
            CameraLook::None => Look::None,
            CameraLook::Blur(strength) => Look::Blur {
                strength: strength.get(),
                radius: radius(strength),
            },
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
            self.reframe();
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
