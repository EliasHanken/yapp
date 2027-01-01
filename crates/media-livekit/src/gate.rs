//! The last thing your microphone's sound goes through on this device: shut while you're
//! muted, so what's handed on to be sent is silence from that moment, whatever happens to
//! the mute itself on its way.
//!
//! Muting the track doesn't do that alone. The 10 ms after it still go out nearly whole,
//! and the media server drops them only if it has heard of the mute by then.
//!
//! Shut, noise suppression hears silence too: it holds some of what it's given back for
//! up to 30 ms, and that would come out on opening.
//!
//! When you talk aside ([`crate::call`]'s `aside`), the same sound goes to another track,
//! and what's meant for the one must not be in the other. So the gate gives both silence
//! while they change places, and holds back what you say meanwhile ([`Feed`]). That holds
//! however late the rest of the call is:
//!
//! - After a change of tracks ([`Gate::changed_tracks`]) nothing is let by before
//!   [`SILENCE`] pieces of silence went out.
//! - What's held back goes out only while someone keeps saying that it may
//!   ([`Gate::lend`]), and waits once they don't.

mod line;

use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use livekit::webrtc::native::capture_processing::{self, CaptureProcessor};

use crate::ear::Tap;
use crate::noise::CaptureNoise;
use line::Line;

/// This many pieces of 10 ms in silence, and nothing said before is still on its way: two are
/// a packet, and the last one given back may not be handed on yet.
const SILENCE: u32 = 3;

/// And after so many, nothing said before is carried along any more: each packet has the one
/// before in it (RED), and what Opus adds of the one before that.
const SETTLED: u32 = 6;

/// What becomes of what your microphone picks up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Feed {
    /// Silence goes out, and what's said is gone.
    #[default]
    Shut = 0,
    /// It goes out as it comes.
    Live = 1,
    /// Silence goes out, and what's said is held back.
    HeldBack = 2,
    /// What was held back goes out, and what's said waits behind it.
    Behind = 3,
    /// What was held back goes out, and then silence; what's said is gone.
    RunningOut = 4,
    /// Silence goes out, and what's said is gone, what was held back with it. Unlike
    /// [`Feed::Shut`], noise suppression goes on hearing you.
    Silent = 5,
    /// Silence goes out, and what's said is gone; what was held back stays as it is.
    Kept = 6,
}

impl Feed {
    fn of(bits: u64) -> Feed {
        match bits & 0xff {
            1 => Feed::Live,
            2 => Feed::HeldBack,
            3 => Feed::Behind,
            4 => Feed::RunningOut,
            5 => Feed::Silent,
            6 => Feed::Kept,
            _ => Feed::Shut,
        }
    }

    /// The same as long as nothing may go out. What's said is held back only where it would
    /// wait its turn too: after you let go it's for nobody.
    pub(crate) fn not_yet(self) -> Feed {
        match self {
            Feed::Behind => Feed::HeldBack,
            Feed::RunningOut => Feed::Kept,
            Feed::Live => Feed::Silent,
            Feed::Shut | Feed::HeldBack | Feed::Silent | Feed::Kept => self,
        }
    }
}

/// Opens and shuts it. Cheap to clone: all clones are the same gate.
#[derive(Debug, Clone)]
pub(crate) struct Gate(Arc<Shared>);

/// What those who change it and the thread that captures tell each other, without a wait.
#[derive(Debug)]
struct Shared {
    /// What holds now, in one ([`Order`]).
    order: AtomicU64,
    /// What went out under it, in one ([`Gate::is_quiet`]).
    went_out: AtomicU64,
    /// Pieces that came through so far.
    pieces: AtomicU64,
    /// What's held back may go out until then, in ms since `began`.
    lent: AtomicU64,
    began: Instant,
    /// Pieces that no device captured: begun, and handed on to all that send them.
    begun: AtomicU64,
    handed_on: AtomicU64,
    /// The thread that brings them stands still for so long with the next one said to a few, in ms.
    #[cfg(test)]
    stands_still: AtomicU64,
}

