//! The streams that capture for a share on macOS, and what happens when macOS's picker means
//! one of them.
//!
//! macOS may tie what somebody picks to a stream that runs already, though the picker was opened
//! for a new share. It then changes what that stream shows, by itself, 2.5 s after the pick (seen
//! on macOS 27.0). Giving the stream its own filter back before that does nothing ("content
//! filter did not change"), and afterwards everyone has seen the wrong thing. So the stream is
//! replaced: another one with the same filter takes over, and nothing of the one macOS means goes
//! out from then on, however long macOS takes to stop it ([`put_back`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};

use yapp_client_core::call::CaptureEnd;

use super::{Capture, CaptureError};

/// How long another stream may take to come up. Past that the old one is over all the same,
/// well before macOS changes it.
const TAKES_OVER: Duration = Duration::from_millis(1500);

/// How often in a row one is started that macOS means before it's up.
const TRIES: u32 = 3;

/// Whether a stream was let go of: nothing it gives or says counts any more.
#[derive(Clone, Default)]
pub(super) struct LetGo(Arc<AtomicBool>);

impl LetGo {
    pub(super) fn is(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn now(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Who starts a stream tells its address before macOS hears of it, so that it's known whenever
/// macOS means it. What's returned has to be asked before anything of it goes out.
pub(super) type Known<'a> = &'a dyn Fn(usize) -> LetGo;

type Start = dyn Fn(Known) -> Result<Capture, CaptureError> + Send + Sync;

/// One picture or sound being captured.
struct Running {
    state: Mutex<State>,
    /// Starts it, from the same filter each time.
    start: Box<Start>,
    /// Hears when it's over because it couldn't go on.
    ended: Box<dyn Fn(CaptureEnd) + Send + Sync>,
}

#[derive(Default)]
struct State {
    /// The stream it's captured with.
    now: Option<Stream>,
    /// One that is being started.
    coming: Option<Coming>,
    /// Another is to take over from `now`.
    anew: bool,
    /// Nothing is captured any more, also not by one still coming.
    over: bool,
}

struct Stream {
    /// Tells it from the others while it's there.
    address: usize,
    let_go: LetGo,
    _capture: Capture,
}

impl Drop for Stream {
    /// macOS is only asked to stop it, and may be slow or refuse.
    fn drop(&mut self) {
        self.let_go.now();
    }
}

struct Coming {
    address: usize,
    let_go: LetGo,
}

/// Every one there is now.
static ALL: Mutex<Vec<Weak<Running>>> = Mutex::new(Vec::new());

/// Capture with what `start` starts, until the [`Capture`] is dropped. `ended` hears if it
/// had to end because macOS meant it and it couldn't be put back.
pub(super) fn run(
    start: impl Fn(Known) -> Result<Capture, CaptureError> + Send + Sync + 'static,
    ended: impl Fn(CaptureEnd) + Send + Sync + 'static,
) -> Result<Capture, CaptureError> {
    let running = Arc::new(Running {
        state: Mutex::default(),
        start: Box::new(start),
        ended: Box::new(ended),
    });
    {
        let mut all = locked(&ALL);
        all.retain(|one| one.strong_count() > 0);
        all.push(Arc::downgrade(&running));
    }
    running.bring()?;
    Ok(Capture::new(EndsIt(running)))
}

struct EndsIt(Arc<Running>);

impl Drop for EndsIt {
    fn drop(&mut self) {
        let old = locked(&self.0.state).end();
        drop(old);
    }
}

/// macOS is about to show something else in `stream`, which nobody asked it to: what it
/// captures goes on in another one. Doesn't wait for that.
pub(super) fn put_back(stream: usize) {
    let all: Vec<_> = locked(&ALL).iter().filter_map(Weak::upgrade).collect();
    if !all.into_iter().any(|running| running.is_meant(stream)) {
        tracing::warn!("the system's picker means a stream that isn't there any more");
    }
}

impl Running {
    /// Whether `stream` is this one's, which then goes on in another.
    fn is_meant(self: Arc<Self>, stream: usize) -> bool {
        let mut state = locked(&self.state);
        if let Some(coming) = state.coming.as_ref().filter(|one| one.address == stream) {
            tracing::info!("the system's picker means a share that is starting: once more");
            // Whoever starts it finds that, and starts another.
            coming.let_go.now();
            return true;
        }
        if state.now.as_ref().is_none_or(|now| now.address != stream) {
            return false;
        }
        tracing::info!("the system's picker means a share that runs: it's started anew as it was");
        if std::mem::replace(&mut state.anew, true) {
            return true;
        }
        drop(state);
        let this = self.clone();
        let thread = std::thread::Builder::new().name("yapp-share-anew".into());
        if let Err(e) = thread.spawn(move || this.start_anew(TAKES_OVER)) {
            self.cant_go_on(&e.to_string());
        }
        true
    }

    /// Start a stream, which takes over once it's up, unless this is over by then.
    fn bring(&self) -> Result<(), CaptureError> {
        for _ in 0..TRIES {
            let started = (self.start)(&|address| {
                let let_go = LetGo::default();
                let mut state = locked(&self.state);
                if state.over {
                    let_go.now();
                }
                state.coming = Some(Coming {
                    address,
                    let_go: let_go.clone(),
                });
                let_go
            });
            let mut state = locked(&self.state);
            let coming = state.coming.take();
            let capture = match started {
                Ok(capture) => capture,
                Err(e) => {
                    // It may come after all.
                    if let Some(coming) = coming {
                        coming.let_go.now();
                    }
                    return Err(e);
                }
            };
            // Never while it's locked: macOS is asked to stop what's dropped, and may be
            // waiting in its callback for this lock.
            let Some(Coming { address, let_go }) = coming else {
                drop(state);
                drop(capture);
                return Err(CaptureError::Failed("a stream nobody knows".into()));
            };
            let meant = let_go.is();
            let new = Stream {
                address,
                let_go,
                _capture: capture,
            };
            let gone = match (state.over, meant) {
                (true, _) | (false, true) => Some(new),
                (false, false) => {
                    state.anew = false;
                    state.now.replace(new)
                }
            };
            let goes_on = state.over || !meant;
            drop(state);
            drop(gone);
            if goes_on {
                return Ok(());
            }
        }
        let why = "the system's picker keeps taking it for another";
        Err(CaptureError::Failed(why.into()))
    }

    /// Another stream takes over within `limit`, or it's over.
    fn start_anew(self: Arc<Self>, limit: Duration) {
        let (done, comes) = mpsc::channel();
        let (this, asked) = (self.clone(), Instant::now());
        let thread = std::thread::Builder::new().name("yapp-share-start".into());
        let starts = thread.spawn(move || {
            let started = this.bring();
            let (took, ok) = (asked.elapsed(), started.is_ok());
            tracing::info!(ok, ?took, "a share's new stream answered");
            let _ = done.send(started);
        });
        if let Err(e) = starts {
            return self.cant_go_on(&e.to_string());
        }
        match comes.recv_timeout(limit) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => self.cant_go_on(&e.to_string()),
            Err(_) => self.cant_go_on("the system took too long"),
        }
    }

    /// The stream macOS means is over, and no other took its place.
    fn cant_go_on(&self, why: &str) {
        let mut state = locked(&self.state);
        // One that came up just now has taken over: then nothing ends.
        let old = state.anew.then(|| state.end()).flatten();
        drop(state);
        if old.is_some() {
            drop(old);
            tracing::warn!(why, "a share the system's picker meant couldn't go on");
            (self.ended)(CaptureEnd::Failed(why.to_owned()));
        }
    }
}

impl State {
    /// Nothing is captured any more: what was, to be dropped once this is unlocked.
    fn end(&mut self) -> Option<Stream> {
        self.over = true;
        if let Some(coming) = &self.coming {
            coming.let_go.now();
        }
        self.now.take()
    }
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// Streams that note which of them run. Their numbers are nobody else's.
    #[derive(Clone, Default)]
    struct Streams {
        run: Arc<Mutex<Vec<(usize, LetGo)>>>,
        /// Every one there ever was.
        ever: Arc<Mutex<Vec<(usize, LetGo)>>>,
    }

    struct One(usize, Streams);

    impl Drop for One {
        fn drop(&mut self) {
            let mut run = locked(&self.1.run);
            let gone = run.iter().position(|(one, _)| *one == self.0).unwrap();
            assert!(run.remove(gone).1.is(), "let go before it's asked to stop");
            drop(run);
            // macOS may name one just then, and has to get through.
            let (number, (through, gets)) = (self.0, mpsc::channel());
            std::thread::spawn(move || {
                put_back(number);
                let _ = through.send(());
            });
            let got = gets.recv_timeout(Duration::from_secs(2));
            assert!(got.is_ok(), "stopped with the lock held");
        }
    }

    impl Streams {
        /// Starts one, and does `meanwhile` with its number before the system answers.
        fn start(&self, known: Known, meanwhile: impl Fn(usize)) -> Result<Capture, CaptureError> {
            static NEXT: AtomicUsize = AtomicUsize::new(1);
            let number = NEXT.fetch_add(1, Ordering::SeqCst);
            let let_go = known(number);
            for all in [&self.run, &self.ever] {
                locked(all).push((number, let_go.clone()));
            }
            meanwhile(number);
            Ok(Capture::new(One(number, self.clone())))
        }

        fn run_now(&self) -> Vec<usize> {
            locked(&self.run)
                .iter()
                .map(|(number, _)| *number)
                .collect()
        }

        /// Those something still goes out of.
        fn heard(&self) -> Vec<usize> {
            let ever = locked(&self.ever);
            let on = ever.iter().filter(|(_, let_go)| !let_go.is());
            on.map(|(number, _)| *number).collect()
        }
    }

    fn until(is: impl Fn() -> bool) {
        let by = Instant::now() + Duration::from_secs(5);
        while !is() {
            assert!(Instant::now() < by, "it never came");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn never(why: CaptureEnd) {
        panic!("{why:?}")
    }

    #[test]
    fn one_the_picker_means_goes_on_in_another_stream_and_the_others_stay() {
        let (meant, other) = (Streams::default(), Streams::default());
        let [a, b] = [&meant, &other].map(|streams| {
            let streams = streams.clone();
            run(move |known| streams.start(known, |_| {}), never).unwrap()
        });
        let (before, stays) = (meant.run_now(), other.run_now());
        put_back(before[0]);
        until(|| meant.run_now().len() == 1 && meant.run_now() != before);
        assert_eq!(other.run_now(), stays);
        assert_eq!(meant.heard(), meant.run_now(), "nothing of the old one");

        // Meant again, under its new number.
        let again = meant.run_now();
        put_back(again[0]);
        until(|| meant.run_now().len() == 1 && meant.run_now() != again);
        drop((a, b));
        assert_eq!((meant.run_now().len(), other.run_now().len()), (0, 0));
        assert_eq!((meant.heard().len(), other.heard().len()), (0, 0));
    }

    /// Before its start has returned, the first time or as it's started anew.
    #[test]
    fn one_the_picker_means_while_it_starts_is_quiet_at_once_and_another_comes() {
        let (streams, starts) = (Streams::default(), Arc::new(AtomicUsize::new(0)));
        let (all, count) = (streams.clone(), starts.clone());
        let start = move |known: Known| {
            let nth = count.fetch_add(1, Ordering::SeqCst);
            all.start(known, |number| {
                if [0, 2].contains(&nth) {
                    put_back(number);
                    assert!(!all.heard().contains(&number), "nothing of it goes out");
                }
            })
        };
        let capture = run(start, never).unwrap();
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        let first = streams.run_now();
        assert_eq!((first.len(), streams.heard()), (1, first.clone()));

        put_back(first[0]);
        until(|| starts.load(Ordering::SeqCst) == 4 && streams.run_now().len() == 1);
        until(|| streams.heard() == streams.run_now());
        drop(capture);
        assert_eq!(streams.heard(), [0; 0]);
    }

    #[test]
    fn one_the_picker_means_every_time_doesnt_start() {
        let streams = Streams::default();
        let all = streams.clone();
        let start = run(move |known| all.start(known, put_back), never);
        assert!(start.is_err());
        assert_eq!((streams.run_now().len(), streams.heard().len()), (0, 0));
    }

    /// macOS says it twice, and only one replacement can be had.
    #[test]
    fn one_named_twice_is_replaced_once_and_stays() {
        let (streams, starts) = (Streams::default(), Arc::new(AtomicUsize::new(0)));
        let (all, count) = (streams.clone(), starts.clone());
        let start = move |known: Known| match count.fetch_add(1, Ordering::SeqCst) {
            0 => all.start(known, |_| {}),
            1 => all.start(known, |_| std::thread::sleep(Duration::from_millis(50))),
            _ => Err(CaptureError::NotPermitted),
        };
        let _capture = run(start, never).unwrap();
        let old = streams.run_now()[0];
        put_back(old);
        put_back(old);
        until(|| streams.run_now().len() == 1 && streams.run_now() != [old]);
        // Late word of the old one.
        put_back(old);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(streams.heard(), streams.run_now());
        assert_eq!(streams.run_now().len(), 1);
    }

    /// Nobody is shown what the share isn't of.
    #[test]
    fn one_that_cant_go_on_is_stopped_and_says_so() {
        for slow in [false, true] {
            let streams = Streams::default();
            let (starts, said) = (AtomicUsize::new(0), Arc::new(Mutex::new(Vec::new())));
            let (all, hears) = (streams.clone(), said.clone());
            let start = move |known: Known| match (starts.fetch_add(1, Ordering::SeqCst), slow) {
                (0, _) => all.start(known, |_| {}),
                (_, true) => all.start(known, |_| std::thread::sleep(Duration::from_millis(200))),
                (_, false) => Err(CaptureError::NotPermitted),
            };
            let running = Arc::new(Running {
                state: Mutex::default(),
                start: Box::new(start),
                ended: Box::new(move |why| locked(&hears).push(why)),
            });
            running.bring().unwrap();
            locked(&running.state).anew = true;
            running.clone().start_anew(Duration::from_millis(50));
            assert_eq!(streams.heard(), [0; 0], "slow: {slow}");
            assert_eq!(locked(&said).len(), 1);
            // One that comes after all isn't kept.
            until(|| Arc::strong_count(&running) == 1);
            assert_eq!(streams.run_now(), [0; 0], "slow: {slow}");
            assert_eq!(streams.heard(), [0; 0], "slow: {slow}");
        }
    }

    #[test]
    fn one_stopped_while_it_starts_anew_stays_stopped() {
        let streams = Streams::default();
        let (all, first) = (streams.clone(), AtomicUsize::new(0));
        let start = move |known: Known| {
            let slow = first.fetch_add(1, Ordering::SeqCst) > 0;
            all.start(known, |_| {
                if slow {
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        };
        let capture = run(start, never).unwrap();
        put_back(streams.run_now()[0]);
        until(|| locked(&streams.ever).len() == 2);
        drop(capture);
        assert_eq!(streams.heard(), [0; 0]);
        until(|| streams.run_now().is_empty());
        assert_eq!(streams.heard(), [0; 0]);
    }
}
