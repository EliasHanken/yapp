//! What a room plays: one sound at a time, paused or not. It knows nothing of time or of the
//! media server; the room's task asks it for a frame when one is due.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::sound::{CHANNELS, FRAME, FRAME_TIME, Fill, Frame, Source};

/// How a sound that was played came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    /// It was played to its end.
    Played,
    /// [`Room::stop`](crate::Room::stop) ended it.
    Stopped,
    /// Another sound took its place.
    Replaced,
    /// The bot isn't in the room any more.
    Over,
}

struct Now {
    source: Box<dyn Source>,
    done: oneshot::Sender<Done>,
    frames: u32,
}

#[derive(Default)]
pub(crate) struct Player {
    now: Option<Now>,
    /// The bot paused it.
    paused: bool,
    /// The media server has the bot, and somebody listens.
    reaches: bool,
    /// The last frame that went out was the sound's.
    sounding: bool,
    /// The next frame comes in softly: the sound was cut in its middle.
    soft: bool,
    /// The end of a sound that was cut, going out softly. Without it, a cut is a click.
    fade: Option<Frame>,
}

impl Player {
    /// Play `source` from now on, instead of what plays.
    pub(crate) fn play(&mut self, source: Box<dyn Source>) -> oneshot::Receiver<Done> {
        self.end(Done::Replaced);
        let (done, when_done) = oneshot::channel();
        self.now = Some(Now {
            source,
            done,
            frames: 0,
        });
        (self.paused, self.soft) = (false, false);
        when_done
    }

    pub(crate) fn end(&mut self, why: Done) {
        self.cut();
        self.over(why);
    }

    fn over(&mut self, why: Done) {
        if let Some(now) = self.now.take() {
            // Whoever played it may not wait for this.
            let _ = now.done.send(why);
        }
    }

    pub(crate) fn pause(&mut self) {
        self.cut();
        self.paused = true;
    }

    pub(crate) fn resume(&mut self) {
        self.paused = false;
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused
    }

    /// Whether it has a sound, paused or not.
    pub(crate) fn is_busy(&self) -> bool {
        self.now.is_some()
    }

    /// Whether what's played reaches anybody. While it doesn't, a sound waits, unless it's live.
    pub(crate) fn reaches(&mut self, reaches: bool) {
        self.soft |= self.sounding && !reaches;
        self.sounding &= reaches;
        self.reaches = reaches;
    }

    /// How much was played of what plays now.
    pub(crate) fn position(&self) -> Duration {
        self.now
            .as_ref()
            .map_or(Duration::ZERO, |now| FRAME_TIME * now.frames)
    }

    /// Whether there's anything to ask it for.
    pub(crate) fn is_going(&self) -> bool {
        self.fade.is_some()
            || (self.now.as_ref()).is_some_and(|now| self.is_heard() || now.source.is_live())
    }

    fn is_heard(&self) -> bool {
        self.reaches && !self.paused
    }

    /// The next 10 ms to send; `None` if there's nothing to send now.
    pub(crate) fn next(&mut self) -> Option<Frame> {
        if let Some(fade) = self.fade.take() {
            return Some(fade);
        }
        if !self.is_going() {
            return None;
        }
        let heard = self.is_heard();
        let (fill, mut frame) = self.take();
        match fill {
            Fill::End => {
                self.sounding = false;
                self.over(Done::Played);
                return None;
            }
            Fill::Late => (self.soft, self.sounding) = (true, false),
            Fill::Full => {
                if heard && std::mem::take(&mut self.soft) {
                    ramp(&mut frame, |along| along);
                }
                self.sounding = heard;
            }
        }
        heard.then_some(frame)
    }

    /// Take 10 ms from the source. One that panics is over: it may read files from anywhere, and
    /// the bot goes on.
    fn take(&mut self) -> (Fill, Frame) {
        let silence = [0; FRAME];
        let Some(now) = &mut self.now else {
            return (Fill::End, silence);
        };
        let mut frame = silence;
        let fill = catch_unwind(AssertUnwindSafe(|| now.source.fill(&mut frame)));
        match fill {
            Ok(Fill::Full) => {
                now.frames = now.frames.saturating_add(1);
                (Fill::Full, frame)
            }
            Ok(other) => (other, silence),
            Err(_) => {
                tracing::error!("a sound's source panicked: it's over");
                (Fill::End, silence)
            }
        }
    }

    /// The sound stops here: its next 10 ms go out softly.
    fn cut(&mut self) {
        if !std::mem::take(&mut self.sounding) {
            return;
        }
        self.soft = true;
        match self.take() {
            (Fill::Full, mut last) => {
                ramp(&mut last, |along| 1.0 - along);
                self.fade = Some(last);
            }
            (Fill::Late, _) => {}
            // It was just over by itself, and isn't asked again.
            (Fill::End, _) => self.over(Done::Played),
        }
    }
}

