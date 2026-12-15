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
//! ([`handover::BURST_WAIT`], spinning: DFN3 takes about half a millisecond a frame), so
//! a burst doesn't let the noise through. Those decisions are [`handover`]'s, apart from
//! the thread and the clock, so its tests drive them step by step; the tests here run
//! the real thread without timing it, and the hardware checks (`hardware`, ignored: run
//! by hand on a real machine) time it.
//!
//! The thread runs at the highest priority the system gives a program without
//! privileges, as the audio thread does: woken each 10 ms, it must run at once even when
//! every core is busy (a game, a build). At normal priority it waits its turn behind
//! them (up to a scheduler quantum, tens of milliseconds on Windows) and misses its
//! frame. It needs about half a millisecond a frame, and a suppressor too slow for the
//! machine is stopped by the caller's budget, so it can't hog a core.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle, Thread};

use rtrb::{Consumer, Producer, RingBuffer};

use super::clock::SharedClock;
use super::{FRAME, Suppressor};

mod handover;
mod stand_in;

use handover::{Frame, Handover, Worker};
pub(crate) use handover::{Handed, Timely};

/// Frames the rings hold each way: room for capture catching up on 80 ms at once.
const RING_FRAMES: usize = 8;

pub(crate) struct Offloaded {
    handover: Handover<SharedClock, Rings>,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

/// The wait-free rings to the thread and back.
struct Rings {
    to_worker: Producer<Frame>,
    from_worker: Consumer<Frame>,
    worker: Thread,
}

impl Worker for Rings {
    fn hand(&mut self, frame: Frame) -> bool {
        let handed = self.to_worker.push(frame).is_ok();
        self.worker.unpark();
        handed
    }

    fn peek(&self) -> Option<u64> {
        self.from_worker.peek().ok().map(|result| result.number)
    }

    fn pop(&mut self) -> Option<Frame> {
        self.from_worker.pop().ok()
    }
}

impl Offloaded {
    /// Starts a thread, makes the suppressor there with `make` and returns once it is
    /// ready (blocks meanwhile: not on the audio thread, nor an async one). The hand-over
    /// goes by `clock`: the system's, except in tests.
    pub(crate) fn start<F>(clock: SharedClock, make: F) -> Result<Offloaded, String>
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
                move || {
                    if let Err(e) = raise_priority() {
                        tracing::info!(error = %e, "noise suppression runs at normal priority");
                    }
                    match make() {
                        Ok(suppressor) => {
                            let _ = ready.send(Ok(suppressor.delay()));
                            work(suppressor, worker_in, worker_out, &stop);
                        }
                        Err(e) => {
                            let _ = ready.send(Err(e));
                        }
                    }
                }
            })
            .map_err(|e| format!("starting its thread: {e}"))?;
        let suppressor_delay = match made.recv() {
            Ok(Ok(delay)) => delay,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("its thread stopped while setting it up".into()),
        };
        let rings = Rings {
            to_worker,
            from_worker,
            worker: worker.thread().clone(),
        };
        Ok(Offloaded {
            handover: Handover::new(clock, rings, suppressor_delay),
            worker: Some(worker),
            stop,
        })
    }

    /// How far behind its input the output is, in samples.
    #[cfg(test)]
    pub(crate) fn delay(&self) -> usize {
        self.handover.delay()
    }

    /// Hands `input` ([`FRAME`] samples) over and puts the result for the frame before
    /// into `output`, or a stand-in if it isn't back. For the audio thread: doesn't
    /// allocate or lock; waits (spinning) at most [`handover::BURST_WAIT`], and only in a
    /// burst.
    pub(crate) fn process(&mut self, input: &[f32], output: &mut [f32]) -> Handed {
        self.handover.process(input, output)
    }

    /// Starts afresh, as at the first frame: nothing from before goes out. The delay
    /// line is emptied here, results still to come are dropped as they arrive, and the
    /// suppressor forgets what it saw before it takes the next frame. For the audio
    /// thread: when the suppressor runs again after a pause or a gap in capture.
    pub(crate) fn restart(&mut self) {
        self.handover.restart();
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
        // Woken for each frame, and to stop.
        thread::park();
    }
}

