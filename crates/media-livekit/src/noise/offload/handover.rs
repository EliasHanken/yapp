//! The audio thread's side of the hand-over, apart from any thread or clock: which
//! result goes out for each frame, how long to wait for it, what a missed frame is, and
//! what goes out in its place ([`StandIn`]).
//! [`super::Offloaded`] runs it with the system's clock and a real thread; the tests here
//! with a clock and a worker they move step by step.
//!
//! Each frame waits for its own result (Fast voice slice 4,
//! docs/plans/2026-12-20-fast-voice.md, "Low-latency mode" item 4): the audio thread
//! hands frame N over and spins until N's result is back, for at most [`WAIT`]. Before,
//! it sent N-1's result with frame N and never waited, which added a frame (10 ms) to
//! the suppressor's own delay. The cost is waiting while the suppressor works: DFN3's
//! median frame is 0.3-2 ms depending on the machine and pacing ([`WAIT`] has the
//! numbers). On the reference Mac, under other builds, the audio thread spent 15% of
//! its time in the hand-over at a frame each 10 ms and 20% in pairs
//! (`hardware::hand_over_timing`, 2026-12-21). It spins for the first millisecond and
//! yields its core between looks after that.

use std::time::{Duration, Instant};

use super::super::FRAME;
use super::super::clock::Clock;
use super::stand_in::StandIn;

/// How long the audio thread waits for a frame's result, at most. DFN3's frame on its
/// thread (docs/research/noise-suppression.md):
/// - the reference Mac, back to back ("Shipped"): median 0.28 ms, p99 0.59, max 0.84;
///   paced like a call ("Late frames"): medians 0.77-1.41 ms, p99 up to 2.77, max 4.04
///   in pairs, where the second also waits for the first;
/// - Windows (`win-markus`, "Measured on Windows"): median 0.40 ms, p99 0.69, max 3.32:
///   a thin margin under this wait;
/// - Linux: not measured.
///
/// This is room for nearly all of them, and leaves most of the 10 ms the capture thread
/// has for a frame (on macOS, 20 ms for a pair). `hardware::hand_over_timing` measures
/// it. With the same-frame wait (Fast voice slice 4) it was run on the reference Mac
/// only (debug test profile, DFN3 optimised; load average 4-5 from other builds): at a
/// frame each 10 ms, 0 of 3,000 missed (DFN3 median 1.42 ms, max 2.62); in pairs each
/// 20 ms, 11 of 3,000 (median 1.98 ms, p99 3.23, max 7.66). Not re-run on Windows or
/// Linux.
pub(super) const WAIT: Duration = Duration::from_millis(4);
/// How long of [`WAIT`] the audio thread spins hard; past it, it yields its core
/// between looks.
const SPIN: Duration = Duration::from_millis(1);
/// A frame handed over this soon after the one before came right behind it: capture
/// catching up after a hiccup, or macOS's pairs. Three quarters of a frame, so a call
/// paced at 10 ms with a little jitter doesn't count as one.
pub(super) const RIGHT_BEHIND: Duration = Duration::from_micros(7_500);
/// Frames after a (re)start whose results may come late without counting: the
/// suppressor's reset comes first (DFN3's takes about 3 ms).
pub(super) const STARTING_FRAMES: u64 = 3;

/// A numbered frame, going to the worker or coming back.
pub(super) struct Frame {
    pub number: u64,
    /// The suppressor forgets what came before this frame
    /// ([`super::super::Suppressor::reset`]).
    pub reset: bool,
    pub samples: [f32; FRAME],
}

/// Whether a frame's result was back in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Timely {
    /// Back within the wait.
    OnTime,
    /// Missed, but not for want of the suppressor's speed: it was still on the frame
    /// before (late, and this one came right behind it), or it had just (re)started.
    /// Not counted against it. Only right behind a [`Timely::Late`] one, so excused
    /// frames never chain: of frames back to back, at least every other missed one
    /// counts.
    Burst,
    /// Missed: the suppressor had the whole wait for this frame alone, or its worker is
    /// stuck.
    Late,
}

