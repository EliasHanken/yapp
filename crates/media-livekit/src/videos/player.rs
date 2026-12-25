//! Playing a video in step: what the speakers have played is the time, and each picture is
//! shown when that time reaches it. Without sound the clock on the wall is the time.
//!
//! Two sides, as with voice messages (`crate::clips::Player`): the [`Player`] decodes ahead
//! on a thread of its owner's, the [`Speakers`] hand the sound out on their audio thread,
//! and a lock-free queue between them lets neither wait for the other.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{Decoder, Frame, Refused};

/// Pictures decoded and not due yet. At 4K each is 12 MB.
const WAITING: usize = 4;
/// How far ahead of the speakers the sound is decoded.
const AHEAD_MS: u64 = 400;
/// What's cut off fades out this fast, and what begins fades in: a cut would click.
const FADE_MS: f32 = 5.0;
/// Sound this close to where it's due is in step.
const IN_STEP: Duration = Duration::from_millis(20);
/// How long the last picture stays, at least.
const LAST_SHOWS: Duration = Duration::from_millis(33);
/// Quieter than this nobody hears it, nor would a call.
const AUDIBLE: f32 = 0.001;
/// The longest [`Player::rests_for`]: sound has to be decoded meanwhile.
const REST: Duration = Duration::from_millis(50);

/// Opens the video from a place in it.
pub type Open = Box<dyn FnMut(Duration) -> Result<Box<dyn Decoder>, Refused>>;

/// The decoding side.
pub struct Player {
    open: Open,
    decoder: Box<dyn Decoder>,
    frames: VecDeque<Frame>,
    no_more_frames: bool,
    /// The next picture is shown whatever the time: it's the first from where it is now.
    is_first: bool,
    /// When the last picture handed out was due.
    last: Duration,
    clock: Clock,
}

/// Nothing to decode.
struct Closed;

impl Decoder for Closed {
    fn frame(&mut self) -> Result<Option<Frame>, Refused> {
        Ok(None)
    }

    fn sound(&mut self) -> Result<Option<super::Sound>, Refused> {
        Ok(None)
    }

    fn goes_on(&self) -> bool {
        false
    }
}

enum Clock {
    /// Runs from the first picture on.
    Wall {
        from: Duration,
        since: Option<Instant>,
    },
    Sound(Queue),
}

/// The sound on its way to the speakers.
struct Queue {
    /// Samples a second and channel.
    rate: u64,
    queue: rtrb::Producer<f32>,
    /// How many samples went into the queue.
    queued: u64,
    /// Decoded and not in the queue yet, after so many samples of silence.
    left: VecDeque<f32>,
    silence: u64,
    /// Where it began, or last jumped to, and what was queued and silent by then.
    from: Duration,
    queued_before: u64,
    silent_before: u64,
    /// The stretches of it that aren't silence and may not have been heard yet, counted as
    /// `queued` is.
    loud: VecDeque<Range<u64>>,
    heard: Arc<Heard>,
}

/// What the two sides tell each other.
#[derive(Default)]
struct Heard {
    /// Samples taken out of the queue so far.
    taken: AtomicU64,
    /// Those before this aren't to be heard any more: it plays from elsewhere now.
    dropped: AtomicU64,
    /// There's no more sound: silence from here on is time going by, too.
    is_over: AtomicBool,
    /// Samples of that silence, for each channel.
    silent: AtomicU64,
}

/// The speakers' side.
pub struct Speakers {
    queue: rtrb::Consumer<f32>,
    heard: Arc<Heard>,
    /// How loud it is now, from 0 to 1, and how much that changes per frame in a fade.
    loud: f32,
    fade: f32,
    muted: bool,
    stopped: bool,
}

impl Player {
    /// Plays what `open` opens, `from` this far in, by the clock on the wall.
    pub fn silent(mut open: Open, from: Duration) -> Result<Player, Refused> {
        let decoder = open(from)?;
        Ok(Player::with(
            open,
            decoder,
            Clock::Wall { from, since: None },
        ))
    }

    /// As [`Self::silent`], in step with its sound on speakers at `rate`.
    pub fn new(mut open: Open, from: Duration, rate: u32) -> Result<(Player, Speakers), Refused> {
        let decoder = open(from)?;
        let rate = u64::from(rate.max(1));
        let (queue, waiting) = rtrb::RingBuffer::new((rate * 2 * AHEAD_MS / 1000) as usize);
        let heard = Arc::new(Heard::default());
        let clock = Clock::Sound(Queue {
            rate,
            queue,
            queued: 0,
            left: VecDeque::new(),
            silence: 0,
            from,
            queued_before: 0,
            silent_before: 0,
            loud: VecDeque::new(),
            heard: heard.clone(),
        });
        let speakers = Speakers {
            queue: waiting,
            heard,
            loud: 0.0,
            fade: 1_000.0 / (FADE_MS * rate as f32),
            muted: false,
            stopped: false,
        };
        Ok((Player::with(open, decoder, clock), speakers))
    }

