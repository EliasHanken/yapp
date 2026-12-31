//! Where a bot's sound comes from: a [`Source`] is asked for 10 ms at a time. [`Samples`] is a
//! sound that's in memory already; [`pipe`] is for one that's made or read meanwhile.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc, watch};

/// Samples a second, for each ear.
pub const RATE: u32 = 48_000;
/// Left and right.
pub const CHANNELS: usize = 2;
/// How long a [`Frame`] is.
pub const FRAME_TIME: Duration = Duration::from_millis(10);
/// How many samples a [`Frame`] has.
pub const FRAME: usize = RATE as usize / 100 * CHANNELS;

/// 10 ms of sound: 48 kHz, stereo, a sample for the left and one for the right in turn.
pub type Frame = [i16; FRAME];

/// What a [`Source`] did with a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// The next 10 ms are in it. What wasn't written is silence.
    Full,
    /// The next samples aren't here yet. 10 ms of silence are played instead, and it's asked
    /// again.
    Late,
    /// The sound is over. It isn't asked again.
    End,
}

/// A sound, asked for 10 ms at a time while it plays.
///
/// It's asked every 10 ms, on a task of the bot's, so it answers at once: no waiting, no slow
/// work. What needs those writes into a [`pipe`] from a thread of its own.
pub trait Source: Send + 'static {
    /// Write the next 10 ms into `frame`, which is silent before.
    fn fill(&mut self, frame: &mut Frame) -> Fill;

    /// Whether the sound goes on when nobody hears it, as a radio station does. Then it's asked
    /// for all the same while paused or while nobody listens, and what it gives is thrown away.
    /// Any other sound waits, and goes on where it was.
    fn is_live(&self) -> bool {
        false
    }
}

impl Source for Box<dyn Source> {
    fn fill(&mut self, frame: &mut Frame) -> Fill {
        (**self).fill(frame)
    }

    fn is_live(&self) -> bool {
        (**self).is_live()
    }
}

/// A sound that's in memory already: for short ones, played often. Clones share the samples.
#[derive(Clone)]
pub struct Samples {
    all: Arc<[i16]>,
    at: usize,
}

impl Samples {
    /// From 48 kHz stereo samples, a left and a right one in turn.
    pub fn stereo(samples: impl Into<Arc<[i16]>>) -> Samples {
        let all = samples.into();
        Samples { all, at: 0 }
    }

    /// From 48 kHz samples of one channel, which both ears hear.
    pub fn mono(samples: &[i16]) -> Samples {
        Samples::stereo(samples.iter().flat_map(|&s| [s, s]).collect::<Vec<_>>())
    }

    /// How long it is.
    pub fn duration(&self) -> Duration {
        let each = (self.all.len() / CHANNELS) as u64;
        Duration::from_micros(each * 1_000_000 / u64::from(RATE))
    }
}

impl std::fmt::Debug for Samples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (f.debug_struct("Samples")
            .field("duration", &self.duration()))
        .finish()
    }
}

impl Source for Samples {
    fn fill(&mut self, frame: &mut Frame) -> Fill {
        let left = &self.all[self.at..];
        if left.is_empty() {
            return Fill::End;
        }
        let some = left.len().min(FRAME);
        frame[..some].copy_from_slice(&left[..some]);
        self.at += some;
        Fill::Full
    }
}

/// A sound that's written while it plays, holding up to `room` of it (at least 40 ms). Whoever
/// writes waits while it's full, so a file is read no faster than it's heard.
///
/// It starts once it's half full, or written to the end, and does so again if it ran empty:
/// one gap is better than many small ones. Dropping the [`PipeWriter`] ends the sound, after
/// what's in it.
///
/// ```no_run
/// # fn read_more() -> Option<Vec<i16>> { None }
/// # fn play(room: &yapp_bot_voice::Room) {
/// let (mut to, sound) = yapp_bot_voice::pipe(std::time::Duration::from_secs(1));
/// std::thread::spawn(move || {
///     while let Some(samples) = read_more() {
///         if to.blocking_write(&samples).is_err() {
///             break; // It plays something else now.
///         }
///     }
/// });
/// room.play(sound);
/// # }
/// ```
pub fn pipe(room: Duration) -> (PipeWriter, PipeSource) {
    let frames = (room.as_millis() / FRAME_TIME.as_millis()).clamp(4, 60_000) as usize;
    let (to, from) = mpsc::channel(frames);
    let rest = Arc::new(Mutex::new(None));
    let (played, unplayed) = watch::channel(());
    let writer = PipeWriter {
        unplayed,
        begun: [0; FRAME],
        has: 0,
        to,
        rest: Arc::clone(&rest),
    };
    let source = PipeSource {
        _played: played,
        from,
        rest,
        start_at: frames / 2,
        going: false,
        live: false,
    };
    (writer, source)
}