/// What became of a frame handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Handed {
    pub timely: Timely,
    /// Its result wasn't back: a stand-in went out in its place.
    pub stood_in: bool,
}

/// The way to the worker and back. For the audio thread: none of it may block.
pub(super) trait Worker {
    /// Hands a frame over and wakes the worker; false, and the frame dropped, if the
    /// worker's queue is full.
    fn hand(&mut self, frame: Frame) -> bool;
    /// The number of the oldest result back, if one is.
    fn peek(&self) -> Option<u64>;
    fn pop(&mut self) -> Option<Frame>;
}

pub(super) struct Handover<C, W> {
    clock: C,
    worker: W,
    /// The next frame's number.
    next: u64,
    /// The next frame handed over starts afresh: a (re)start whose reset the worker
    /// hasn't had yet.
    reset_pending: bool,
    /// Frames numbered below this may be missed without counting: the start's first few,
    /// counted from the frame that carried the reset.
    starting_until: u64,
    /// When the last frame came, and whether it was [`Timely::Late`].
    last: Option<(Instant, bool)>,
    /// The input, delayed as much as the processed output: what a missed frame's
    /// stand-in is made from.
    dry: DelayLine,
    dry_frame: Vec<f32>,
    stand_in: StandIn,
}

impl<C: Clock, W: Worker> Handover<C, W> {
    /// `suppressor_delay`: the suppressor's own delay, in samples.
    pub(super) fn new(clock: C, worker: W, suppressor_delay: usize) -> Handover<C, W> {
        Handover {
            clock,
            worker,
            next: 0,
            reset_pending: true,
            starting_until: 0,
            last: None,
            dry: DelayLine::new(suppressor_delay),
            dry_frame: vec![0.0; FRAME],
            stand_in: StandIn::new(),
        }
    }

    /// How far behind its input the output is, in samples: the suppressor's own delay.
    #[cfg(test)]
    pub(super) fn delay(&self) -> usize {
        self.dry.buffer.len()
    }

    #[cfg(test)]
    pub(super) fn worker(&self) -> &W {
        &self.worker
    }

    /// Hands `input` ([`FRAME`] samples) over and puts its result into `output`, or a
    /// stand-in if it isn't back within [`WAIT`]. Doesn't allocate or lock; waits
    /// (spinning) at most [`WAIT`].
    pub(super) fn process(&mut self, input: &[f32], output: &mut [f32]) -> Handed {
        self.dry.process(input, &mut self.dry_frame);
        let now = self.clock.now();
        let number = self.next;
        self.next += 1;
        let mut frame = Frame {
            number,
            reset: self.reset_pending,
            samples: [0.0; FRAME],
        };
        frame.samples.copy_from_slice(input);
        // Results for earlier frames came too late (or from before a restart): dropped,
        // so they never fill the way back while frames aren't handed over.
        self.drop_stale(number);
        // Full: the worker is stuck. This frame's result won't come, and if it was to
        // start afresh, the next one handed over does.
        let handed = self.worker.hand(frame);
        if handed && self.reset_pending {
            self.reset_pending = false;
            self.starting_until = number + STARTING_FRAMES;
        }
        // The suppressor may still be on the frame before: late, and this one right
        // behind it.
        let behind_a_late = self
            .last
            .is_some_and(|(at, late)| late && now.duration_since(at) < RIGHT_BEHIND);
        let back = handed && self.wait_for(number, now, output);
        if back {
            self.last = Some((now, false));
            self.stand_in.result(output);
            return Handed {
                timely: Timely::OnTime,
                stood_in: false,
            };
        }
        // Just after a (re)start the suppressor also has its reset to do.
        let starting = number < self.starting_until;
        let timely = if starting || behind_a_late {
            Timely::Burst
        } else {
            Timely::Late
        };
        self.last = Some((now, timely == Timely::Late));
        self.stand_in.missed(&self.dry_frame, output);
        Handed {
            timely,
            stood_in: true,
        }
    }

