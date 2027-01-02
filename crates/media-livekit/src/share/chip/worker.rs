//! A thread for each open encoder. A driver that hangs holds up only that thread: whoever waits
//! for a picture gives up after [`PICTURE_TAKES`], and the processor goes on with the same one.
//!
//! All that Windows gives us for it is made, used and let go of on its thread. That also waits
//! there until the chip has finished, so the end of a share doesn't.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

/// Longer than this to open, and the processor does it. Our two chips take up to 0.6 s the first
/// time, as Windows loads what it needs for it.
pub(super) const OPENING_TAKES: Duration = Duration::from_secs(2);
/// Longer than this for one picture is a fault. They take 3 to 11 ms.
const PICTURE_TAKES: Duration = Duration::from_millis(500);
/// Longer than this to end, and it hangs: the chip itself gets 2 s to finish.
pub(super) const ENDING_TAKES: Duration = Duration::from_secs(4);

/// Threads told to end, since when, and whether they still run.
static ENDING: Mutex<Vec<(Instant, Weak<()>)>> = Mutex::new(Vec::new());

/// Whether a thread hasn't ended `within` this time. As long as one hangs in the driver, another
/// may do so too, and they'd add up.
pub(super) fn one_hangs(within: Duration) -> bool {
    let mut ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
    ending.retain(|(_, runs)| runs.strong_count() > 0);
    ending.iter().any(|(since, _)| since.elapsed() > within)
}

/// A chip's encoder as its thread uses it. Dropping it waits for the chip.
pub(super) trait Chip: Sized {
    /// In words for the log.
    type Error: std::fmt::Display;

    fn set_rate(&mut self, bps: u32) -> Result<(), Self::Error>;
    /// Encodes `nv12` into `coded`, which is empty. Returns whether it's a key frame, as it is at
    /// least when one is asked for.
    fn encode(
        &mut self,
        nv12: &[u8],
        key_frame: bool,
        coded: &mut Vec<u8>,
    ) -> Result<bool, Self::Error>;
}

/// A picture on its way to the thread, and back with what became of it.
#[derive(Default)]
pub(super) struct Picture {
    pub nv12: Vec<u8>,
    pub key_frame: bool,
    pub coded: Vec<u8>,
}

enum Ask {
    Rate(u32),
    Encode(Picture),
}

/// The encoder on its thread. It ends once this is dropped.
pub(super) struct Worker {
    asks: Sender<Ask>,
    answers: Receiver<Result<Picture, String>>,
    runs: Weak<()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut ending = ENDING.lock().unwrap_or_else(PoisonError::into_inner);
        ending.push((Instant::now(), self.runs.clone()));
    }
}

impl Worker {
    /// With what `open` opens there.
    pub(super) fn start<C: Chip>(
        open: impl FnOnce() -> Result<C, C::Error> + Send + 'static,
    ) -> Result<Worker, String> {
        let (asks, asked) = channel();
        let (answer, answers) = channel();
        let running = Arc::new(());
        let runs = Arc::downgrade(&running);
        let run = move || {
            // Let go of after the chip, as what's declared first goes last.
            let _running = running;
            let mut chip = match open() {
                Ok(chip) => chip,
                Err(why) => return drop(answer.send(Err(why.to_string()))),
            };
            // Opened: an empty answer.
            let mut alive = answer.send(Ok(Picture::default())).is_ok();
            while alive && let Ok(ask) = asked.recv() {
                let done = match ask {
                    Ask::Rate(bps) => chip.set_rate(bps).map(|()| None),
                    Ask::Encode(mut picture) => chip
                        .encode(&picture.nv12, picture.key_frame, &mut picture.coded)
                        .map(|key_frame| {
                            picture.key_frame = key_frame;
                            Some(picture)
                        }),
                };
                alive = match done {
                    Ok(None) => true,
                    Ok(Some(picture)) => answer.send(Ok(picture)).is_ok(),
                    Err(why) => {
                        let _ = answer.send(Err(why.to_string()));
                        false
                    }
                };
            }
        };
        std::thread::Builder::new()
            .name("share-chip".into())
            .spawn(run)
            .map_err(|e| e.to_string())?;
        let worker = Worker {
            asks,
            answers,
            runs,
        };
        worker.answer(OPENING_TAKES)?;
        Ok(worker)
    }

