//! A suppressor on a thread of its own, one frame behind the audio thread: for one that
//! allocates or may take a while (DFN3 through tract), which the audio thread must not
//! wait on.
//!
//! Each 10 ms the audio thread hands the new frame over and takes the result for the
//! one before, through wait-free rings: no lock, no allocation, no waiting. Frames carry
//! a number, so a result always goes out in its own frame's place. A result not back
//! in time is a missed frame: the audio thread sends the frame unprocessed instead
//! (delayed by as much, so the audio stays continuous) and drops the result when it
//! comes.
//!
//! Missed frames are told apart: [`Timely::Late`] when the suppressor had a whole frame's
//! time and still wasn't done (the machine is too slow for it, which the caller counts
//! against a [`super::budget::Budget`]); [`Timely::Burst`] when the audio thread came
//! back sooner than that, as it does when capture hands over several frames at once
//! after a hiccup. In a burst the audio thread waits a moment for the result
//! ([`BURST_WAIT`], spinning: DFN3 takes about half a millisecond a frame), so a burst
//! doesn't let the noise through.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use super::{FRAME, Suppressor};

/// Frames the rings hold each way: room for capture catching up on 80 ms at once.
const RING_FRAMES: usize = 8;
/// How long the thread sleeps when there's nothing to do, at most (it is woken for each
/// frame).
const IDLE: Duration = Duration::from_millis(50);
/// A result still missing this long after its frame was handed over is late: three
/// quarters of a frame, so a call paced at 10 ms with a little jitter still counts it.
const LATE_AFTER: Duration = Duration::from_micros(7_500);
/// Frames after a (re)start whose results may come late without counting: the
/// suppressor's reset comes first (DFN3's takes about 3 ms).
const STARTING_FRAMES: u64 = 3;
/// How long the audio thread waits for a result in a burst, at most.
const BURST_WAIT: Duration = Duration::from_millis(2);

/// A numbered frame, going to the thread or coming back.
struct Frame {
    number: u64,
    /// The suppressor forgets what came before this frame ([`Suppressor::reset`]).
    reset: bool,
    samples: [f32; FRAME],
}

pub(crate) struct Offloaded {
    to_worker: Producer<Frame>,
    from_worker: Consumer<Frame>,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    /// The next frame's number.
    next: u64,
    /// The first frame since the last (re)start: results for earlier ones are stale.
    fresh_from: u64,
    /// When the last frame was handed over, if it was (the rings weren't full).
    last_handed: Option<Instant>,
    /// The input, delayed as much as the processed output: what goes out for a missed
    /// frame.
    dry: DelayLine,
    dry_frame: Vec<f32>,
}

/// Whether a frame's result was back in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Timely {
    OnTime,
    /// The suppressor hadn't had a frame's time yet: waited for a moment, and the
    /// result came or the frame went out unprocessed.
    Burst,
    /// Missed: the suppressor had a frame's time, or its thread is stuck.
    Late,
}

impl Offloaded {
    /// Starts a thread, makes the suppressor there with `make` and returns once it is
    /// ready (blocks meanwhile: not on the audio thread, nor an async one).
    pub(crate) fn start<F>(make: F) -> Result<Offloaded, String>
    where
        F: FnOnce() -> Result<Box<dyn Suppressor>, String> + Send + 'static,
    {
        let (to_worker, worker_in) = RingBuffer::new(RING_FRAMES);
        let (worker_out, from_worker) = RingBuffer::new(RING_FRAMES);
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, made) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("yapp-noise".into())
            .spawn({
                let stop = stop.clone();
                move || match make() {
                    Ok(suppressor) => {
                        let _ = ready.send(Ok(suppressor.delay()));
                        work(suppressor, worker_in, worker_out, &stop);
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                }
            })
            .map_err(|e| format!("starting its thread: {e}"))?;
        let suppressor_delay = match made.recv() {
            Ok(Ok(delay)) => delay,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("its thread stopped while setting it up".into()),
        };
        // The suppressor's own delay, and the frame it is behind.
        let delay = suppressor_delay + FRAME;
        Ok(Offloaded {
            to_worker,
            from_worker,
            worker: Some(worker),
            stop,
            next: 0,
            fresh_from: 0,
            last_handed: None,
            dry: DelayLine::new(delay),
            dry_frame: vec![0.0; FRAME],
        })
    }