    /// Spins until frame `number`'s result is back and puts it into `output`, for at
    /// most [`WAIT`] after `since`. Whether it came.
    fn wait_for(&mut self, number: u64, since: Instant, output: &mut [f32]) -> bool {
        loop {
            if self.take(number, output) {
                return true;
            }
            let waited = self.clock.now().duration_since(since);
            if waited >= WAIT {
                return false;
            }
            if waited < SPIN {
                std::hint::spin_loop();
            } else {
                // A slow frame: let another thread have the core meanwhile (perhaps
                // the suppressor's own, where both share one), and look again when the
                // scheduler comes back. It usually does within microseconds; a missed
                // result costs a stand-in, never a glitch.
                std::thread::yield_now();
            }
        }
    }

    /// Starts afresh, as at the first frame: nothing from before goes out. The delay
    /// line is emptied here, results still to come are dropped as they arrive, and the
    /// suppressor forgets what it saw before it takes the next frame.
    pub(super) fn restart(&mut self) {
        self.dry.clear();
        self.stand_in.restart();
        self.reset_pending = true;
        self.starting_until = self.next;
        self.last = None;
    }

    /// Drops results for frames before `number`: they came too late.
    fn drop_stale(&mut self, number: u64) {
        while self.worker.peek().is_some_and(|back| back < number) {
            self.worker.pop();
        }
    }

    /// Puts frame `number`'s result into `output` if it's back. Results come in order:
    /// older ones than that came too late, and are dropped.
    fn take(&mut self, number: u64, output: &mut [f32]) -> bool {
        self.drop_stale(number);
        if self.worker.peek() != Some(number) {
            return false;
        }
        match self.worker.pop() {
            Some(result) => {
                output.copy_from_slice(&result.samples);
                true
            }
            None => false,
        }
    }
}

/// A fixed delay, sample by sample; none at all for 0 samples.
struct DelayLine {
    buffer: Vec<f32>,
    at: usize,
}

