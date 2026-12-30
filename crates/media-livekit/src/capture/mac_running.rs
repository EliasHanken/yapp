//! The streams that capture for a share on macOS, and what happens when macOS's picker means
//! one of them.
//!
//! macOS may tie what somebody picks to a stream that runs already, though the picker was opened
//! for a new share. It then changes what that stream shows, by itself, 2.5 s after the pick (seen
//! on macOS 27.0). Giving the stream its own filter back before that does nothing ("content
//! filter did not change"), and afterwards everyone has seen the wrong thing. So the stream is
//! replaced: another one with the same filter takes over, and the one macOS means is stopped
//! before it changes ([`put_back`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};

use yapp_client_core::call::CaptureEnd;

use super::{Capture, CaptureError};

/// How long another stream may take to come up. Past that the old one is stopped all the same,
/// well before macOS changes it.
const TAKES_OVER: Duration = Duration::from_millis(1500);

/// A stream that runs, by its address, which tells one from the others while it does.
pub(super) type Stream = (usize, Capture);

type Start = dyn Fn() -> Result<Stream, CaptureError> + Send + Sync;

/// One picture or sound being captured.
struct Running {
    /// `None` once it's over.
    stream: Mutex<Option<Stream>>,
    /// Starts it, from the same filter each time.
    start: Box<Start>,
    /// Hears when it's over because it couldn't go on.
    ended: Box<dyn Fn(CaptureEnd) + Send + Sync>,
}

/// Every one there is now.
static ALL: Mutex<Vec<Weak<Running>>> = Mutex::new(Vec::new());

/// Capture with what `start` starts, until the [`Capture`] is dropped. `ended` hears if it
/// had to end because macOS meant it and it couldn't be put back.
pub(super) fn run(
    start: impl Fn() -> Result<Stream, CaptureError> + Send + Sync + 'static,
    ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
) -> Result<Capture, CaptureError> {
    let running = Arc::new(Running {
        stream: Mutex::new(Some(start()?)),
        start: Box::new(start),
        ended: Box::new(ended),
    });
    let mut all = locked(&ALL);
    all.retain(|one| one.strong_count() > 0);
    all.push(Arc::downgrade(&running));
    Ok(Capture::new(EndsIt(running)))
}

struct EndsIt(Arc<Running>);

impl Drop for EndsIt {
    fn drop(&mut self) {
        locked(&self.0.stream).take();
    }
}

/// macOS is about to show something else in `stream`, which nobody asked it to: what it
/// captures goes on in another one. Doesn't wait for that.
pub(super) fn put_back(stream: usize) {
    let is_it = |one: &Arc<Running>| {
        let now = locked(&one.stream);
        now.as_ref().is_some_and(|(address, _)| *address == stream)
    };
    let meant = locked(&ALL).iter().filter_map(Weak::upgrade).find(is_it);
    let Some(running) = meant else {
        tracing::warn!("the system's picker means a stream that isn't there any more");
        return;
    };
    tracing::info!("the system's picker means a share that runs: it's started anew as it was");
    std::thread::spawn(move || running.start_anew(TAKES_OVER));
}

impl Running {
    /// Another stream takes over within `limit`, or it's over.
    fn start_anew(self: Arc<Self>, limit: Duration) {
        let (done, comes) = mpsc::channel();
        let (this, asked) = (self.clone(), Instant::now());
        std::thread::spawn(move || {
            let started = (this.start)();
            let (took, ok) = (asked.elapsed(), started.is_ok());
            tracing::info!(ok, ?took, "a share's new stream answered");
            let mut now = locked(&this.stream);
            let result = match started {
                Ok(new) => {
                    // Ended meanwhile, it isn't started again.
                    let old = now.is_some().then(|| now.replace(new));
                    drop(now);
                    drop(old);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = done.send(result);
        });
        let why = match comes.recv_timeout(limit) {
            Ok(Ok(())) => return,
            Ok(Err(why)) => why,
            Err(_) => "the system took too long".to_owned(),
        };
        if locked(&self.stream).take().is_some() {
            tracing::warn!(why, "a share the system's picker meant couldn't go on");
            (self.ended)(CaptureEnd::Failed(why));
        }
    }
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Streams that note which of them run. Their numbers are nobody else's.
    #[derive(Clone, Default)]
    struct Streams(Arc<Mutex<Vec<usize>>>);

    struct One(usize, Streams);

    impl Drop for One {
        fn drop(&mut self) {
            locked(&self.1.0).retain(|one| *one != self.0);
        }
    }

    impl Streams {
        fn start(&self) -> Result<Stream, CaptureError> {
            static NEXT: AtomicUsize = AtomicUsize::new(1);
            let number = NEXT.fetch_add(1, Ordering::SeqCst);
            locked(&self.0).push(number);
            Ok((number, Capture::new(One(number, self.clone()))))
        }

        fn run_now(&self) -> Vec<usize> {
            locked(&self.0).clone()
        }
    }

    fn until(is: impl Fn() -> bool) {
        let by = Instant::now() + Duration::from_secs(5);
        while !is() {
            assert!(Instant::now() < by, "it never came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn one_the_picker_means_goes_on_in_another_stream_and_the_others_stay() {
        let (meant, other) = (Streams::default(), Streams::default());
        let [a, b] = [&meant, &other].map(|streams| {
            let streams = streams.clone();
            run(move || streams.start(), |why| panic!("{why:?}")).unwrap()
        });
        let (before, stays) = (meant.run_now(), other.run_now());
        put_back(before[0]);
        until(|| meant.run_now().len() == 1 && meant.run_now() != before);
        assert_eq!(other.run_now(), stays);

        // Meant again, under its new number.
        let again = meant.run_now();
        put_back(again[0]);
        until(|| meant.run_now().len() == 1 && meant.run_now() != again);
        drop((a, b));
        assert_eq!((meant.run_now().len(), other.run_now().len()), (0, 0));
    }

    /// Nobody is shown what the share isn't of.
    #[test]
    fn one_that_cant_go_on_is_stopped_and_says_so() {
        for slow in [false, true] {
            let streams = Streams::default();
            let (starts, said) = (AtomicUsize::new(0), Arc::new(Mutex::new(Vec::new())));
            let (all, hears) = (streams.clone(), said.clone());
            let start = move || match (starts.fetch_add(1, Ordering::SeqCst), slow) {
                (0, _) => all.start(),
                (_, true) => {
                    std::thread::sleep(Duration::from_millis(200));
                    all.start()
                }
                (_, false) => Err(CaptureError::NotPermitted),
            };
            let running = Arc::new(Running {
                stream: Mutex::new(Some(start().unwrap())),
                start: Box::new(start),
                ended: Box::new(move |why| locked(&hears).push(why)),
            });
            running.clone().start_anew(Duration::from_millis(50));
            assert_eq!(streams.run_now(), [0; 0], "slow: {slow}");
            assert_eq!(locked(&said).len(), 1);
            // One that comes after all isn't kept.
            until(|| Arc::strong_count(&running) == 1);
            assert_eq!(streams.run_now(), [0; 0], "slow: {slow}");
        }
    }

    #[test]
    fn one_stopped_while_it_starts_anew_stays_stopped() {
        let streams = Streams::default();
        let (all, first) = (streams.clone(), AtomicUsize::new(0));
        let start = move || {
            if first.fetch_add(1, Ordering::SeqCst) > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            all.start()
        };
        let capture = run(start, |why| panic!("{why:?}")).unwrap();
        put_back(streams.run_now()[0]);
        drop(capture);
        assert_eq!(streams.run_now(), [0; 0]);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(streams.run_now(), [0; 0]);
    }
}