    /// How far behind its input the output is, in samples.
    #[cfg(test)]
    pub(crate) fn delay(&self) -> usize {
        self.dry.buffer.len()
    }

    /// Hands `input` ([`FRAME`] samples) over and puts the result for the frame before
    /// into `output`. For the audio thread: doesn't allocate or lock; waits (spinning)
    /// at most [`BURST_WAIT`], and only in a burst.
    pub(crate) fn process(&mut self, input: &[f32], output: &mut [f32]) -> Timely {
        self.dry.process(input, &mut self.dry_frame);
        let now = Instant::now();
        let number = self.next;
        self.next += 1;
        let mut frame = Frame {
            number,
            reset: number == self.fresh_from,
            samples: [0.0; FRAME],
        };
        frame.samples.copy_from_slice(input);
        // Full: the thread is stuck. That frame's result will be missing, and if it was
        // to start afresh, the next one does.
        let handed = self.to_worker.push(frame).is_ok();
        if !handed && number == self.fresh_from {
            self.fresh_from += 1;
        }
        let handed_before = std::mem::replace(&mut self.last_handed, handed.then_some(now));
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }

        let Some(due) = number.checked_sub(1).filter(|due| *due >= self.fresh_from) else {
            // The first frame since a start: nothing is due yet.
            output.copy_from_slice(&self.dry_frame);
            return Timely::OnTime;
        };
        if self.take(due, output) {
            return Timely::OnTime;
        }
        // Just after a (re)start the suppressor also has its reset to do: not late yet.
        let starting = due < self.fresh_from + STARTING_FRAMES;
        let burst = starting || handed_before.is_some_and(|at| now.duration_since(at) < LATE_AFTER);
        if !burst {
            output.copy_from_slice(&self.dry_frame);
            return Timely::Late;
        }
        while now.elapsed() < BURST_WAIT {
            std::hint::spin_loop();
            if self.take(due, output) {
                return Timely::Burst;
            }
        }
        output.copy_from_slice(&self.dry_frame);
        Timely::Burst
    }

    /// Starts afresh, as at the first frame: nothing from before goes out. The delay
    /// line is emptied here, results still to come are dropped as they arrive, and the
    /// suppressor forgets what it saw before it takes the next frame. For the audio
    /// thread: when the suppressor runs again after a pause or a gap in capture.
    pub(crate) fn restart(&mut self) {
        self.dry.clear();
        self.fresh_from = self.next;
    }

    /// Puts frame `due`'s result into `output` if it's back. Results come in order:
    /// older ones than that came too late, and are dropped.
    fn take(&mut self, due: u64, output: &mut [f32]) -> bool {
        while let Ok(result) = self.from_worker.peek() {
            if result.number > due {
                return false;
            }
            if let Ok(result) = self.from_worker.pop()
                && result.number == due
            {
                output.copy_from_slice(&result.samples);
                return true;
            }
        }
        false
    }
}