/// Nobody takes the samples any more: the sound was stopped, another one plays, or the bot left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this sound isn't played any more")]
pub struct NotPlayed;

/// Where a [`pipe`]'s samples go in: 48 kHz stereo, a left and a right one in turn, any number
/// at a time.
pub struct PipeWriter {
    /// Closes with the source.
    unplayed: watch::Receiver<()>,
    /// A frame that isn't full yet, and how much of it is.
    begun: Frame,
    has: usize,
    to: mpsc::Sender<Frame>,
    /// Where the last frame goes at the end, full or not: there may be no room in the pipe then.
    rest: Arc<Mutex<Option<Frame>>>,
}

impl PipeWriter {
    /// Write `samples`, waiting while the pipe is full. If this is given up halfway, some of
    /// them are written.
    pub async fn write(&mut self, mut samples: &[i16]) -> Result<(), NotPlayed> {
        while let Some(frame) = self.begin(&mut samples) {
            self.to.send(frame).await.map_err(|_| NotPlayed)?;
            self.has = 0;
        }
        self.still_played()
    }

    /// As [`Self::write`], for a thread that isn't one of tokio's: there it panics.
    pub fn blocking_write(&mut self, mut samples: &[i16]) -> Result<(), NotPlayed> {
        while let Some(frame) = self.begin(&mut samples) {
            self.to.blocking_send(frame).map_err(|_| NotPlayed)?;
            self.has = 0;
        }
        self.still_played()
    }

    /// Waits until nobody takes the samples any more, also while the writer is elsewhere and has
    /// nothing to write: for a sound whose beginning may never come.
    pub fn unplayed(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        let mut unplayed = self.unplayed.clone();
        async move { while unplayed.changed().await.is_ok() {} }
    }

    /// Take from `samples` what fits; the frame, once it's full.
    fn begin(&mut self, samples: &mut &[i16]) -> Option<Frame> {
        let some = samples.len().min(FRAME - self.has);
        let (now, later) = samples.split_at(some);
        self.begun[self.has..self.has + some].copy_from_slice(now);
        self.has += some;
        *samples = later;
        (self.has == FRAME).then_some(self.begun)
    }

    fn still_played(&self) -> Result<(), NotPlayed> {
        match self.to.is_closed() {
            true => Err(NotPlayed),
            false => Ok(()),
        }
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        if self.has > 0 {
            self.begun[self.has..].fill(0);
            let mut rest = self.rest.lock().unwrap_or_else(PoisonError::into_inner);
            *rest = Some(self.begun);
        }
    }
}

impl std::fmt::Debug for PipeWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipeWriter").finish_non_exhaustive()
    }
}

/// Where a [`pipe`]'s samples come out: give it to [`Room::play`](crate::Room::play).
pub struct PipeSource {
    _played: watch::Sender<()>,
    from: mpsc::Receiver<Frame>,
    rest: Arc<Mutex<Option<Frame>>>,
    start_at: usize,
    going: bool,
    live: bool,
}

impl PipeSource {
    /// It's live: it goes on while nobody hears it ([`Source::is_live`]).
    pub fn live(mut self) -> PipeSource {
        self.live = true;
        self
    }
}

impl Source for PipeSource {
    fn fill(&mut self, frame: &mut Frame) -> Fill {
        if !self.going && self.from.len() < self.start_at && !self.from.is_closed() {
            return Fill::Late;
        }
        self.going = true;
        match self.from.try_recv() {
            Ok(next) => {
                *frame = next;
                Fill::Full
            }
            Err(TryRecvError::Empty) => {
                self.going = false;
                Fill::Late
            }
            Err(TryRecvError::Disconnected) => {
                let mut rest = self.rest.lock().unwrap_or_else(PoisonError::into_inner);
                match rest.take() {
                    Some(last) => {
                        *frame = last;
                        Fill::Full
                    }
                    None => Fill::End,
                }
            }
        }
    }

    fn is_live(&self) -> bool {
        self.live
    }
}