impl DelayLine {
    fn new(samples: usize) -> DelayLine {
        DelayLine {
            buffer: vec![0.0; samples],
            at: 0,
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        if self.buffer.is_empty() {
            output.copy_from_slice(input);
            return;
        }
        for (i, o) in input.iter().zip(output.iter_mut()) {
            *o = self.buffer[self.at];
            self.buffer[self.at] = *i;
            self.at = (self.at + 1) % self.buffer.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::super::stand_in::FADE;
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    /// What one look at the clock costs while the audio thread spins.
    const SPIN_STEP: Duration = Duration::from_micros(50);

    /// Time the test sets; each look at it while spinning moves it on a little.
    #[derive(Clone)]
    struct TestClock {
        start: Instant,
        at: Rc<Cell<Duration>>,
    }

    impl TestClock {
        fn new() -> TestClock {
            TestClock {
                start: Instant::now(),
                at: Rc::new(Cell::new(Duration::ZERO)),
            }
        }

        fn set(&self, at: Duration) {
            self.at.set(at);
        }

        fn elapsed(&self) -> Duration {
            self.at.get()
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            let at = self.at.get();
            self.at.set(at + SPIN_STEP);
            self.start + at
        }
    }

    /// What a [`TestWorker`] does to frame `n`.
    type Suppress = Box<dyn Fn(u64, &mut [f32; FRAME])>;

    /// A worker that negates each frame (or does what the test says to it), one at a
    /// time and in order, taking as long as the test says frame by frame; results are
    /// back once the clock has passed that.
    struct TestWorker {
        clock: TestClock,
        cost: Box<dyn Fn(u64) -> Duration>,
        suppress: Suppress,
        capacity: usize,
        /// Handed over and not yet done, with when each will be.
        queued: VecDeque<(Duration, Frame)>,
        /// When the worker is free for the next one.
        free_at: Duration,
        /// Every frame handed over: (number, reset).
        handed: Vec<(u64, bool)>,
    }

    impl TestWorker {
        fn new(clock: &TestClock, cost: impl Fn(u64) -> Duration + 'static) -> TestWorker {
            TestWorker {
                clock: clock.clone(),
                cost: Box::new(cost),
                suppress: Box::new(|_, samples| {
                    for s in samples {
                        *s = -*s;
                    }
                }),
                capacity: 8,
                queued: VecDeque::new(),
                free_at: Duration::ZERO,
                handed: Vec::new(),
            }
        }
    }

    impl Worker for TestWorker {
        fn hand(&mut self, mut frame: Frame) -> bool {
            if self.queued.len() == self.capacity {
                return false;
            }
            self.handed.push((frame.number, frame.reset));
            let done = self.free_at.max(self.clock.elapsed()) + (self.cost)(frame.number);
            self.free_at = done;
            (self.suppress)(frame.number, &mut frame.samples);
            self.queued.push_back((done, frame));
            true
        }

        fn peek(&self) -> Option<u64> {
            let (done, frame) = self.queued.front()?;
            (*done <= self.clock.elapsed()).then_some(frame.number)
        }

        fn pop(&mut self) -> Option<Frame> {
            self.peek()?;
            self.queued.pop_front().map(|(_, frame)| frame)
        }
    }

    fn frame(n: u64) -> Vec<f32> {
        (0..FRAME)
            .map(|i| (n as usize * FRAME + i) as f32)
            .collect()
    }

    fn processed(n: u64) -> Vec<f32> {
        frame(n).iter().map(|s| -s).collect()
    }

    /// Whether `out` is frame `n`'s result: exactly, past the join to a stand-in before.
    fn result_of(out: &[f32], n: u64) -> bool {
        out[FADE..] == processed(n)[FADE..]
    }

    /// Whether `out` stands in for frame `n`'s result: its input, as far behind, turned
    /// down (or not), and nothing else.
    fn stands_in_for(out: &[f32], n: u64) -> bool {
        let input = frame(n);
        let gain = out[FRAME - 1] / input[FRAME - 1];
        (0.0..=1.0).contains(&gain)
            && out[FADE..]
                .iter()
                .zip(&input[FADE..])
                .all(|(o, i)| (o - i * gain).abs() <= 1e-3 * i.abs().max(1.0))
    }

    fn handover(
        cost: impl Fn(u64) -> Duration + 'static,
    ) -> (TestClock, Handover<TestClock, TestWorker>) {
        let clock = TestClock::new();
        let worker = TestWorker::new(&clock, cost);
        (clock.clone(), Handover::new(clock, worker, 0))
    }

    /// Processes frame `n` at `at`.
    fn at(
        clock: &TestClock,
        handover: &mut Handover<TestClock, TestWorker>,
        at: Duration,
        n: u64,
    ) -> (Vec<f32>, Timely) {
        // Never back: a frame due before the last one's wait ended comes right after it.
        clock.set(at.max(clock.elapsed()));
        let mut out = vec![0.0; FRAME];
        let handed = handover.process(&frame(n), &mut out);
        (out, handed.timely)
    }

    /// Frame `n` every 10 ms, as a call paces them.
    fn paced(
        clock: &TestClock,
        handover: &mut Handover<TestClock, TestWorker>,
        frames: std::ops::Range<u64>,
    ) -> Vec<(Vec<f32>, Timely)> {
        frames
            .map(|n| at(clock, handover, 10 * MS * n as u32, n))
            .collect()
    }

    #[test]
    fn each_result_comes_in_its_own_frame_and_on_time() {
        let (clock, mut handover) = handover(|_| MS / 2);
        assert_eq!(handover.delay(), 0, "no delay of its own");
        let out = paced(&clock, &mut handover, 0..20);
        for (n, result) in out.iter().enumerate() {
            let n = n as u64;
            assert_eq!(result, &(processed(n), Timely::OnTime), "frame {n}");
        }
    }

    #[test]
    fn a_result_not_back_within_the_wait_is_late_and_a_stand_in_goes_out_instead() {
        // Frames 5 to 9 take 35 ms each; the rest half a millisecond.
        let (clock, mut handover) = handover(|n| {
            if (5..10).contains(&n) {
                35 * MS
            } else {
                MS / 2
            }
        });
        let out = paced(&clock, &mut handover, 0..40);
        for (n, (samples, timely)) in out.iter().enumerate() {
            let n = n as u64;
            match timely {
                Timely::OnTime => assert!(result_of(samples, n), "frame {n}"),
                Timely::Late => assert!(
                    stands_in_for(samples, n),
                    "frame {n}: the input, as far behind, turned down"
                ),
                Timely::Burst => panic!("frame {n}: excused, at 10 ms apart"),
            }
        }
        let late: Vec<u64> = (0..40)
            .filter(|n| out[*n as usize].1 == Timely::Late)
            .collect();
        // The worker is busy with the slow ones until 225 ms, and the frames behind them
        // wait in its queue, which fills: most of frames 15 to 22 aren't handed over at
        // all. Then it catches up at once: from frame 23 all is on time.
        assert_eq!(late, (5..23).collect::<Vec<_>>());
        assert!(
            out[23..]
                .iter()
                .all(|(_, timely)| *timely == Timely::OnTime)
        );
    }

    #[test]
    fn frames_handed_over_at_once_each_wait_for_their_own_result() {
        let (clock, mut handover) = handover(|_| MS);
        let _ = paced(&clock, &mut handover, 0..5);
        // Capture caught up after a hiccup: three frames at 40 ms, back to back. Each
        // result takes a millisecond, and each is waited for.
        for n in 5..8 {
            let result = at(&clock, &mut handover, clock.elapsed(), n);
            assert_eq!(result, (processed(n), Timely::OnTime), "frame {n}");
        }
        let result = at(&clock, &mut handover, 80 * MS, 8);
        assert_eq!(result, (processed(8), Timely::OnTime));
    }

    #[test]
    fn frames_in_pairs_are_waited_for_as_long_as_a_slow_model_frame() {
        // libwebrtc's capture on macOS hands frames over in pairs each 20 ms. Paced
        // like that, DFN3 took up to about 3 ms a frame on the reference Mac (docs/
        // research/noise-suppression.md, "Late frames"): each frame still gets its own.
        let (clock, mut handover) = handover(|_| 3 * MS);
        for pair in 0..10u64 {
            for n in [2 * pair, 2 * pair + 1] {
                let (out, timely) = at(&clock, &mut handover, 20 * MS * pair as u32, n);
                assert_eq!(timely, Timely::OnTime, "frame {n}");
                assert!(result_of(&out, n), "frame {n}");
            }
        }
    }

    #[test]
    fn pairs_against_a_model_slower_than_the_wait_still_add_up_to_too_slow() {
        // macOS's pairs, and a model that takes 5 ms a frame: the first of each pair is
        // late (the model had the whole wait for it), the second excused (right behind
        // it). Half the frames count: far past what the processor allows.
        // (After the start's first frames, which are excused anyway.)
        let (clock, mut handover) = handover(|n| if n < 4 { MS / 2 } else { 5 * MS });
        let _ = paced(&clock, &mut handover, 0..4);
        let mut budget = crate::noise::budget::Budget::default();
        let mut too_slow = false;
        for pair in 2..12u64 {
            for n in [2 * pair, 2 * pair + 1] {
                let (_, timely) = at(&clock, &mut handover, 20 * MS * pair as u32, n);
                let expected = if n % 2 == 0 {
                    Timely::Late
                } else {
                    Timely::Burst
                };
                assert_eq!(timely, expected, "frame {n}");
                too_slow |= budget.record(timely == Timely::Late);
            }
        }
        assert!(too_slow, "the processor falls back");
    }

    #[test]
    fn excused_frames_never_chain() {
        // A stuck worker and capture catching up a millisecond apart: each frame comes
        // right behind the one before, but only one right behind a late one is excused.
        let (clock, mut handover) = handover(|n| if n == 5 { 10 * WAIT } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..5);
        let timely: Vec<Timely> = (5..25)
            .map(|n| at(&clock, &mut handover, 50 * MS + MS * (n - 5) as u32, n).1)
            .collect();
        let late = timely.iter().filter(|t| **t == Timely::Late).count();
        let missed = timely.iter().filter(|t| **t != Timely::OnTime).count();
        assert!(missed >= 8, "{timely:?}");
        assert!(
            2 * late >= missed,
            "at least every other miss counts: {timely:?}"
        );
        assert!(
            !timely
                .windows(2)
                .any(|w| w == [Timely::Burst, Timely::Burst]),
            "{timely:?}"
        );
    }

    #[test]
    fn a_frame_right_behind_a_missed_one_is_excused_but_not_behind_one_on_time() {
        // Frame 4 takes 9 ms: missed, with the whole wait for itself. Frame 5 comes
        // right behind it, while the worker is still on 4: missed, but not its fault.
        // Frame 7 comes right behind 6, which was on time, and takes 5 ms: late.
        let (clock, mut handover) = handover(|n| match n {
            4 => 9 * MS,
            7 => 5 * MS,
            _ => MS / 2,
        });
        let _ = paced(&clock, &mut handover, 0..4);
        let start = 40 * MS;
        let result = at(&clock, &mut handover, start, 4);
        assert_eq!(result.1, Timely::Late);
        assert!(stands_in_for(&result.0, 4));
        assert!(
            clock.elapsed() - start >= WAIT && clock.elapsed() - start < WAIT + MS,
            "waited {:?}",
            clock.elapsed() - start
        );
        let result = at(&clock, &mut handover, clock.elapsed(), 5);
        assert_eq!(result.1, Timely::Burst);
        assert!(stands_in_for(&result.0, 5));
        // Their results, when they come, are dropped: the next frame gets its own.
        let result = at(&clock, &mut handover, 60 * MS, 6);
        assert_eq!(result.1, Timely::OnTime);
        assert!(result_of(&result.0, 6));
        let result = at(&clock, &mut handover, clock.elapsed(), 7);
        assert_eq!(result.1, Timely::Late);
        assert!(stands_in_for(&result.0, 7));
    }

    #[test]
    fn results_from_before_a_restart_never_go_out() {
        let (clock, mut handover) = handover(|n| if n == 4 { 15 * MS } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..5);
        handover.restart();
        // Frame 4's result comes back during frame 5, which waits for it to be done.
        let out = paced(&clock, &mut handover, 5..10);
        assert_eq!(
            out[0],
            (vec![0.0; FRAME], Timely::Burst),
            "missed as the worker starts afresh: silence, nothing old"
        );
        // Frame 6 joins on from the silence; then each frame is its own result.
        assert_eq!(out[1].1, Timely::OnTime);
        assert!(result_of(&out[1].0, 6));
        for (k, result) in out.iter().enumerate().skip(2) {
            let n = 5 + k as u64;
            assert_eq!(result, &(processed(n), Timely::OnTime), "frame {n}");
        }
        let resets: Vec<u64> = handover
            .worker()
            .handed
            .iter()
            .filter(|(_, reset)| *reset)
            .map(|(n, _)| *n)
            .collect();
        assert_eq!(
            resets,
            [0, 5],
            "the suppressor starts afresh at the restart"
        );
    }

    #[test]
    fn a_slow_start_after_a_restart_isnt_late() {
        // The reset makes the first frame after a start slower: past the wait, and past
        // the next frame's.
        let (clock, mut handover) = handover(|n| if n == 5 { 15 * MS } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..5);
        handover.restart();
        let out = paced(&clock, &mut handover, 5..10);
        for (k, result) in out[..2].iter().enumerate() {
            assert_eq!(
                result,
                &(vec![0.0; FRAME], Timely::Burst),
                "frame {}: missed, not counted late, silence: no result since the start",
                5 + k
            );
        }
        assert!(out[2..].iter().all(|(_, timely)| *timely == Timely::OnTime));
    }

    #[test]
    fn a_stuck_worker_is_late_and_the_restart_waits_for_room() {
        // Stuck from frame 3 on.
        let (clock, mut handover) = handover(|n| {
            if n >= 3 {
                Duration::from_secs(3600)
            } else {
                MS / 2
            }
        });
        let out = paced(&clock, &mut handover, 0..20);
        assert_eq!(out[2], (processed(2), Timely::OnTime));
        for (n, (samples, timely)) in out.iter().enumerate().skip(3) {
            assert_eq!(*timely, Timely::Late, "frame {n}");
            assert!(stands_in_for(samples, n as u64), "frame {n}");
        }
        let handed: Vec<u64> = handover.worker().handed.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            handed,
            (0..11).collect::<Vec<_>>(),
            "then the queue is full"
        );
        handover.restart();
        let out = paced(&clock, &mut handover, 20..22);
        // Frames 20 and 21 found no room: no start to excuse them, still late. The one
        // handed next starts afresh.
        assert!(out.iter().all(|(_, timely)| *timely == Timely::Late));
        handover.worker.queued.clear();
        let _ = paced(&clock, &mut handover, 22..23);
        let last = *handover.worker().handed.last().unwrap();
        assert_eq!(last, (22, true));
    }

    // A late frame in a call: what goes out in its place.

    /// Room noise as a quiet room's microphone picks it up: about -55 dBFS.
    const ROOM: f32 = 100.0;
    /// What Strong leaves of it in a pause: about -90 dBFS.
    const HISS: f32 = 1.7;

    /// Even noise in -1 to 1, the same each run: sample `i` of frame `n`.
    fn noise(seed: u64, n: u64, i: usize) -> f32 {
        let mut x = (seed << 48) ^ (n << 16) ^ i as u64;
        x = x.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x >> 29;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 32;
        (x % 20_001) as f32 / 10_000.0 - 1.0
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    /// The hand-over, with a worker that does `suppress` to each frame.
    fn suppressing(
        cost: impl Fn(u64) -> Duration + 'static,
        suppress: impl Fn(u64, &mut [f32; FRAME]) + 'static,
    ) -> (TestClock, Handover<TestClock, TestWorker>) {
        let clock = TestClock::new();
        let mut worker = TestWorker::new(&clock, cost);
        worker.suppress = Box::new(suppress);
        (clock.clone(), Handover::new(clock, worker, 0))
    }

    /// Feeds `input(n)` as frame `n` for each of `frames`, a frame each 10 ms, except
    /// that those in `back_to_back` come right after the one before (capture catching
    /// up). Returns each frame that went out.
    fn feed(
        clock: &TestClock,
        handover: &mut Handover<TestClock, TestWorker>,
        frames: std::ops::Range<u64>,
        back_to_back: &[u64],
        input: impl Fn(u64) -> Vec<f32>,
    ) -> Vec<(Vec<f32>, Timely)> {
        frames
            .map(|n| {
                if !back_to_back.contains(&n) {
                    clock.set(10 * MS * n as u32);
                }
                let mut out = vec![0.0; FRAME];
                let handed = handover.process(&input(n), &mut out);
                (out, handed.timely)
            })
            .collect()
    }

    /// Frames 10 and 30 to 32 take 15 ms (late, and the frames behind them until the
    /// worker catches up: 11, and 33 and 34), frame 50 takes 9 ms and frame 51 comes right
    /// behind it (missed too, excused); the rest half a millisecond.
    fn late_now_and_then(n: u64) -> Duration {
        match n {
            10 | 30..=32 => 15 * MS,
            50 => 9 * MS,
            _ => MS / 2,
        }
    }
    const MISSED_FRAMES: [u64; 9] = [10, 11, 30, 31, 32, 33, 34, 50, 51];

    #[test]
    fn in_a_pause_a_late_frame_is_no_louder_than_what_the_suppressor_lets_through() {
        // Room noise with a key click in every missed frame; the suppressor leaves a
        // faint hiss of its own, whatever comes in.
        let room = |n: u64| -> Vec<f32> {
            (0..FRAME)
                .map(|i| {
                    let click = if MISSED_FRAMES.contains(&n) && (100..300).contains(&i) {
                        8_000.0 * noise(2, n, i)
                    } else {
                        0.0
                    };
                    ROOM * noise(1, n, i) + click
                })
                .collect()
        };
        let (clock, mut handover) = suppressing(late_now_and_then, |n, samples| {
            for (i, s) in samples.iter_mut().enumerate() {
                *s = HISS * noise(3, n, i);
            }
        });
        let out = feed(&clock, &mut handover, 0..80, &[51], room);
        let missed: Vec<u64> = (0..80)
            .filter(|n| out[*n as usize].1 != Timely::OnTime)
            .collect();
        assert_eq!(missed, MISSED_FRAMES, "the frames chosen, and only those");
        // What the suppressor lets through, at most: 3 dB over its hiss.
        let most = rms(&(0..FRAME)
            .map(|i| HISS * noise(3, 0, i))
            .collect::<Vec<_>>())
            * 1.41;
        for (n, (samples, _)) in out.iter().enumerate().skip(1) {
            assert!(
                rms(samples) <= most,
                "frame {n}: {:.1} dB over the hiss",
                20.0 * (rms(samples) / most * 1.41).log10()
            );
        }
    }

    /// A voice's fundamental, low and loud: one sample to the next it moves little, so
    /// a step shows.
    fn voice(n: u64) -> Vec<f32> {
        (0..FRAME)
            .map(|i| {
                let t = (n as usize * FRAME + i) as f32 / 48_000.0;
                VOICE * (std::f32::consts::TAU * 75.0 * t).sin()
            })
            .collect()
    }
    const VOICE: f32 = 10_000.0;

    #[test]
    fn a_late_frame_joins_the_frames_around_it_without_a_step() {
        // The worker turns the voice upside down: a stand-in from the input is then as
        // far from the result as it can be at the joins.
        let (clock, mut handover) = handover(late_now_and_then);
        let out = feed(&clock, &mut handover, 0..80, &[51], voice);
        let missed: Vec<u64> = (0..80)
            .filter(|n| out[*n as usize].1 != Timely::OnTime)
            .collect();
        assert_eq!(missed, MISSED_FRAMES);
        let samples: Vec<f32> = out.iter().flat_map(|(s, _)| s.clone()).collect();
        // The voice's own largest step, and a few times that at the joins: a short
        // fade, not a click.
        let own = VOICE * std::f32::consts::TAU * 75.0 / 48_000.0;
        let largest = samples[FRAME..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(
            largest <= 4.0 * own,
            "a step of {largest:.0}, {:.1} times the voice's own",
            largest / own
        );
    }

    #[test]
    fn speech_passes_on_time_and_a_late_frame_in_it_keeps_its_level() {
        // A suppressor that keeps the voice as it is.
        let (clock, mut handover) = suppressing(late_now_and_then, |_, _| {});
        let out = feed(&clock, &mut handover, 0..80, &[51], voice);
        for (n, (samples, timely)) in out.iter().enumerate().skip(1) {
            let said = voice(n as u64);
            match timely {
                Timely::OnTime if !MISSED_FRAMES.contains(&(n as u64 - 1)) => {
                    assert_eq!(samples, &said, "frame {n}: the result, untouched");
                }
                Timely::OnTime => {
                    assert_eq!(
                        samples[FADE..],
                        said[FADE..],
                        "frame {n}: the result, after the fade from the stand-in"
                    );
                }
                _ => assert!(
                    rms(samples) >= rms(&said) * 0.7,
                    "frame {n}: the voice stood in at {:.1} dB",
                    20.0 * (rms(samples) / rms(&said)).log10()
                ),
            }
        }
    }
}