    pub(super) fn set_rate(&self, bps: u32) {
        // If it's gone, the next picture says so.
        let _ = self.asks.send(Ask::Rate(bps));
    }

    /// `picture`, encoded. After an error nothing more is to be asked of it.
    pub(super) fn encode(&self, picture: Picture) -> Result<Picture, String> {
        // If it's gone, the answer says why.
        let _ = self.asks.send(Ask::Encode(picture));
        self.answer(PICTURE_TAKES)
    }

    fn answer(&self, within: Duration) -> Result<Picture, String> {
        (self.answers.recv_timeout(within)).unwrap_or_else(|e| Err(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives back what it gets; fails at a 1, and hangs at a 2 until told.
    struct Fake {
        rate: u8,
        go_on: Receiver<()>,
        ended: Sender<()>,
    }

    impl Chip for Fake {
        type Error = &'static str;

        fn set_rate(&mut self, bps: u32) -> Result<(), Self::Error> {
            self.rate = bps as u8;
            Ok(())
        }

        fn encode(
            &mut self,
            nv12: &[u8],
            key_frame: bool,
            coded: &mut Vec<u8>,
        ) -> Result<bool, Self::Error> {
            match nv12 {
                [1] => return Err("no more"),
                [2] => drop(self.go_on.recv()),
                _ => {}
            }
            coded.extend([nv12[0], self.rate]);
            Ok(key_frame)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.ended.send(());
        }
    }

    fn picture(byte: u8) -> Picture {
        Picture {
            nv12: vec![byte],
            key_frame: true,
            ..Picture::default()
        }
    }

    /// A worker, what lets a hanging one go on, and what hears that it ended.
    fn worker() -> (Worker, Sender<()>, Receiver<()>) {
        let (go, go_on) = channel();
        let (ended, ends) = channel();
        let chip = Fake {
            rate: 0,
            go_on,
            ended,
        };
        let worker = Worker::start(move || Ok::<_, &str>(chip));
        (worker.unwrap_or_else(|e| panic!("{e}")), go, ends)
    }

    #[test]
    fn a_picture_comes_back_encoded_at_the_last_rate() {
        let (worker, _go, ends) = worker();
        worker.set_rate(7);
        let came = worker.encode(picture(5)).unwrap_or_default();
        assert_eq!((came.coded, came.key_frame), (vec![5, 7], true));
        drop(worker);
        assert!(ends.recv().is_ok(), "let go of on its thread");
    }

    #[test]
    fn one_that_fails_says_why_and_ends() {
        let (worker, _go, ends) = worker();
        assert_eq!(worker.encode(picture(1)).err().as_deref(), Some("no more"));
        assert!(ends.recv().is_ok());
        assert!(worker.encode(picture(5)).is_err(), "nothing more comes");
        let none = Worker::start(|| Err::<Fake, _>("no chip"));
        assert_eq!(none.err().as_deref(), Some("no chip"));
    }

    #[test]
    fn one_that_hangs_is_given_up_and_ends_when_it_can() {
        let (worker, go, ends) = worker();
        let from = Instant::now();
        assert!(worker.encode(picture(2)).is_err());
        assert!(from.elapsed() >= PICTURE_TAKES);
        drop(worker);
        assert!(ends.try_recv().is_err(), "still in the driver");
        assert!(one_hangs(Duration::ZERO), "so no other is opened");
        assert!(go.send(()).is_ok());
        assert!(ends.recv().is_ok());
        while one_hangs(Duration::ZERO) {
            std::thread::yield_now();
        }
    }
}