/// The [`Feed`], and counts that say what changed since a piece before: how often a new line
/// was begun, how often the tracks changed, and how often anything did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Order(u64);

const A_LINE: u64 = 1 << 8;
const LINES: u64 = 0xfff << 8;
const A_CHANGE_OF_TRACKS: u64 = 1 << 20;
const CHANGES_OF_TRACKS: u64 = 0xfff << 20;
const AN_ORDER: u64 = 1 << 32;

impl Order {
    fn feed(self) -> Feed {
        Feed::of(self.0)
    }

    fn line(self) -> u64 {
        self.0 & LINES
    }

    fn tracks(self) -> u64 {
        self.0 & CHANGES_OF_TRACKS
    }

    fn number(self) -> u64 {
        self.0 >> 32
    }

    /// One more in `field`, which begins again at 0 rather than run over into the next.
    fn one_more(self, one: u64, field: u64) -> Order {
        Order((self.0 & !field) | ((self.0 + one) & field))
    }

    /// Another order than this one.
    fn anew(self) -> Order {
        Order(self.0.wrapping_add(AN_ORDER))
    }
}

impl Default for Gate {
    fn default() -> Self {
        Gate(Arc::new(Shared {
            order: AtomicU64::new(0),
            went_out: AtomicU64::new(0),
            pieces: AtomicU64::new(0),
            lent: AtomicU64::new(0),
            began: Instant::now(),
            begun: AtomicU64::new(0),
            handed_on: AtomicU64::new(0),
            #[cfg(test)]
            stands_still: AtomicU64::new(0),
        }))
    }
}

impl Gate {
    fn order(&self) -> Order {
        Order(self.0.order.load(Ordering::SeqCst))
    }

    /// Of two changes at once the one goes by the other.
    fn change(&self, to: impl Fn(Order) -> Order) {
        let anew = |now| {
            let next = to(Order(now));
            (next.0 != now).then(|| next.anew().0)
        };
        let order = Ordering::SeqCst;
        let _ = self.0.order.try_update(order, order, anew);
    }

    /// What's said goes this way from the next piece on. One that isn't told yet is shut.
    pub(crate) fn set(&self, feed: Feed) {
        self.change(|now| Order((now.0 & !0xff) | feed as u64));
    }

    /// Whether sound passes from now on, as it comes.
    #[cfg(test)]
    pub(crate) fn set_open(&self, open: bool) {
        self.set(if open { Feed::Live } else { Feed::Shut });
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.feed() == Feed::Live
    }

    pub(crate) fn feed(&self) -> Feed {
        self.order().feed()
    }

    /// Whatever is held back so far is gone, unsaid.
    pub(crate) fn forget_line(&self) {
        self.change(|now| now.one_more(A_LINE, LINES));
    }

    /// What goes out from here on goes into another track: only once it's sure that nothing
    /// of it can still be in the one before.
    pub(crate) fn changed_tracks(&self) {
        self.change(|now| now.one_more(A_CHANGE_OF_TRACKS, CHANGES_OF_TRACKS));
    }

    /// Whether [`SILENCE`] went out since anything was last changed here, with nothing held
    /// back that is still to go.
    pub(crate) fn is_quiet(&self) -> bool {
        self.was_silent_for(SILENCE)
    }

    /// The same with [`SETTLED`]: whoever gets the track from now on finds nothing in it of
    /// what was said before.
    pub(crate) fn is_settled(&self) -> bool {
        self.was_silent_for(SETTLED)
    }

    fn was_silent_for(&self, pieces: u32) -> bool {
        let went_out = self.0.went_out.load(Ordering::SeqCst);
        went_out >> 32 == self.order().number() && went_out & 0xffff_ffff >= u64::from(pieces)
    }

