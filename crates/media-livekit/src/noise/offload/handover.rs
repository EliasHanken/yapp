//! The audio thread's side of the hand-over, apart from any thread or clock: which
//! result goes out for each frame, how long to wait for it, what a missed frame is, and
//! what goes out in its place ([`StandIn`]).
//! [`super::Offloaded`] runs it with the system's clock and a real thread; the tests here
//! with a clock and a worker they move step by step.

use std::time::{Duration, Instant};

use super::super::FRAME;
use super::super::clock::Clock;
use super::stand_in::StandIn;

/// A result still missing this long after its frame was handed over is late: three
/// quarters of a frame, so a call paced at 10 ms with a little jitter still counts it.
pub(super) const LATE_AFTER: Duration = Duration::from_micros(7_500);
/// Frames after a (re)start whose results may come late without counting: the
/// suppressor's reset comes first (DFN3's takes about 3 ms).
pub(super) const STARTING_FRAMES: u64 = 3;
/// How long the audio thread waits for a result in a burst, at most. On macOS every
/// other frame is one: libwebrtc's capture there takes 20 ms from the device at a time
/// and hands it over as two frames back to back, so the second waits for the first's
/// result, a whole DFN3 frame. Paced like that, DFN3 took a median 0.8 to 1.4 ms a
/// frame on the reference Mac, p99 up to 2.8 ms (docs/research/noise-suppression.md,
/// "Late frames"; 2 ms missed up to a third of the pairs): this is room for nearly all
/// of them, and well within the 20 ms the capture thread has for the pair.
pub(super) const BURST_WAIT: Duration = Duration::from_millis(4);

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
    OnTime,
    /// The suppressor hadn't had a frame's time yet: waited for a moment, and the
    /// result came or a stand-in went out.
    Burst,
    /// Missed: the suppressor had a frame's time, or its worker is stuck.
    Late,
}

/// What became of a frame handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Handed {
    pub timely: Timely,
    /// A result was due and wasn't back: a stand-in went out in its place.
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
    /// The first frame since the last (re)start: results for earlier ones are stale.
    fresh_from: u64,
    /// When the last frame was handed over, if it was (the worker's queue wasn't full).
    last_handed: Option<Instant>,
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
            fresh_from: 0,
            last_handed: None,
            // The suppressor's own delay, and the frame it is behind.
            dry: DelayLine::new(suppressor_delay + FRAME),
            dry_frame: vec![0.0; FRAME],
            stand_in: StandIn::new(),
        }
    }

    /// How far behind its input the output is, in samples.
    #[cfg(test)]
    pub(super) fn delay(&self) -> usize {
        self.dry.buffer.len()
    }

    #[cfg(test)]
    pub(super) fn worker(&self) -> &W {
        &self.worker
    }

    /// Hands `input` ([`FRAME`] samples) over and puts the result for the frame before
    /// into `output`, or a stand-in if it isn't back. Doesn't allocate or lock; waits
    /// (spinning) at most [`BURST_WAIT`], and only in a burst.
    pub(super) fn process(&mut self, input: &[f32], output: &mut [f32]) -> Handed {
        self.dry.process(input, &mut self.dry_frame);
        let now = self.clock.now();
        let number = self.next;
        self.next += 1;
        let mut frame = Frame {
            number,
            reset: number == self.fresh_from,
            samples: [0.0; FRAME],
        };
        frame.samples.copy_from_slice(input);
        // Full: the worker is stuck. That frame's result will be missing, and if it was
        // to start afresh, the next one does.
        let handed = self.worker.hand(frame);
        if !handed && number == self.fresh_from {
            self.fresh_from += 1;
        }
        let handed_before = std::mem::replace(&mut self.last_handed, handed.then_some(now));

        let Some(due) = number.checked_sub(1).filter(|due| *due >= self.fresh_from) else {
            // The first frame since a start: nothing is due yet (and the stand-in is
            // silence).
            self.stand_in.missed(&self.dry_frame, output);
            return Handed {
                timely: Timely::OnTime,
                stood_in: false,
            };
        };
        if self.take(due, output) {
            return self.result(Timely::OnTime, output);
        }
        // Just after a (re)start the suppressor also has its reset to do: not late yet.
        let starting = due < self.fresh_from + STARTING_FRAMES;
        let burst = starting || handed_before.is_some_and(|at| now.duration_since(at) < LATE_AFTER);
        if !burst {
            return self.missed(Timely::Late, output);
        }
        while self.clock.now().duration_since(now) < BURST_WAIT {
            std::hint::spin_loop();
            if self.take(due, output) {
                return self.result(Timely::Burst, output);
            }
        }
        self.missed(Timely::Burst, output)
    }

    /// `output` holds the result due, going out.
    fn result(&mut self, timely: Timely, output: &mut [f32]) -> Handed {
        self.stand_in.result(output);
        Handed {
            timely,
            stood_in: false,
        }
    }

    /// The result due isn't back: a stand-in goes out.
    fn missed(&mut self, timely: Timely, output: &mut [f32]) -> Handed {
        self.stand_in.missed(&self.dry_frame, output);
        Handed {
            timely,
            stood_in: true,
        }
    }

    /// Starts afresh, as at the first frame: nothing from before goes out. The delay
    /// line is emptied here, results still to come are dropped as they arrive, and the
    /// suppressor forgets what it saw before it takes the next frame.
    pub(super) fn restart(&mut self) {
        self.dry.clear();
        self.stand_in.restart();
        self.fresh_from = self.next;
    }

    /// Puts frame `due`'s result into `output` if it's back. Results come in order:
    /// older ones than that came too late, and are dropped.
    fn take(&mut self, due: u64, output: &mut [f32]) -> bool {
        while let Some(number) = self.worker.peek() {
            if number > due {
                return false;
            }
            if let Some(result) = self.worker.pop()
                && result.number == due
            {
                output.copy_from_slice(&result.samples);
                return true;
            }
        }
        false
    }
}