    fn with(open: Open, decoder: Box<dyn Decoder>, clock: Clock) -> Player {
        Player {
            open,
            decoder,
            frames: VecDeque::new(),
            no_more_frames: false,
            is_first: true,
            last: Duration::ZERO,
            clock,
        }
    }

    /// Go on `to` this far in. What was decoded ahead is neither shown nor heard.
    pub fn seek(&mut self, to: Duration) -> Result<(), Refused> {
        if !self.decoder.goes_on() {
            self.decoder = Box::new(Closed);
        }
        self.decoder = (self.open)(to)?;
        self.frames.clear();
        (self.no_more_frames, self.is_first) = (false, true);
        self.last = Duration::ZERO;
        match &mut self.clock {
            Clock::Wall { from, since } => (*from, *since) = (to, None),
            Clock::Sound(sound) => sound.jump(to),
        }
        Ok(())
    }

    /// Decode as far ahead as there's room for: the sound first, a gap in it is worse than
    /// a late picture.
    pub fn decode_ahead(&mut self) -> Result<(), Refused> {
        loop {
            if let Clock::Sound(sound) = &mut self.clock {
                while sound.wants_more() {
                    sound.add(self.decoder.sound()?);
                }
            }
            if self.no_more_frames || self.frames.len() >= WAITING {
                return Ok(());
            }
            match self.decoder.frame()? {
                Some(frame) => self.frames.push_back(frame),
                None => self.no_more_frames = true,
            }
        }
    }

    /// The picture to show now, if it's another than before. One that's late is passed over
    /// when the one after it is due too.
    pub fn due(&mut self, now: Instant) -> Option<Frame> {
        let position = self.position(now);
        let is_first = std::mem::take(&mut self.is_first);
        let mut due = is_first.then(|| self.frames.pop_front()).flatten();
        while let Some(frame) = self.frames.pop_front_if(|f| f.at <= position) {
            due = Some(frame);
        }
        if let Some(frame) = &due {
            self.last = frame.at;
            if let Clock::Wall { since, .. } = &mut self.clock {
                since.get_or_insert(now);
            }
        }
        due
    }

    /// Whether the speakers play something other than silence, or will within as long as
    /// it's decoded ahead.
    pub fn sounds_soon(&mut self) -> bool {
        match &mut self.clock {
            Clock::Wall { .. } => false,
            Clock::Sound(sound) => sound.is_loud_soon(),
        }
    }

    /// How long nothing is due, at most as long as the sound may be left alone.
    pub fn rests_for(&self, now: Instant) -> Duration {
        let position = self.position(now);
        let next = self
            .frames
            .front()
            .map_or(REST, |f| f.at.saturating_sub(position));
        next.min(REST)
    }

    /// How far into the video it is.
    pub fn position(&self, now: Instant) -> Duration {
        match &self.clock {
            Clock::Wall { from, since } => {
                let gone = since.map(|since| now.saturating_duration_since(since));
                *from + gone.unwrap_or_default()
            }
            Clock::Sound(sound) => sound.position(),
        }
    }

    /// All of it has been shown and heard.
    pub fn is_finished(&self, now: Instant) -> bool {
        let heard = match &self.clock {
            Clock::Wall { .. } => true,
            Clock::Sound(sound) => sound.is_heard(),
        };
        heard
            && self.no_more_frames
            && self.frames.is_empty()
            && self.position(now) >= self.last + LAST_SHOWS
    }
}

impl Queue {
    fn is_over(&self) -> bool {
        self.heard.is_over.load(Ordering::Relaxed)
    }

    /// Whether there's room for more than what's decoded already, putting in what fits.
    fn wants_more(&mut self) -> bool {
        while self.queue.slots() > 0 {
            let sample = match self.silence {
                0 => self.left.pop_front(),
                _ => {
                    self.silence -= 1;
                    Some(0.0)
                }
            };
            let Some(sample) = sample else {
                return !self.is_over();
            };
            // There's room: checked above.
            let _ = self.queue.push(sample);
            self.queued += 1;
        }
        false
    }