    /// How many pieces came so far: if that stays the same, the microphone has stopped.
    pub(crate) fn pieces(&self) -> u64 {
        self.0.pieces.load(Ordering::SeqCst)
    }

    /// For [`Self::are_handed_on`]: the pieces that have come by now.
    pub(crate) fn pieces_by_now(&self) -> PiecesByNow {
        PiecesByNow(self.0.begun.load(Ordering::SeqCst))
    }

    /// Whether those `pieces` are past here and with all that send them. The thread they're on
    /// may stand still in between, and a piece then goes to whoever sends by when it goes on.
    pub(crate) fn are_handed_on(&self, pieces: &PiecesByNow) -> bool {
        // One after the other, where no device captures. Those of a device may come on two
        // threads while it's changed, so there none may be in between.
        self.0.handed_on.load(Ordering::SeqCst) >= pieces.0 && capture_processing::nothing_in_hand()
    }

    /// A piece that no device captured comes, and is handed on by when this is dropped.
    pub(crate) fn in_hand(&self) -> InHand {
        self.0.begun.fetch_add(1, Ordering::SeqCst);
        InHand(self.clone())
    }

    #[cfg(test)]
    pub(crate) fn stand_still(&self, long: Duration) {
        self.0.stands_still.store(ms(long), Ordering::SeqCst);
    }

    /// What's held back may go out for so long from now, and not a moment longer unless it's
    /// said again.
    pub(crate) fn lend(&self, long: Duration) {
        let until = self.0.began.elapsed() + long;
        self.0.lent.store(ms(until), Ordering::SeqCst);
    }

    /// It may not go out any more, from the next piece on.
    pub(crate) fn take_back(&self) {
        self.0.lent.store(0, Ordering::SeqCst);
    }

    fn is_lent(&self) -> bool {
        ms(self.0.began.elapsed()) < self.0.lent.load(Ordering::SeqCst)
    }
}

/// See [`Gate::pieces_by_now`].
pub(crate) struct PiecesByNow(u64);

/// See [`Gate::in_hand`].
pub(crate) struct InHand(Gate);

impl Drop for InHand {
    fn drop(&mut self) {
        self.0.0.handed_on.fetch_add(1, Ordering::SeqCst);
    }
}