/// A fixed delay, sample by sample.
struct DelayLine {
    buffer: Vec<f32>,
    at: usize,
}

impl DelayLine {
    fn new(samples: usize) -> DelayLine {
        DelayLine {
            buffer: vec![0.0; samples.max(1)],
            at: 0,
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
    }

    fn process(&mut self, input: &[f32], output: &mut [f32]) {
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
        clock.set(at);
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
    fn results_come_one_frame_behind_and_on_time() {
        let (clock, mut handover) = handover(|_| MS / 2);
        assert_eq!(handover.delay(), FRAME, "one frame behind");
        let out = paced(&clock, &mut handover, 0..20);
        assert_eq!(
            out[0],
            (vec![0.0; FRAME], Timely::OnTime),
            "nothing due yet"
        );
        for (n, result) in out.iter().enumerate().skip(1) {
            let n = n as u64;
            assert_eq!(result, &(processed(n - 1), Timely::OnTime), "frame {n}");
        }
    }

    #[test]
    fn a_result_not_back_in_time_is_late_and_a_stand_in_goes_out_instead() {
        // Frames 5 to 9 take 35 ms each; the rest half a millisecond.
        let (clock, mut handover) = handover(|n| {
            if (5..10).contains(&n) {
                35 * MS
            } else {
                MS / 2
            }
        });
        let out = paced(&clock, &mut handover, 0..40);
        for (n, (samples, timely)) in out.iter().enumerate().skip(1) {
            let n = n as u64;
            match timely {
                Timely::OnTime => assert!(result_of(samples, n - 1), "frame {n}"),
                Timely::Late => assert!(
                    stands_in_for(samples, n - 1),
                    "frame {n}: the input, as far behind, turned down"
                ),
                Timely::Burst => panic!("frame {n}: a burst, at 10 ms apart"),
            }
        }
        let late: Vec<u64> = (0..40)
            .filter(|n| out[*n as usize].1 == Timely::Late)
            .collect();
        // Frame 5's result is due at 60 ms and back at 85. The worker is busy with the
        // slow ones until 225 ms and its queue fills, so most of frames 15 to 23 aren't
        // handed over at all. Then it catches up at once: from frame 25 all is on time.
        assert_eq!(late, (6..25).collect::<Vec<_>>());
        assert!(
            out[25..]
                .iter()
                .all(|(_, timely)| *timely == Timely::OnTime)
        );
    }

    #[test]
    fn frames_handed_over_at_once_are_waited_for_and_not_late() {
        let (clock, mut handover) = handover(|_| MS);
        let _ = paced(&clock, &mut handover, 0..5);
        // Capture caught up after a hiccup: three frames at 40 ms, back to back. Each
        // result takes a millisecond, after the one before: each is waited for.
        for n in 5..8 {
            let result = at(&clock, &mut handover, clock.elapsed(), n);
            assert_eq!(result, (processed(n - 1), Timely::Burst), "frame {n}");
        }
        // And it's back in step at the next frame.
        let result = at(&clock, &mut handover, 80 * MS, 8);
        assert_eq!(result, (processed(7), Timely::OnTime));
    }

    #[test]
    fn frames_in_pairs_are_waited_for_as_long_as_a_slow_model_frame() {
        // libwebrtc's capture on macOS hands frames over in pairs each 20 ms. Paced
        // like that, DFN3 took up to about 3 ms a frame on the reference Mac (docs/
        // research/noise-suppression.md, "Late frames"): the second of a pair waits.
        let (clock, mut handover) = handover(|_| 3 * MS);
        for pair in 0..10u64 {
            for n in [2 * pair, 2 * pair + 1] {
                let (out, timely) = at(&clock, &mut handover, 20 * MS * pair as u32, n);
                if n > 0 {
                    assert!(result_of(&out, n - 1), "frame {n} ({timely:?})");
                }
            }
        }
    }

    #[test]
    fn a_burst_result_not_back_within_the_wait_is_stood_in_for_but_not_late() {
        let (clock, mut handover) = handover(|n| if n == 4 { 5 * MS } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..5);
        let start = clock.elapsed();
        let result = at(&clock, &mut handover, start, 5);
        assert_eq!(result.1, Timely::Burst);
        assert!(stands_in_for(&result.0, 4));
        assert!(
            clock.elapsed() - start >= BURST_WAIT && clock.elapsed() - start < BURST_WAIT + MS,
            "waited {:?}",
            clock.elapsed() - start
        );
        // Its result, when it comes, is dropped: the next frame gets its own.
        let result = at(&clock, &mut handover, 50 * MS, 6);
        assert_eq!(result.1, Timely::OnTime);
        assert!(result_of(&result.0, 5));
    }

    #[test]
    fn results_from_before_a_restart_never_go_out() {
        let (clock, mut handover) = handover(|n| if n == 4 { 15 * MS } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..5);
        handover.restart();
        // Frame 4's result comes back during frame 5: it is from before.
        let out = paced(&clock, &mut handover, 5..10);
        assert_eq!(
            out[0],
            (vec![0.0; FRAME], Timely::OnTime),
            "nothing due, nothing old"
        );
        for (k, result) in out.iter().enumerate().skip(1) {
            let n = 5 + k as u64;
            assert!(result_of(&result.0, n - 1), "frame {n}");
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
        // The reset makes the first frames after a start slower: past the wait.
        let (clock, mut handover) = handover(|n| if n == 5 { 15 * MS } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..5);
        handover.restart();
        let out = paced(&clock, &mut handover, 5..10);
        assert_eq!(out[1].1, Timely::Burst, "missed, but not counted late");
        assert_eq!(
            out[1].0,
            vec![0.0; FRAME],
            "silence: no result since the start to match"
        );
        assert!(out[2..].iter().all(|(_, timely)| *timely == Timely::OnTime));
    }

    #[test]
    fn a_result_back_early_waits_for_its_own_frame() {
        // Frame 0 holds the worker up until 75 ms, so its queue is full at 80 ms.
        let (clock, mut handover) = handover(|n| if n == 0 { 75 * MS } else { MS / 2 });
        let _ = paced(&clock, &mut handover, 0..7);
        handover.restart();
        let out = paced(&clock, &mut handover, 7..11);
        assert_eq!(out[1].1, Timely::OnTime, "frame 8");
        assert!(result_of(&out[1].0, 7), "frame 8");
        // Frame 8 found no room: nothing comes for it. Frame 9's result comes back
        // while frame 9 waits for 8's, and is kept for frame 10.
        assert_eq!(out[2].1, Timely::Burst, "frame 9");
        assert!(stands_in_for(&out[2].0, 8), "frame 9");
        assert_eq!(out[3].1, Timely::OnTime, "frame 10");
        assert!(result_of(&out[3].0, 9), "frame 10");
    }

    #[test]
    fn a_stuck_worker_is_late_and_the_restart_waits_for_room() {
        // Stuck from frame 2 on.
        let (clock, mut handover) = handover(|n| {
            if n >= 2 {
                Duration::from_secs(3600)
            } else {
                MS / 2
            }
        });
        let out = paced(&clock, &mut handover, 0..20);
        assert_eq!(out[2], (processed(1), Timely::OnTime));
        // Frame 2's result is waited for, as one of the first: the suppressor resets.
        assert_eq!(out[3].1, Timely::Burst);
        assert!(stands_in_for(&out[3].0, 2));
        for (n, (samples, timely)) in out.iter().enumerate().skip(4) {
            let n = n as u64;
            assert_eq!(*timely, Timely::Late, "frame {n}");
            assert!(stands_in_for(samples, n - 1), "frame {n}");
        }
        let handed: Vec<u64> = handover.worker().handed.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            handed,
            (0..10).collect::<Vec<_>>(),
            "then the queue is full"
        );
        handover.restart();
        let _ = paced(&clock, &mut handover, 20..22);
        // Frames 20 and 21 found no room; the one handed next starts afresh.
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

    /// Frames 10 and 30 to 32 take 15 ms (late; the worker catches up by frame 35), frame
    /// 50 takes 5 ms and frame 51 comes right behind it (a burst whose wait runs out);
    /// the rest half a millisecond.
    fn late_now_and_then(n: u64) -> Duration {
        match n {
            10 | 30..=32 => 15 * MS,
            50 => 5 * MS,
            _ => MS / 2,
        }
    }
    const LATE_FRAMES: [u64; 6] = [11, 31, 32, 33, 34, 51];

    #[test]
    fn in_a_pause_a_late_frame_is_no_louder_than_what_the_suppressor_lets_through() {
        // Room noise with a key click in every late frame; the suppressor leaves a
        // faint hiss of its own, whatever comes in.
        let room = |n: u64| -> Vec<f32> {
            (0..FRAME)
                .map(|i| {
                    let click = if LATE_FRAMES.contains(&(n + 1)) && (100..300).contains(&i) {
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
        assert_eq!(missed, LATE_FRAMES, "the frames chosen, and only those");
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
        assert_eq!(missed, LATE_FRAMES);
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
            let said = voice(n as u64 - 1);
            match timely {
                Timely::OnTime if !LATE_FRAMES.contains(&(n as u64 - 1)) => {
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