    /// The next stretch, once all before it is in the queue, moved to where it's due: a
    /// sound can begin after its pictures, or have holes.
    fn add(&mut self, sound: Option<super::Sound>) {
        let Some(sound) = sound else {
            return self.heard.is_over.store(true, Ordering::Release);
        };
        let ready = self.from + self.time(self.queued - self.queued_before);
        let count = |time: Duration| (time.as_micros() as u64 * self.rate / 1_000_000) * 2;
        let mut samples = sound.samples;
        if sound.at > ready + IN_STEP {
            self.silence = count(sound.at - ready);
        } else if ready > sound.at + IN_STEP {
            let early = count(ready - sound.at) as usize;
            samples.drain(..early.min(samples.len()));
        }
        let is_loud = |sample: &f32| sample.abs() > AUDIBLE;
        if let Some(first) = samples.iter().position(is_loud)
            && let Some(last) = samples.iter().rposition(is_loud)
        {
            // All before it is in the queue already, but for the silence.
            let begins = self.queued + self.silence;
            (self.loud).push_back(begins + first as u64..begins + last as u64 + 1);
        }
        self.left.extend(samples);
    }

    fn is_loud_soon(&mut self) -> bool {
        let taken = self.heard.taken.load(Ordering::Relaxed);
        while self.loud.pop_front_if(|loud| loud.end <= taken).is_some() {}
        let soon = taken + self.rate * 2 * AHEAD_MS / 1000;
        self.loud.front().is_some_and(|loud| loud.start <= soon)
    }

    /// How long `samples` of both channels last.
    fn time(&self, samples: u64) -> Duration {
        Duration::from_micros(samples / 2 * 1_000_000 / self.rate)
    }

    fn jump(&mut self, to: Duration) {
        self.left.clear();
        self.loud.clear();
        self.silence = 0;
        self.heard.is_over.store(false, Ordering::Release);
        self.from = to;
        self.queued_before = self.queued;
        self.silent_before = self.heard.silent.load(Ordering::Relaxed);
        self.heard.dropped.store(self.queued, Ordering::Release);
    }

    fn position(&self) -> Duration {
        let taken = self.heard.taken.load(Ordering::Relaxed);
        let silent = self.heard.silent.load(Ordering::Relaxed) - self.silent_before;
        self.from + self.time(taken.saturating_sub(self.queued_before) + silent * 2)
    }

    fn is_heard(&self) -> bool {
        self.is_over()
            && self.left.is_empty()
            && self.silence == 0
            && self.heard.taken.load(Ordering::Relaxed) >= self.queued
    }
}

impl Speakers {
    /// Whether it's heard. Muted, it goes on in silence. Real-time safe.
    pub fn mute(&mut self, muted: bool) {
        self.muted = muted;
    }

    /// Fades what plays out, and plays nothing after it. Real-time safe.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// Fills `out` (interleaved frames of `channels`) with left and right, silence on what
    /// further channels there are, or both together on a single one. Real-time safe.
    pub fn play(&mut self, out: &mut [f32], channels: usize) {
        let mut taken = self.heard.taken.load(Ordering::Relaxed);
        let dropped = self.heard.dropped.load(Ordering::Acquire);
        let is_over = self.heard.is_over.load(Ordering::Acquire);
        let mut silent = 0;
        for frame in out.chunks_mut(channels.max(1)) {
            let sound = self.next(&mut taken, dropped);
            let (left, right) = sound.unwrap_or_default();
            frame.fill(0.0);
            match frame {
                [one] => *one = (left + right) / 2.0,
                [first, second, ..] => (*first, *second) = (left, right),
                [] => {}
            }
            if sound.is_none() && is_over && taken >= dropped && !self.stopped {
                silent += 1;
            }
        }
        self.heard.taken.store(taken, Ordering::Relaxed);
        self.heard.silent.fetch_add(silent, Ordering::Relaxed);
    }

    /// The next frame, `taken` samples having been taken before it; `None` if there's none.
    fn next(&mut self, taken: &mut u64, dropped: u64) -> Option<(f32, f32)> {
        if (self.stopped || *taken < dropped) && self.loud <= 0.0 {
            if self.stopped {
                return None;
            }
            // At most what the queue holds, and nothing is waited for.
            while *taken < dropped && self.queue.pop().is_ok() {
                *taken += 1;
            }
        }
        // Both or none: they go in and come out in pairs.
        if self.queue.slots() < 2 {
            return None;
        }
        let (left, right) = (self.queue.pop().ok()?, self.queue.pop().ok()?);
        *taken += 2;
        let leaves = *taken <= dropped || self.stopped || self.muted;
        let change = if leaves { -self.fade } else { self.fade };
        self.loud = (self.loud + change).clamp(0.0, 1.0);
        Some((left * self.loud, right * self.loud))
    }
}