/// Make each moment of `frame` as loud as `gain` says for how far along it is, from 0 to 1.
fn ramp(frame: &mut Frame, gain: impl Fn(f32) -> f32) {
    for (i, both) in frame.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
        let gain = gain(i as f32 / (FRAME / CHANNELS) as f32);
        for sample in both {
            *sample = (f32::from(*sample) * gain) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::Samples;

    /// Counts what's asked of it: frame n is full of n.
    struct Counts {
        next: i16,
        live: bool,
    }

    impl Source for Counts {
        fn fill(&mut self, frame: &mut Frame) -> Fill {
            self.next += 1000;
            frame.fill(self.next);
            Fill::Full
        }
        fn is_live(&self) -> bool {
            self.live
        }
    }

    fn playing(live: bool) -> (Player, oneshot::Receiver<Done>) {
        let mut player = Player::default();
        player.reaches(true);
        let done = player.play(Box::new(Counts { next: 0, live }));
        (player, done)
    }

    fn is_softer(frame: &Frame, than: i16) -> bool {
        frame.iter().all(|s| *s <= than) && frame.iter().any(|s| *s < than / 10)
    }

    #[test]
    fn a_pause_ends_softly_and_the_sound_goes_on_where_it_was() {
        let (mut player, _done) = playing(false);
        assert_eq!(player.next(), Some([1000; FRAME]));
        player.pause();
        let fade = player.next().unwrap();
        assert!(is_softer(&fade, 2000) && fade[0] == 2000 && fade[FRAME - 1] < 10);
        assert!(!player.is_going() && player.next().is_none());
        assert_eq!(player.position(), 2 * FRAME_TIME);
        player.resume();
        let back = player.next().unwrap();
        assert!(
            is_softer(&back, 3000) && back[0] == 0,
            "softly, and nothing is missing"
        );
        assert_eq!(player.next(), Some([4000; FRAME]));
    }

    #[test]
    fn a_sound_waits_while_it_reaches_nobody() {
        let (mut player, _done) = playing(false);
        player.next();
        player.reaches(false);
        assert!(!player.is_going() && player.next().is_none());
        player.reaches(true);
        assert!(is_softer(&player.next().unwrap(), 2000));
        assert_eq!(player.next(), Some([3000; FRAME]));
    }

    #[test]
    fn a_live_sound_goes_on_unheard() {
        let (mut player, _done) = playing(true);
        player.next();
        player.reaches(false);
        assert!(player.is_going());
        assert!(player.next().is_none() && player.next().is_none());
        player.reaches(true);
        assert!(is_softer(&player.next().unwrap(), 4000));
        assert_eq!(player.next(), Some([5000; FRAME]));
    }

    #[test]
    fn whoever_plays_learns_how_it_ended() {
        let (mut player, mut first) = playing(false);
        player.next();
        let mut second = player.play(Box::new(Samples::stereo(vec![5; FRAME])));
        assert_eq!(first.try_recv(), Ok(Done::Replaced));
        assert!(
            is_softer(&player.next().unwrap(), 2000),
            "the first goes softly"
        );
        assert_eq!(player.next(), Some([5; FRAME]), "the second as it is");
        assert_eq!(player.next(), None);
        assert_eq!(second.try_recv(), Ok(Done::Played));
        let mut third = player.play(Box::new(Samples::stereo(vec![5; FRAME])));
        player.end(Done::Stopped);
        assert_eq!(third.try_recv(), Ok(Done::Stopped));
        assert!(!player.is_going(), "it never sounded, so nothing fades");
    }

    #[test]
    fn a_pause_right_at_the_end_is_the_end() {
        let mut player = Player::default();
        player.reaches(true);
        let mut done = player.play(Box::new(Samples::stereo(vec![5; FRAME])));
        player.next();
        player.pause();
        assert_eq!(done.try_recv(), Ok(Done::Played));
        assert!(!player.is_going());
    }

    #[test]
    fn a_new_sound_plays_though_the_last_was_paused() {
        let (mut player, _done) = playing(false);
        player.pause();
        let _done = player.play(Box::new(Samples::stereo(vec![5; FRAME])));
        assert_eq!(player.next(), Some([5; FRAME]));
    }

    #[test]
    fn a_source_that_isnt_ready_gives_silence_and_one_that_panics_is_over() {
        struct Breaks(u8);
        impl Source for Breaks {
            fn fill(&mut self, frame: &mut Frame) -> Fill {
                self.0 += 1;
                frame.fill(100);
                match self.0 {
                    1 => Fill::Late,
                    _ => panic!("a broken file"),
                }
            }
        }
        let mut player = Player::default();
        player.reaches(true);
        let mut done = player.play(Box::new(Breaks(0)));
        assert_eq!(player.next(), Some([0; FRAME]));
        assert_eq!(player.position(), Duration::ZERO);
        assert_eq!(player.next(), None);
        assert_eq!(done.try_recv(), Ok(Done::Played));
    }
}