impl Drop for Offloaded {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn work(
    mut suppressor: Box<dyn Suppressor>,
    mut input: Consumer<Frame>,
    mut output: Producer<Frame>,
    stop: &AtomicBool,
) {
    let mut processed = [0.0; FRAME];
    while !stop.load(Ordering::SeqCst) {
        while let Ok(mut frame) = input.pop() {
            if frame.reset {
                suppressor.reset();
            }
            suppressor.process(&frame.samples, &mut processed);
            frame.samples = processed;
            // Full: the audio thread isn't taking results (it stopped calling); this
            // one is dropped.
            let _ = output.push(frame);
        }
        thread::park_timeout(IDLE);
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
    use std::sync::Mutex;
    use std::time::Instant;

    use super::*;

    /// Negates; waits as long as it's told to first.
    struct Negate(Arc<Mutex<Duration>>);

    impl Suppressor for Negate {
        fn process(&mut self, input: &[f32], output: &mut [f32]) {
            let wait = *self.0.lock().unwrap_or_else(|p| p.into_inner());
            thread::sleep(wait);
            for (o, i) in output.iter_mut().zip(input) {
                *o = -i;
            }
        }

        fn delay(&self) -> usize {
            0
        }
    }

    fn frame(n: usize) -> Vec<f32> {
        (0..FRAME).map(|i| (n * FRAME + i) as f32).collect()
    }

    /// Calls `process` every 10 ms, as the audio thread does.
    fn paced(offloaded: &mut Offloaded, frames: std::ops::Range<usize>) -> Vec<(Vec<f32>, Timely)> {
        let start = Instant::now();
        frames
            .enumerate()
            .map(|(k, n)| {
                let due = start + Duration::from_millis(10 * k as u64);
                thread::sleep(due.saturating_duration_since(Instant::now()));
                let mut out = vec![0.0; FRAME];
                let timely = offloaded.process(&frame(n), &mut out);
                (out, timely)
            })
            .collect()
    }

    #[test]
    fn results_come_one_frame_behind_and_on_time() {
        let wait = Arc::new(Mutex::new(Duration::ZERO));
        let mut offloaded = Offloaded::start(move || Ok(Box::new(Negate(wait)))).unwrap();
        assert_eq!(offloaded.delay(), FRAME, "one frame behind");
        let out = paced(&mut offloaded, 0..20);
        let mut late = 0;
        for (n, (samples, timely)) in out.iter().enumerate().skip(1) {
            if *timely != Timely::OnTime {
                // A busy machine (a shared CI runner) can keep the thread from waking
                // in time now and then; the budget allows for a few a second.
                late += 1;
                continue;
            }
            let want: Vec<f32> = frame(n - 1).iter().map(|s| -s).collect();
            assert_eq!(samples, &want, "frame {n} gives frame {}'s result", n - 1);
        }
        assert!(late <= 3, "{late} of 19 frames missed");
    }

    #[test]
    fn a_result_not_back_in_time_is_late_and_the_dry_frame_goes_out_instead() {
        let wait = Arc::new(Mutex::new(Duration::ZERO));
        let mut offloaded = Offloaded::start({
            let wait = wait.clone();
            move || Ok(Box::new(Negate(wait)))
        })
        .unwrap();
        let _ = paced(&mut offloaded, 0..5);
        *wait.lock().unwrap() = Duration::from_millis(35);
        let slow = paced(&mut offloaded, 5..15);
        let late = slow.iter().filter(|(_, t)| *t == Timely::Late).count();
        assert!(late >= 4, "{late} late of 10");
        for (k, (samples, timely)) in slow.iter().enumerate() {
            if *timely == Timely::Late {
                assert_eq!(
                    samples,
                    &frame(5 + k - 1),
                    "the input, as far behind as a result would be"
                );
            }
        }
        // Fast again: back on time, and in step (late results were dropped).
        *wait.lock().unwrap() = Duration::ZERO;
        let again = paced(&mut offloaded, 15..40);
        let on_time = again
            .iter()
            .enumerate()
            .filter(|(_, (_, timely))| *timely == Timely::OnTime)
            .inspect(|(k, (samples, _))| {
                let want: Vec<f32> = frame(15 + k - 1).iter().map(|s| -s).collect();
                assert_eq!(samples, &want, "frame {}", 15 + k);
            })
            .count();
        // The first few may still be dropping late results; then on time (a busy
        // machine may miss the odd one).
        assert!(on_time >= 18, "{on_time} of 25 on time");
    }

    #[test]
    fn frames_handed_over_at_once_are_missed_but_not_late() {
        let wait = Arc::new(Mutex::new(Duration::from_millis(1)));
        let mut offloaded = Offloaded::start(move || Ok(Box::new(Negate(wait)))).unwrap();
        let _ = paced(&mut offloaded, 0..5);
        // Capture caught up after a hiccup: three frames back to back.
        let mut out = vec![0.0; FRAME];
        let burst: Vec<Timely> = (5..8)
            .map(|n| offloaded.process(&frame(n), &mut out))
            .collect();
        assert!(burst.contains(&Timely::Burst), "{burst:?}");
        assert!(!burst.contains(&Timely::Late), "{burst:?}");
        let want: Vec<f32> = frame(6).iter().map(|s| -s).collect();
        assert_eq!(out, want, "waited for, the results go out in a burst too");
        // And it's back in step at the next frame.
        let next = paced(&mut offloaded, 8..10);
        let (samples, timely) = next.last().unwrap();
        assert_eq!(*timely, Timely::OnTime);
        let want: Vec<f32> = frame(8).iter().map(|s| -s).collect();
        assert_eq!(samples, &want);
    }
}