/// Raises the calling thread to the highest priority the system gives a program without
/// privileges: time-critical in the normal class on Windows (as libwebrtc's audio
/// threads), the top of the normal policy's range on macOS. On Linux it asks for the
/// least niceness, which needs a privilege a program usually lacks: there it fails and
/// the thread stays at normal priority.
pub(super) fn raise_priority() -> Result<(), String> {
    use thread_priority::{ThreadPriority, set_current_thread_priority};
    #[cfg(windows)]
    let highest = ThreadPriority::Os(thread_priority::WinAPIThreadPriority::TimeCritical.into());
    #[cfg(not(windows))]
    let highest = ThreadPriority::Max;
    set_current_thread_priority(highest).map_err(|e| format!("raising its priority: {e:?}"))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::super::clock;
    use super::*;

    /// Negates, after computing for as long as it's told, as a model does.
    pub(super) struct Negate(pub Arc<Mutex<Duration>>);

    impl Suppressor for Negate {
        fn process(&mut self, input: &[f32], output: &mut [f32]) {
            let cost = *self.0.lock().unwrap_or_else(|p| p.into_inner());
            let start = Instant::now();
            while start.elapsed() < cost {
                std::hint::spin_loop();
            }
            for (o, i) in output.iter_mut().zip(input) {
                *o = -i;
            }
        }

        fn delay(&self) -> usize {
            0
        }
    }

    pub(super) fn frame(n: usize) -> Vec<f32> {
        (0..FRAME).map(|i| (n * FRAME + i) as f32).collect()
    }

    pub(super) fn processed(n: usize) -> Vec<f32> {
        frame(n).iter().map(|s| -s).collect()
    }

    /// Waits, as long as it takes, for the thread's next result.
    fn result_back(offloaded: &Offloaded) {
        let start = Instant::now();
        while offloaded.handover.worker().peek().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "the thread never answered"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_thread_gives_back_each_frame_processed_and_in_order() {
        let cost = Arc::new(Mutex::new(Duration::ZERO));
        let mut offloaded =
            Offloaded::start(clock::system(), move || Ok(Box::new(Negate(cost)))).unwrap();
        assert_eq!(offloaded.delay(), FRAME, "one frame behind");
        let mut out = vec![0.0; FRAME];
        assert_eq!(
            offloaded.process(&frame(0), &mut out).timely,
            Timely::OnTime
        );
        for n in 1..50 {
            result_back(&offloaded);
            let timely = offloaded.process(&frame(n), &mut out).timely;
            assert_eq!(
                (&out, timely),
                (&processed(n - 1), Timely::OnTime),
                "frame {n}"
            );
        }
    }

    #[test]
    fn a_suppressor_that_fails_to_load_says_why() {
        let started = Offloaded::start(clock::system(), || Err("no model".into()));
        assert_eq!(started.err().as_deref(), Some("no model"));
    }
}

/// Hardware checks: the real thread against the clock, which a shared CI machine (two to
/// four cores, other jobs) can't promise. Run by hand on real machines, in release:
/// `cargo test --release -p yapp-media-livekit --lib hardware -- --ignored --test-threads=1`
/// (with the processor's, `noise::tests::hardware`).
#[cfg(test)]
mod hardware {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::super::clock;
    use super::tests::{Negate, frame, processed};
    use super::*;

    /// Calls `process` every 10 ms, as the audio thread does, and at its priority.
    fn paced(offloaded: &mut Offloaded, frames: std::ops::Range<usize>) -> Vec<(Vec<f32>, Timely)> {
        // As far as it may: not on Linux, usually.
        let _ = raise_priority();
        let start = Instant::now();
        frames
            .enumerate()
            .map(|(k, n)| {
                let due = start + Duration::from_millis(10 * k as u64);
                let wait = due.saturating_duration_since(Instant::now());
                // Not for no time: on Windows that gives the thread's turn away.
                if !wait.is_zero() {
                    thread::sleep(wait);
                }
                let mut out = vec![0.0; FRAME];
                let timely = offloaded.process(&frame(n), &mut out).timely;
                (out, timely)
            })
            .collect()
    }

    fn negate(cost: Duration) -> Offloaded {
        let cost = Arc::new(Mutex::new(cost));
        Offloaded::start(clock::system(), move || Ok(Box::new(Negate(cost)))).unwrap()
    }

    fn missed(out: &[(Vec<f32>, Timely)]) -> Vec<(usize, Timely)> {
        out.iter()
            .enumerate()
            .skip(1)
            .filter(|(n, (samples, timely))| {
                *timely != Timely::OnTime || samples != &processed(n - 1)
            })
            .map(|(n, (_, timely))| (n, *timely))
            .collect()
    }

    /// Like a game or a build on every core: normal-priority threads that never wait.
    struct BusyCores {
        stop: Arc<AtomicBool>,
        threads: Vec<JoinHandle<()>>,
    }

    impl BusyCores {
        fn start() -> BusyCores {
            let stop = Arc::new(AtomicBool::new(false));
            let cores = thread::available_parallelism().map_or(4, |n| n.get());
            let threads = (0..cores * 2)
                .map(|_| {
                    let stop = stop.clone();
                    thread::spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            std::hint::spin_loop();
                        }
                    })
                })
                .collect();
            BusyCores { stop, threads }
        }
    }

    impl Drop for BusyCores {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            for thread in self.threads.drain(..) {
                let _ = thread.join();
            }
        }
    }

    #[test]
    #[ignore = "a hardware check; run by hand"]
    fn every_result_is_on_time_at_a_frame_each_10_ms() {
        let mut offloaded = negate(Duration::from_micros(500));
        let out = paced(&mut offloaded, 0..300);
        assert_eq!(missed(&out), []);
    }

    /// Linux gives a program no higher priority without a privilege: there this fails
    /// unless run with one.
    #[test]
    #[ignore = "a hardware check; run by hand"]
    fn every_result_is_on_time_with_every_core_busy() {
        let mut offloaded = negate(Duration::from_micros(500));
        let _busy = BusyCores::start();
        let out = paced(&mut offloaded, 0..300);
        assert_eq!(missed(&out), []);
    }

    #[test]
    #[ignore = "a hardware check; run by hand"]
    fn a_burst_is_waited_for() {
        let mut offloaded = negate(Duration::from_micros(500));
        let mut failed = Vec::new();
        // A burst of three frames after each 50 ms of pacing, twenty times.
        for round in 0..20 {
            let first = round * 8;
            let _ = paced(&mut offloaded, first..first + 5);
            for n in first + 5..first + 8 {
                let mut out = vec![0.0; FRAME];
                let timely = offloaded.process(&frame(n), &mut out).timely;
                if out != processed(n - 1) {
                    failed.push((n, timely));
                }
            }
        }
        assert_eq!(failed, []);
    }
}
