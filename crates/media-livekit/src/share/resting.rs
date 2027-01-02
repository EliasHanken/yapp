//! Your share while nothing in it changes: its last picture is sent again and again, as often as
//! if it moved.
//!
//! macOS hands over no picture of a screen that stands still. The encoder then reckons with the few
//! that come, a writing mark's that blinks or none, and makes each as big as that allows. Once text
//! was scrolled, those were far too big for the line: who watched saw it more than a second late, or
//! only a few of the pictures (#1064). Telling the encoder a higher rate didn't help, nor did fewer
//! pictures: at 10 a second it was still that late. One that's the same as the last costs next to
//! nothing to send.
//!
//! It's also what shows a still screen to someone who only starts watching: they saw nothing until
//! something in it changed.
//!
//! Nothing is sent again while nobody watches, nor once the share is over: the last picture is
//! [`Turns`]'s, and goes with it. Nor of a window that was put away, which is for the capture to
//! say ([`FrameOut::may_rest`](crate::capture::FrameOut::may_rest)). Only the Mac's does.

use std::time::Duration;

use tokio::task::JoinHandle;

use crate::capture::{STANDS_AFTER, Turns};

/// Sends the last picture again while held.
pub(super) struct Resting(JoinHandle<()>);

impl Resting {
    /// Of the capture shown, as `turns` says, `fps` times a second while `watched`.
    pub(super) fn new(
        turns: Turns,
        fps: impl Fn() -> u32 + Send + 'static,
        watched: impl Fn() -> bool + Send + 'static,
    ) -> Self {
        Resting(tokio::spawn(send_again(turns, fps, watched)))
    }
}

impl Drop for Resting {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn send_again(turns: Turns, fps: impl Fn() -> u32, watched: impl Fn() -> bool) {
    loop {
        // Not asked before each: that takes a while.
        if !watched() {
            tokio::time::sleep(STANDS_AFTER).await;
            continue;
        }
        let every = Duration::from_secs(1) / fps().max(1);
        for _ in 0..10 {
            tokio::time::sleep(turns.again(every)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use yapp_client_core::call::CaptureEnd;

    use super::*;
    use crate::capture::Turn;

    const FPS: u32 = 50;

    /// A picture, and how often it was sent again.
    #[derive(Default)]
    struct Picture(Arc<AtomicU32>);

    impl Picture {
        fn of(turn: &Turn) -> Picture {
            Self::sent(turn, true)
        }

        /// `went`: libwebrtc took it.
        fn sent(turn: &Turn, went: bool) -> Picture {
            let picture = Picture::default();
            let again = picture.0.clone();
            turn.picture(|| {
                let again = move || {
                    again.fetch_add(1, Ordering::SeqCst);
                };
                (went, Some(Box::new(again)))
            });
            picture
        }

        /// Sent again so often since asked last.
        fn again(&self) -> u32 {
            self.0.swap(0, Ordering::SeqCst)
        }

        fn is_let_go(&self) -> bool {
            Arc::strong_count(&self.0) == 1
        }
    }

    /// A share that is up, its first capture, and whether someone watches.
    fn up() -> (Turns, Turn, Arc<AtomicBool>, Resting) {
        let turns = Turns::default();
        let turn = turns.first(|| true);
        turns.is_up();
        let watched = Arc::new(AtomicBool::new(true));
        let asked = watched.clone();
        let resting = Resting::new(turns.clone(), || FPS, move || asked.load(Ordering::SeqCst));
        (turns, turn, watched, resting)
    }

    /// As often as it's sent again within a second of standing.
    const OFTEN: std::ops::RangeInclusive<u32> = 40..=50;

    async fn a_second() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_picture_that_stands_is_sent_again() {
        let (_turns, turn, _watched, resting) = up();
        // A film's, a little late at times.
        for late in [0, 20, 0, 40, 10, 0, 45] {
            let moving = Picture::of(&turn);
            tokio::time::sleep(Duration::from_millis(42 + late)).await;
            assert_eq!(moving.again(), 0);
        }
        let stands = Picture::of(&turn);
        a_second().await;
        assert!(OFTEN.contains(&stands.again()));
        drop(resting);
        a_second().await;
        assert_eq!(stands.again(), 0);
    }

    /// A letter typed just after a picture was sent again, and then nothing more.
    #[tokio::test(start_paused = true)]
    async fn a_new_picture_that_was_dropped_is_sent_again_at_once() {
        let (_turns, turn, _watched, _resting) = up();
        Picture::of(&turn);
        a_second().await;
        let letter = Picture::sent(&turn, false);
        tokio::time::sleep(Duration::from_millis(45)).await;
        assert!(letter.again() > 0);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_sent_again_while_nobody_watches_and_who_comes_sees_it_soon() {
        let (_turns, turn, watched, _resting) = up();
        watched.store(false, Ordering::SeqCst);
        let stands = Picture::of(&turn);
        a_second().await;
        assert_eq!(stands.again(), 0);
        watched.store(true, Ordering::SeqCst);
        tokio::time::sleep(STANDS_AFTER + Duration::from_millis(10)).await;
        assert!(stands.again() > 0);
        watched.store(false, Ordering::SeqCst);
        a_second().await;
        stands.again();
        a_second().await;
        assert_eq!(stands.again(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_share_that_is_over_sends_nothing_again_and_keeps_no_picture() {
        let (turns, turn, _watched, _resting) = up();
        let last = Picture::of(&turn);
        turns.end();
        assert!(last.is_let_go());
        let late = Picture::of(&turn);
        assert!(late.is_let_go());
        a_second().await;
        assert_eq!((last.again(), late.again()), (0, 0));

        let (_turns, turn, _watched, _resting) = up();
        let last = Picture::of(&turn);
        turn.ended(CaptureEnd::SourceClosed, |_| {});
        assert!(last.is_let_go(), "the window closed");
        a_second().await;
        assert_eq!(last.again(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn one_that_was_let_go_is_not_sent_again_and_the_next_one_is() {
        let (turns, turn, _watched, _resting) = up();
        let away = Picture::of(&turn);
        a_second().await;
        assert!(away.again() > 0);
        turn.let_go();
        assert!(away.is_let_go());
        a_second().await;
        assert_eq!(away.again(), 0);
        let back = Picture::of(&turn);
        a_second().await;
        assert!(OFTEN.contains(&back.again()));
        // What was put away isn't what's shown by now.
        let new = turns.next(|| true);
        let shown = Picture::of(&new);
        turn.let_go();
        a_second().await;
        assert!(OFTEN.contains(&shown.again()));
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_switch_only_the_new_ones_picture_is_sent_again() {
        let (turns, old, _watched, _resting) = up();
        let before = Picture::of(&old);
        let new = turns.next(|| true);
        a_second().await;
        assert!(before.again() > 0, "until the new one has a picture");
        let after = Picture::of(&new);
        assert!(before.is_let_go());
        a_second().await;
        assert_eq!(before.again(), 0);
        assert!(OFTEN.contains(&after.again()));
    }
}