impl std::fmt::Debug for PipeSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipeSource").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt as _;

    fn next(source: &mut impl Source) -> (Fill, Frame) {
        let mut frame = [0; FRAME];
        (source.fill(&mut frame), frame)
    }

    #[test]
    fn samples_in_memory_play_to_their_end_with_silence_after_the_last() {
        let mut sound = Samples::stereo(vec![7; FRAME + 4]);
        assert_eq!(next(&mut sound), (Fill::Full, [7; FRAME]));
        let (fill, last) = next(&mut sound);
        assert_eq!((fill, &last[..6]), (Fill::Full, &[7, 7, 7, 7, 0, 0][..]));
        assert_eq!(next(&mut sound).0, Fill::End);
        assert_eq!(Samples::stereo(Vec::new()).duration(), Duration::ZERO);
        assert_eq!(next(&mut Samples::stereo(Vec::new())).0, Fill::End);
    }

    #[test]
    fn one_channel_is_heard_by_both_ears() {
        let sound = Samples::mono(&[1, 2, 3]);
        assert_eq!(&sound.all[..], [1, 1, 2, 2, 3, 3]);
        assert_eq!(Samples::mono(&[0; 480]).duration(), FRAME_TIME);
    }

    #[test]
    fn a_full_pipe_holds_the_writer_until_a_frame_is_taken() {
        let (mut to, mut from) = pipe(Duration::from_millis(40));
        let five: Vec<i16> = (1..=5).flat_map(|n| [n; FRAME]).collect();
        let mut writing = Box::pin(to.write(&five));
        assert!(writing.as_mut().now_or_never().is_none(), "it's full");
        assert_eq!(next(&mut from), (Fill::Full, [1; FRAME]));
        let done = writing.as_mut().now_or_never();
        assert_eq!(done, Some(Ok(())), "there's room again");
        drop(writing);
        for n in 2..=5 {
            assert_eq!(next(&mut from), (Fill::Full, [n; FRAME]));
        }
    }

    #[test]
    fn an_empty_pipe_is_late_and_fills_up_halfway_before_it_goes_on() {
        let (mut to, mut from) = pipe(Duration::from_millis(80));
        let mut write = |n: i16| to.write(&[n; FRAME]).now_or_never().unwrap().unwrap();
        assert_eq!(next(&mut from).0, Fill::Late);
        (1..=3).for_each(&mut write);
        assert_eq!(next(&mut from).0, Fill::Late, "not half full");
        write(4);
        for n in 1..=4 {
            assert_eq!(next(&mut from), (Fill::Full, [n; FRAME]));
        }
        assert_eq!(next(&mut from).0, Fill::Late, "it ran empty");
        write(5);
        assert_eq!(next(&mut from).0, Fill::Late, "again not half full");
        (6..=8).for_each(&mut write);
        assert_eq!(next(&mut from), (Fill::Full, [5; FRAME]));
    }

    #[test]
    fn what_was_written_is_heard_to_the_last_sample() {
        let (mut to, mut from) = pipe(Duration::from_millis(40));
        // As decoders give it: never a whole frame at a time.
        let all = vec![9; FRAME * 4 + 10];
        for some in all.chunks(77) {
            to.write(some).now_or_never().unwrap().unwrap();
        }
        // The pipe is full, and ten samples wait outside.
        drop(to);
        for _ in 0..4 {
            assert_eq!(next(&mut from), (Fill::Full, [9; FRAME]));
        }
        let (fill, last) = next(&mut from);
        assert_eq!(fill, Fill::Full);
        assert_eq!(last.iter().filter(|&&s| s == 9).count(), 10);
        assert_eq!(next(&mut from).0, Fill::End);
    }

    #[test]
    fn a_writer_learns_that_nobody_takes_it_any_more() {
        let (mut to, from) = pipe(Duration::from_millis(40));
        drop(from);
        assert_eq!(to.write(&[1]).now_or_never(), Some(Err(NotPlayed)));
        assert_eq!(to.blocking_write(&[1; FRAME]), Err(NotPlayed));
    }

    #[test]
    fn a_writer_with_nothing_to_write_learns_that_nobody_plays_it() {
        let (writer, source) = pipe(Duration::from_secs(1));
        let mut unplayed = Box::pin(writer.unplayed());
        assert_eq!(unplayed.as_mut().now_or_never(), None);
        drop(source);
        assert_eq!(unplayed.now_or_never(), Some(()));
    }
}