fn ms(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Noise suppression, and the gate behind it. Real-time safe, as that is.
pub(crate) struct Gated {
    noise: CaptureNoise,
    gate: Gate,
    line: Line,
    /// What it went by for the piece before.
    order: Order,
    /// Pieces of silence still to go before anything is let by.
    settling: u32,
    /// Pieces of silence that went out under `order`, up to a few.
    silent: u32,
    /// The last sample that went out: where silence starts from.
    last: f32,
    /// What went out in place of this piece. For the channels after the first.
    instead: Instead,
    /// This piece as it went out, if it isn't what came.
    first: Vec<f32>,
    /// Gets what goes to nobody else ([`crate::ear`]).
    tap: Option<Tap>,
}

/// What the first channel's piece gave way to.
enum Instead {
    /// Nothing: it went out as it came.
    Itself,
    /// Silence, from here down.
    Silence(f32),
    /// Something held back.
    Earlier,
}

/// Longer than any piece: 10 ms at 48 kHz are 480.
const A_PIECE: usize = 1_920;

impl Gated {
    pub(crate) fn new(noise: CaptureNoise, gate: Gate) -> Self {
        Gated {
            noise,
            order: gate.order(),
            gate,
            line: Line::new(),
            settling: 0,
            silent: 0,
            last: 0.0,
            instead: Instead::Itself,
            first: Vec::with_capacity(A_PIECE),
            tap: None,
        }
    }

    /// What you say while the gate gives silence and still hears you ([`Feed::Silent`]) goes into
    /// `tap`: so nothing that does ever went out.
    pub(crate) fn tapped(mut self, tap: Tap) -> Self {
        self.tap = Some(tap);
        self
    }

    /// For sound that isn't your microphone's: it passes as it comes.
    #[cfg(test)]
    pub(crate) fn passing() -> Self {
        let (unchanged, _) = CaptureNoise::new(false);
        let gate = Gate::default();
        gate.set_open(true);
        Gated::new(unchanged, gate)
    }

    /// To be held from before a piece comes until it's handed on.
    pub(crate) fn in_hand(&self) -> InHand {
        self.gate.in_hand()
    }

    /// How long the thread is to stand still with the piece that just came through.
    #[cfg(test)]
    pub(crate) fn stands_still(&self) -> Duration {
        let long = match matches!(self.instead, Instead::Earlier) {
            true => self.gate.0.stands_still.swap(0, Ordering::SeqCst),
            false => 0,
        };
        Duration::from_millis(long)
    }

    /// One 10 ms mono frame, in place, as [`CaptureNoise::process_frame`] takes it.
    pub(crate) fn process_frame(&mut self, samples: &mut [f32]) {
        let was_shut = self.gate.feed() == Feed::Shut;
        if was_shut {
            samples.fill(0.0);
        }
        // What's silent for the call may be for the tap.
        self.noise.heard_here(self.gate.feed() == Feed::Silent);
        // As its first channel, which it keeps for the others.
        self.noise.process(0, samples);
        // Looked at again: it may have been changed meanwhile.
        self.instead = self.goes_out(samples, was_shut);
        match self.instead {
            Instead::Silence(from) => {
                if let Some(tap) = &mut self.tap
                    && self.order.feed() == Feed::Silent
                    && !was_shut
                {
                    tap.hear(samples);
                }
                silence(samples, from);
                self.settling = self.settling.saturating_sub(1);
                self.silent = (self.silent + 1).min(SETTLED);
            }
            Instead::Itself | Instead::Earlier => {
                self.last = samples.last().copied().unwrap_or_default();
                self.silent = 0;
            }
        }
        let waits = matches!(self.order.feed(), Feed::HeldBack | Feed::Kept);
        let done = match self.line.is_empty() || waits {
            true => self.silent,
            false => 0,
        };
        let went_out = (self.order.number() << 32) | u64::from(done);
        self.gate.0.went_out.store(went_out, Ordering::SeqCst);
        self.gate.0.pieces.fetch_add(1, Ordering::SeqCst);
    }

    /// Goes by what holds now, and puts what goes out in place of `piece`, unless that's
    /// silence.
    fn goes_out(&mut self, piece: &mut [f32], was_shut: bool) -> Instead {
        self.follow(self.gate.order());
        let feed = self.order.feed();
        if matches!(feed, Feed::HeldBack | Feed::Behind) {
            self.line.join(piece);
        }
        let went = match feed {
            _ if self.settling > 0 => false,
            Feed::Shut | Feed::HeldBack | Feed::Silent | Feed::Kept => false,
            Feed::Live if !was_shut => return Instead::Itself,
            Feed::Live => false,
            Feed::Behind | Feed::RunningOut => self.gate.is_lent() && self.line.leave(piece),
        };
        if went {
            self.first.clear();
            let kept = piece.len().min(A_PIECE);
            self.first.extend_from_slice(&piece[..kept]);
            return Instead::Earlier;
        }
        Instead::Silence(std::mem::take(&mut self.last))
    }

    fn follow(&mut self, order: Order) {
        let before = std::mem::replace(&mut self.order, order);
        if order.number() != before.number() {
            self.silent = 0;
        }
        if order.line() != before.line()
            || matches!(order.feed(), Feed::Shut | Feed::Live | Feed::Silent)
        {
            self.line.clear();
        }
        if order.tracks() != before.tracks() {
            self.settling = SILENCE;
        }
    }
}

impl CaptureProcessor for Gated {
    fn initialize(&mut self, sample_rate_hz: i32, num_channels: i32) {
        // At another rate it would come out as another voice.
        self.line.clear();
        self.noise.initialize(sample_rate_hz, num_channels);
    }

    fn process(&mut self, channel: usize, samples: &mut [f32]) {
        if channel == 0 {
            self.process_frame(samples);
            return;
        }
        match self.instead {
            Instead::Itself => self.noise.process(channel, samples),
            Instead::Silence(from) => silence(samples, from),
            Instead::Earlier if self.first.len() == samples.len() => {
                samples.copy_from_slice(&self.first);
            }
            Instead::Earlier => samples.fill(0.0),
        }
    }
}

/// Silence in place of `samples`, reached from `from` in the first half of them (5 ms) and
/// not at once, which would click. Nothing of what was in them is left.
fn silence(samples: &mut [f32], from: f32) {
    let (settling, rest) = samples.split_at_mut(samples.len() / 2);
    let steps = settling.len() as f32;
    for (i, sample) in settling.iter_mut().enumerate() {
        *sample = from * (0.5 + 0.5 * (PI * (i + 1) as f32 / steps).cos());
    }
    rest.fill(0.0);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::noise::clock::TestClock;
    use crate::noise::tests::offloaded_dfn3;
    use crate::noise::{FRAME, RATE};

    /// A sample louder than this is someone speaking.
    const LOUD: f32 = 2_000.0;

    /// Loud, and not at zero where one piece ends and the next begins.
    fn tone(n: usize) -> Vec<f32> {
        let at = |i: usize| (n * FRAME + i) as f32 / RATE as f32;
        let wave = |i| (std::f32::consts::TAU * 433.0 * at(i)).sin() * 8_000.0;
        (0..FRAME).map(wave).collect()
    }

    fn gated() -> (Gated, Gate) {
        let gate = Gate::default();
        let (noise, _control) = CaptureNoise::new(false);
        (Gated::new(noise, gate.clone()), gate)
    }

    /// What comes out of the tone's piece `n`.
    fn through(gated: &mut Gated, n: usize) -> Vec<f32> {
        let mut piece = tone(n);
        gated.process_frame(&mut piece);
        piece
    }

    fn largest_step(samples: &[f32]) -> f32 {
        let steps = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        steps.fold(0.0, f32::max)
    }

    /// Those who take turns and those who mute you change it at once now and then.
    #[test]
    fn of_two_changes_at_once_neither_is_lost() {
        const EACH: u64 = 200_000;
        let gate = Gate::default();
        std::thread::scope(|threads| {
            threads.spawn(|| (0..EACH).for_each(|_| gate.forget_line()));
            threads.spawn(|| (0..EACH).for_each(|_| gate.changed_tracks()));
        });
        assert_eq!(gate.order().number(), 2 * EACH);
    }

    #[test]
    fn it_lets_nothing_by_from_the_moment_its_shut_until_its_open() {
        let (mut gated, gate) = gated();
        assert_eq!(through(&mut gated, 0), [0.0; FRAME], "shut to begin with");
        gate.set_open(true);
        assert_eq!(through(&mut gated, 1), tone(1), "unchanged");
        gate.set_open(false);
        // The same whatever is said: it holds nothing of it.
        let mut other = vec![5_000.0; FRAME];
        gated.process_frame(&mut other);
        let mut expected = vec![0.0; FRAME];
        silence(&mut expected, tone(1)[FRAME - 1]);
        assert_eq!(other, expected);
        assert_eq!(through(&mut gated, 3), [0.0; FRAME]);
        gate.set_open(true);
        assert_eq!(
            through(&mut gated, 4),
            tone(4),
            "whole, from its first sample"
        );
    }

    #[test]
    fn it_goes_silent_within_5_ms_and_without_a_click() {
        let (mut gated, gate) = gated();
        gate.set_open(true);
        let mut all = through(&mut gated, 0);
        assert!(all[FRAME - 1].abs() > 4_000.0, "loud where it's shut");
        let own = largest_step(&tone(0));
        gate.set_open(false);
        all.extend(through(&mut gated, 1));
        let most = largest_step(&all);
        assert!(
            most <= own,
            "a step of {most}, and the tone's own are {own}"
        );
        assert!(all[FRAME + FRAME / 2..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn every_channel_is_shut() {
        let (mut gated, gate) = gated();
        gated.initialize(RATE as i32, 2);
        let both = |gated: &mut Gated, n| {
            let mut channels = [tone(n), tone(n)];
            for (i, samples) in channels.iter_mut().enumerate() {
                gated.process(i, samples);
            }
            channels
        };
        gate.set_open(true);
        assert_eq!(both(&mut gated, 0), [tone(0), tone(0)]);
        gate.set_open(false);
        let [first, second] = both(&mut gated, 1);
        assert_eq!(first, second);
        assert_eq!(both(&mut gated, 2), [[0.0; FRAME]; 2]);
    }

    /// Strong, as a call runs it, on a clock of its own.
    fn strong() -> (Gated, Gate, Arc<TestClock>) {
        let (gate, clock) = (Gate::default(), TestClock::still());
        let (noise, control) = CaptureNoise::with_clock(false, clock.clone());
        control.offer_dfn3(Ok(offloaded_dfn3(clock.clone())));
        control.want(true);
        (Gated::new(noise, gate.clone()), gate, clock)
    }

    /// What comes out of `pieces` of a held vowel, or of a quiet room.
    fn hears(gated: &mut Gated, vowel: bool, pieces: usize) -> Vec<f32> {
        let voice = |i: usize| {
            let at = i as f32 / RATE as f32;
            let harmonic = |h: f32| (std::f32::consts::TAU * h * 160.0 * at).sin() * 6_500.0 / h;
            (1..=12u8).map(|h| harmonic(f32::from(h))).sum()
        };
        let sample = |i: usize| match vowel {
            true => voice(i),
            false => ((i * 7_919) % 61) as f32 - 30.0,
        };
        let mut said: Vec<f32> = (0..pieces * FRAME).map(sample).collect();
        for piece in said.chunks_mut(FRAME) {
            gated.process_frame(piece);
        }
        said
    }

    fn loudest(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |most, s| most.max(s.abs()))
    }

    #[test]
    fn what_was_said_while_its_shut_doesnt_come_out_on_opening() {
        let (mut gated, gate, _) = strong();
        gate.set_open(true);
        assert!(loudest(&hears(&mut gated, true, 50)) > LOUD);
        gate.set_open(false);
        hears(&mut gated, true, 50);
        gate.set_open(true);
        let after = loudest(&hears(&mut gated, false, 20));
        assert!(after < 100.0, "{after} of it");
    }

    /// Against the two ways it can go without a gate: capture goes on while you're muted,
    /// or it stops and starts again, as libwebrtc has the device do.
    #[test]
    fn strong_lets_a_word_said_on_opening_by_as_soon_and_as_loud_as_without_it() {
        let word = |meanwhile: &dyn Fn(&mut Gated, &Gate, &TestClock)| {
            let (mut gated, gate, clock) = strong();
            gate.set_open(true);
            hears(&mut gated, false, 50);
            hears(&mut gated, true, 50);
            meanwhile(&mut gated, &gate, &clock);
            gate.set_open(true);
            let heard = hears(&mut gated, true, 20);
            let onset = heard.iter().position(|s| s.abs() > LOUD);
            let onset = onset.expect("heard") as f64 * 1000.0 / f64::from(RATE);
            let power = heard.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
            (onset, 10.0 * power.log10())
        };
        let goes_on = word(&|gated, _, _| drop(hears(gated, false, 100)));
        let stops = word(&|_, _, clock| clock.advance(Duration::from_secs(1)));
        let shut = word(&|gated, gate, _| {
            gate.set_open(false);
            hears(gated, false, 100);
        });
        let shut_and_stops = word(&|gated, gate, clock| {
            gate.set_open(false);
            hears(gated, false, 1);
            clock.advance(Duration::from_secs(1));
        });
        eprintln!(
            "a word right after an unmute, ms until it's heard and dB of it: capture goes \
             on {goes_on:.1?}, with the gate {shut:.1?}; it stops {stops:.1?}, with the \
             gate {shut_and_stops:.1?}"
        );
        for (without, with) in [(goes_on, shut), (stops, shut_and_stops)] {
            assert!(with.0 <= without.0 + 1.0, "as soon");
            assert!(with.1 >= without.1 - 0.5, "as loud");
        }
    }

    #[test]
    fn the_ear_gets_only_what_goes_to_nobody() {
        let (gated, gate) = gated();
        let (tap, ear) = crate::ear::ear();
        let mut gated = gated.tapped(tap);
        ear.open();
        let mut got = Vec::new();
        for feed in [Feed::Shut, Feed::Live, Feed::HeldBack, Feed::RunningOut] {
            gate.set(feed);
            through(&mut gated, 1);
            assert_eq!(ear.take(&mut got), None, "{feed:?}");
        }
        gate.set(Feed::Silent);
        let went_out = [through(&mut gated, 2), through(&mut gated, 3)];
        assert_eq!(went_out[1], [0.0; FRAME]);
        assert_eq!(ear.take(&mut got), Some(RATE));
        let said: Vec<f32> = [tone(2), tone(3)].concat();
        let said: Vec<f32> = said.iter().map(|s| s / 32_768.0).collect();
        assert_eq!(got, said, "all of it, from its first sample");
    }

    /// Longer than any of these takes.
    const LONG: Duration = Duration::from_secs(60);

    /// Which piece of the tone each of `pieces` came out as; `None` for silence.
    fn come_out(gated: &mut Gated, pieces: std::ops::Range<usize>) -> Vec<Option<usize>> {
        let out = |n| {
            let piece = through(gated, n);
            let is = (0..=n).find(|&earlier| piece == tone(earlier));
            assert!(
                is.is_some() || piece[FRAME / 2..] == [0.0; FRAME / 2],
                "neither a whole piece nor silence"
            );
            is
        };
        pieces.map(out).collect()
    }

    #[test]
    fn whats_held_back_goes_out_later_in_order_and_nothing_twice() {
        let (mut gated, gate) = gated();
        gate.lend(LONG);
        gate.set(Feed::Live);
        assert_eq!(come_out(&mut gated, 1..3), [Some(1), Some(2)]);
        gate.set(Feed::HeldBack);
        assert_eq!(come_out(&mut gated, 3..5), [None, None]);
        gate.set(Feed::Behind);
        assert_eq!(come_out(&mut gated, 5..7), [Some(3), Some(4)]);
        gate.set(Feed::RunningOut);
        assert_eq!(come_out(&mut gated, 7..10), [Some(5), Some(6), None]);
        gate.set(Feed::Live);
        assert_eq!(come_out(&mut gated, 10..11), [Some(10)]);
        // What's left as it's opened isn't kept for the next time.
        gate.set(Feed::HeldBack);
        come_out(&mut gated, 11..13);
        gate.set(Feed::Live);
        come_out(&mut gated, 13..14);
        gate.set(Feed::Behind);
        assert_eq!(come_out(&mut gated, 14..15), [Some(14)]);
        gate.set(Feed::HeldBack);
        come_out(&mut gated, 15..17);
        gate.forget_line();
        gate.set(Feed::Behind);
        assert_eq!(come_out(&mut gated, 17..18), [Some(17)]);
    }

    #[test]
    fn what_has_to_wait_is_kept_and_nothing_said_after_you_let_go_joins_it() {
        for (feed, late) in [(Feed::Behind, Some(3)), (Feed::RunningOut, None)] {
            let (mut gated, gate) = gated();
            gate.lend(LONG);
            gate.set(Feed::HeldBack);
            come_out(&mut gated, 1..3);
            gate.set(feed.not_yet());
            assert_eq!(come_out(&mut gated, 3..5), [None, None]);
            gate.set(Feed::RunningOut);
            assert_eq!(come_out(&mut gated, 5..8), [Some(1), Some(2), late]);
        }
        for feed in [Feed::Shut, Feed::Live, Feed::Silent] {
            let (mut gated, gate) = gated();
            gate.lend(LONG);
            gate.set(Feed::HeldBack);
            come_out(&mut gated, 1..3);
            gate.set(feed.not_yet());
            assert_eq!(come_out(&mut gated, 3..4), [None]);
            gate.set(Feed::RunningOut);
            assert_eq!(come_out(&mut gated, 4..6), [None, None], "{feed:?}");
        }
    }

    #[test]
    fn it_waits_as_soon_as_nobody_says_any_more_that_it_may_go_out() {
        let (mut gated, gate) = gated();
        gate.set(Feed::Behind);
        assert_eq!(come_out(&mut gated, 1..3), [None, None], "nor before");
        gate.lend(LONG);
        assert_eq!(come_out(&mut gated, 3..5), [Some(1), Some(2)]);
        gate.take_back();
        assert_eq!(come_out(&mut gated, 5..6), [None]);
        gate.lend(LONG);
        assert_eq!(come_out(&mut gated, 6..7), [Some(3)], "nothing's lost");
        gate.lend(Duration::ZERO);
        assert_eq!(come_out(&mut gated, 7..8), [None]);
        gate.set(Feed::RunningOut);
        assert_eq!(come_out(&mut gated, 8..12), [None; 4]);
        assert!(!gate.is_quiet(), "some of it is still to come");
        gate.set(Feed::Live);
        assert_eq!(come_out(&mut gated, 12..13), [Some(12)], "not its to say");
    }

    #[test]
    fn after_a_change_of_tracks_silence_goes_out_first_whatever_is_to() {
        let (mut gated, gate) = gated();
        gate.lend(LONG);
        for feed in [Feed::Live, Feed::Behind] {
            gate.set(feed);
            gate.changed_tracks();
            let out = come_out(&mut gated, 1..6);
            assert_eq!(out[..3], [None; 3], "{feed:?}");
            assert!(out[3..].iter().all(Option::is_some), "{feed:?}: {out:?}");
        }
    }

    #[test]
    fn its_quiet_once_three_silent_pieces_went_out_since_it_was_told() {
        let (mut gated, gate) = gated();
        gate.lend(LONG);
        come_out(&mut gated, 1..9);
        gate.set(Feed::HeldBack);
        assert!(!gate.is_quiet(), "those before don't count");
        come_out(&mut gated, 9..11);
        assert!(!gate.is_quiet());
        come_out(&mut gated, 11..12);
        assert!(gate.is_quiet());
        gate.set(Feed::RunningOut);
        // Three are held back, and three silent ones after them.
        let mut quiet = Vec::new();
        for n in 12..18 {
            come_out(&mut gated, n..n + 1);
            quiet.push(gate.is_quiet());
        }
        assert_eq!(quiet, [false, false, false, false, false, true]);
        assert_eq!(gate.pieces(), 17);
    }

    #[test]
    fn whats_held_back_is_the_same_on_every_channel_and_never_more_than_there_is_room_for() {
        let (mut gated, gate) = gated();
        gated.initialize(RATE as i32, 2);
        gate.lend(LONG);
        gate.set(Feed::HeldBack);
        come_out(&mut gated, 0..200);
        gate.set(Feed::Behind);
        let (mut left, mut right) = (tone(200), tone(200));
        gated.process(0, &mut left);
        gated.process(1, &mut right);
        // A second and a half: 150 pieces, this one with them.
        assert!(left == tone(51) && right == left);
    }
}
