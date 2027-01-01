//! Who sends on one share's track, while what it shows is switched. For a moment two captures
//! run: the one shown, and the one to come. The first picture of the one to come takes over,
//! and from then on nothing of the one before gets through, however late it is. Until then
//! nothing of the one to come is sent or said.
//!
//! Whether the one to come takes over is decided once, under one lock: it's given up
//! ([`Turn::give_up`]) or its first picture goes out, and never both. Else someone would be told
//! that nothing changed while everyone sees the new one.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;
use yapp_client_core::call::CaptureEnd;

/// The captures of one track, one after the other. Cheap to clone.
#[derive(Clone, Default)]
pub(crate) struct Turns(Arc<All>);

#[derive(Default)]
struct All {
    now: Mutex<Now>,
    /// The one to come took over, or can't any more.
    news: Notify,
}

#[derive(Default)]
struct Now {
    /// Turns given out.
    given: u64,
    /// Whose pictures go out.
    shown: u64,
    /// Who may take over with its first picture: the last one given out, until it did or was
    /// given up.
    to_come: Option<u64>,
    /// Whose news the call hears: the same, once it was told of the change.
    told: u64,
    /// A capture that ended before the call heard of it.
    ended: Option<(u64, CaptureEnd)>,
    /// Why the one shown can't go on, while the one to come may still take over: that decides.
    failed: Option<CaptureEnd>,
    /// The share is up. Before that a stop can't reach it, so whoever starts it has to ask.
    up: bool,
    /// The share is over: nothing goes out any more.
    over: bool,
    /// The last picture that went out, to send [again](Turns::again).
    last: Option<Last>,
}

struct Last {
    again: Again,
    /// When it was sent last.
    at: Instant,
    /// Nothing new came for so long that it's being sent again, or it didn't go out at first.
    stands: bool,
}

/// Sends a picture once more.
pub(crate) type Again = Box<dyn Fn() + Send>;

/// How long a picture has to stand before it's sent again. Longer than from one to the next of
/// what moves slowly, as a film does: libwebrtc drops a picture that comes right after another, and
/// that would be the new one.
pub(crate) const STANDS_AFTER: Duration = Duration::from_millis(100);

impl Turns {
    /// The first capture, which is shown from the start: until the share [is up](Self::is_up),
    /// for as long as it's still `wanted`.
    pub(crate) fn first(&self, wanted: impl Fn() -> bool + Send + Sync + 'static) -> Turn {
        let turn = self.next(wanted);
        let mut now = self.lock();
        (now.shown, now.told) = (turn.number, turn.number);
        now.to_come = None;
        drop(now);
        turn
    }

    /// One that takes over with its first picture, if it's still `wanted` then. Whoever was to
    /// come before it doesn't any more.
    pub(crate) fn next(&self, wanted: impl Fn() -> bool + Send + Sync + 'static) -> Turn {
        let mut now = self.lock();
        now.given += 1;
        now.to_come = Some(now.given);
        Turn {
            turns: self.clone(),
            number: now.given,
            wanted: Arc::new(wanted),
        }
    }

    /// From here on a stop [ends](Self::end) it.
    pub(crate) fn is_up(&self) {
        self.lock().up = true;
    }

    /// Nothing goes out any more, of whichever capture.
    pub(crate) fn end(&self) {
        let mut now = self.lock();
        now.over = true;
        // Not even the last one is kept.
        now.last = None;
        drop(now);
        self.0.news.notify_waiters();
    }

    /// Send the last picture once more if it stands, and then again after `every`. Returns how long
    /// to wait before asking again.
    pub(crate) fn again(&self, every: Duration) -> Duration {
        let mut now = self.lock();
        if now.over {
            return STANDS_AFTER;
        }
        let Some(last) = &mut now.last else {
            return STANDS_AFTER;
        };
        let after = if last.stands { every } else { STANDS_AFTER };
        let left = after.saturating_sub(last.at.elapsed());
        if !left.is_zero() {
            return left;
        }
        (last.again)();
        (last.at, last.stands) = (Instant::now(), true);
        every
    }

    /// Nothing takes over after all. Why the share is over with that, if the one shown couldn't
    /// go on meanwhile, which nobody was told of.
    pub(crate) fn ended_meanwhile(&self) -> Option<CaptureEnd> {
        let mut now = self.lock();
        let why = now.failed.take().filter(|_| !now.over)?;
        (now.over, now.last) = (true, None);
        Some(why)
    }

    /// The one to come may not be wanted any more: whoever waits for it looks again.
    pub(crate) fn look_again(&self) {
        self.0.news.notify_waiters();
    }

    /// Whether a picture is kept to be sent again.
    #[cfg(test)]
    pub(crate) fn keeps_one(&self) -> bool {
        self.lock().last.is_some()
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.0.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How the one to come went.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Came {
    /// Its first picture went out.
    Shown,
    /// It ended before that.
    Ended(CaptureEnd),
    /// It isn't wanted any more.
    CalledOff,
    /// The whole share ended.
    Over,
}

/// How telling the call of it went.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Told {
    Shown,
    /// The call was told, and it ended before that, which the call hasn't heard. The share is
    /// over with it.
    Ended(CaptureEnd),
    /// The share was over already, so nothing was told.
    Over,
}

/// One capture's part in it. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Turn {
    turns: Turns,
    number: u64,
    wanted: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Turn {
    /// Whether anything of the share, as it is `now`, may still be seen or said.
    fn is_on(&self, now: &Now) -> bool {
        !now.over && (now.up || (self.wanted)())
    }

    /// `send` one picture of this capture, if it's its turn or that begins now. Held while
    /// sending, so that no picture of the one before comes after the first of this one: if it
    /// then stood still, the old one would stay on everyone's screen.
    /// It returns whether it went out, and what's kept until the next one to send it
    /// [again](Turns::again), if it may be.
    pub(crate) fn picture(&self, send: impl FnOnce() -> (bool, Option<Again>)) {
        let mut now = self.turns.lock();
        let takes_over = now.to_come == Some(self.number) && (self.wanted)();
        let goes_on = self.number == now.shown && now.failed.is_none();
        if !self.is_on(&now) || !(takes_over || goes_on) {
            return;
        }
        if takes_over {
            now.failed = None;
            (now.shown, now.to_come) = (self.number, None);
        }
        let (went, again) = send();
        now.last = again.map(|again| Last {
            again,
            at: Instant::now(),
            stands: !went,
        });
        drop(now);
        if takes_over {
            self.turns.0.news.notify_waiters();
        }
    }

    /// The last picture isn't kept any more, if it's this one's.
    pub(crate) fn let_go(&self) {
        let mut now = self.turns.lock();
        if self.number == now.shown {
            now.last = None;
        }
    }

    /// From here on this one never takes over. Returns whether that is so: not if its first
    /// picture went out already.
    pub(crate) fn give_up(&self) -> bool {
        let mut now = self.turns.lock();
        now.to_come.take_if(|number| *number == self.number);
        now.shown != self.number
    }

    /// Wait until this one took over, or can't any more.
    pub(crate) async fn comes(&self) -> Came {
        loop {
            let news = self.turns.0.news.notified();
            tokio::pin!(news);
            // Before looking, so that nothing said in between is missed.
            news.as_mut().enable();
            {
                let now = self.turns.lock();
                match &now.ended {
                    _ if now.over => return Came::Over,
                    _ if now.shown == self.number => return Came::Shown,
                    Some((number, why)) if *number == self.number => {
                        return Came::Ended(why.clone());
                    }
                    _ if !(self.wanted)() => return Came::CalledOff,
                    _ => {}
                }
            }
            news.await;
        }
    }

    /// `say` something of this capture, if the call knows it's the one shown.
    pub(crate) fn say(&self, say: impl FnOnce()) {
        let now = self.turns.lock();
        if now.told == self.number && now.shown == self.number && self.is_on(&now) {
            say();
        }
    }

    /// This capture ended by itself: `say` so if the call knows of it, and nothing goes out from
    /// then on, also not of one to come. Nobody is told of one that another took over from. If
    /// it couldn't go on while another is on its way, only this one is silent, and what becomes
    /// of the other decides ([`Turns::ended_meanwhile`]).
    pub(crate) fn ended(&self, why: CaptureEnd, say: impl FnOnce(CaptureEnd)) {
        let mut now = self.turns.lock();
        if !self.is_on(&now) || self.number < now.shown {
            return;
        }
        if self.number == now.shown {
            now.last = None;
        }
        let another_comes = now.to_come.is_some() && matches!(why, CaptureEnd::Failed(_));
        if now.told == self.number && another_comes {
            now.failed.get_or_insert(why);
        } else if now.told == self.number {
            now.over = true;
            say(why);
        } else if (now.ended.as_ref()).is_none_or(|(of, _)| *of <= self.number) {
            // Not over the end of a later one: someone waits for that.
            now.ended = Some((self.number, why));
        }
        drop(now);
        self.turns.0.news.notify_waiters();
    }

    /// Tell the call that this one is shown now.
    pub(crate) fn tell(&self, tell: impl FnOnce()) -> Told {
        let mut now = self.turns.lock();
        if now.over {
            return Told::Over;
        }
        now.told = self.number;
        tell();
        let ended = now.ended.take_if(|(number, _)| *number == self.number);
        match ended {
            Some((_, why)) => {
                // With a picture that came after the end, and before this.
                (now.over, now.last) = (true, None);
                Told::Ended(why)
            }
            None => Told::Shown,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// The first capture of a share that is up.
    fn up(turns: &Turns) -> Turn {
        let first = turns.first(|| true);
        turns.is_up();
        first
    }

    /// Whether a picture of `turn` gets through.
    fn passes(turn: &Turn) -> bool {
        let mut sent = false;
        turn.picture(|| {
            sent = true;
            (true, Some(Box::new(|| {})))
        });
        sent
    }

    #[tokio::test]
    async fn the_first_picture_of_the_new_one_is_the_last_word_of_the_old() {
        let turns = Turns::default();
        let old = up(&turns);
        let new = turns.next(|| true);
        assert!(passes(&old), "shown until the new one has a picture");
        assert!(passes(&new));
        assert_eq!(new.comes().await, Came::Shown);
        assert!(!passes(&old), "however late");
        assert!(passes(&new));
    }

    #[test]
    fn one_called_off_never_shows_and_the_old_goes_on() {
        let turns = Turns::default();
        let old = up(&turns);
        let wanted = Arc::new(AtomicBool::new(true));
        let still = wanted.clone();
        let new = turns.next(move || still.load(Ordering::SeqCst));
        wanted.store(false, Ordering::SeqCst);
        assert!(!passes(&new));
        assert!(passes(&old));
        // Tried again: the one called off stays out.
        let third = turns.next(|| true);
        assert!(passes(&third));
        assert!(!passes(&new) && !passes(&old));
    }

    /// A stop can't end what isn't up yet.
    #[test]
    fn a_first_one_called_off_while_it_starts_shows_and_says_nothing_more() {
        let wanted = Arc::new(AtomicBool::new(true));
        let still = wanted.clone();
        let turns = Turns::default();
        let first = turns.first(move || still.load(Ordering::SeqCst));
        assert!(passes(&first));
        wanted.store(false, Ordering::SeqCst);
        assert!(!passes(&first));
        first.say(|| panic!("nor said"));
        first.ended(CaptureEnd::Stopped, |_| panic!("nor said"));
    }

    /// Once it's up, asking for another isn't calling it off.
    #[test]
    fn a_first_one_that_is_up_goes_on_until_the_next_takes_over() {
        let wanted = Arc::new(AtomicBool::new(true));
        let still = wanted.clone();
        let turns = Turns::default();
        let first = turns.first(move || still.load(Ordering::SeqCst));
        turns.is_up();
        wanted.store(false, Ordering::SeqCst);
        assert!(passes(&first));
    }

    #[tokio::test]
    async fn once_the_share_is_over_nothing_goes_out() {
        let turns = Turns::default();
        let (old, new) = (up(&turns), turns.next(|| true));
        turns.end();
        assert!(!passes(&old) && !passes(&new));
        assert_eq!(new.comes().await, Came::Over);
        old.say(|| panic!("nor said"));
        old.ended(CaptureEnd::Stopped, |_| panic!("nor said"));
    }

    #[tokio::test]
    async fn what_happens_to_the_new_one_is_said_only_once_the_call_knows_it() {
        let turns = Turns::default();
        let (old, new) = (up(&turns), turns.next(|| true));
        new.say(|| panic!("not shown yet"));
        let mut said = 0;
        old.say(|| said += 1);
        assert_eq!(said, 1);
        assert!(passes(&new));
        new.ended(CaptureEnd::SourceClosed, |_| panic!("not told yet"));
        old.say(|| panic!("nobody sees it any more"));
        old.ended(CaptureEnd::Stopped, |_| panic!("the old one is gone"));
        let ended = Told::Ended(CaptureEnd::SourceClosed);
        assert_eq!(new.tell(|| said += 1), ended);
        assert_eq!(said, 2);
        assert!(!passes(&new), "the share is over with it");
    }

    #[test]
    fn once_the_call_knows_it_its_news_is_said() {
        let turns = Turns::default();
        let (_old, new) = (up(&turns), turns.next(|| true));
        assert!(passes(&new));
        assert_eq!(new.tell(|| {}), Told::Shown);
        let mut said = 0;
        new.say(|| said += 1);
        new.ended(CaptureEnd::Stopped, |_| said += 1);
        assert_eq!(said, 2);
    }

    /// Whoever is told that nothing changed, and what everyone sees, agree in either order.
    #[test]
    fn it_is_given_up_or_shown_and_never_both() {
        let turns = Turns::default();
        let old = up(&turns);
        let late = turns.next(|| true);
        assert!(late.give_up());
        assert!(!passes(&late), "however soon after");
        assert!(passes(&old));
        assert!(late.give_up(), "still so");

        let in_time = turns.next(|| true);
        assert!(passes(&in_time));
        assert!(!in_time.give_up(), "too late: everyone sees it");
        assert!(passes(&in_time) && !passes(&old) && !passes(&late));
    }

    #[test]
    fn given_up_while_its_first_picture_comes_it_is_one_or_the_other() {
        for _ in 0..500 {
            let turns = Turns::default();
            let old = up(&turns);
            let new = turns.next(|| true);
            let start = std::sync::Barrier::new(2);
            let (sent, given_up) = std::thread::scope(|scope| {
                let sent = scope.spawn(|| {
                    start.wait();
                    passes(&new)
                });
                start.wait();
                let given_up = new.give_up();
                (sent.join().unwrap(), given_up)
            });
            assert_ne!(sent, given_up);
            assert_eq!(passes(&old), given_up, "one of the two goes on");
        }
    }

    #[test]
    fn of_two_switches_only_the_last_can_take_over() {
        let turns = Turns::default();
        let old = up(&turns);
        let (second, third) = (turns.next(|| true), turns.next(|| true));
        assert!(!passes(&second), "another was asked for since");
        assert!(passes(&old));
        assert!(second.give_up());
        assert!(passes(&third), "giving up the one doesn't touch the other");
        assert!(!passes(&second) && !passes(&old));
    }

    #[tokio::test]
    async fn who_waits_for_one_hears_that_it_is_called_off() {
        let turns = Turns::default();
        let _old = up(&turns);
        let wanted = Arc::new(AtomicBool::new(true));
        let still = wanted.clone();
        let new = turns.next(move || still.load(Ordering::SeqCst));
        let waiting = tokio::spawn({
            let new = new.clone();
            async move { new.comes().await }
        });
        tokio::task::yield_now().await;
        wanted.store(false, Ordering::SeqCst);
        turns.look_again();
        assert_eq!(waiting.await.unwrap(), Came::CalledOff);
        assert!(new.give_up());
    }

    /// A lock, or its window closes, while another is on its way.
    #[tokio::test]
    async fn the_shown_one_ending_ends_the_share_also_for_one_to_come() {
        let turns = Turns::default();
        let (old, new) = (up(&turns), turns.next(|| true));
        let mut said = 0;
        old.ended(CaptureEnd::SourceClosed, |_| said += 1);
        assert_eq!(said, 1);
        assert!(!passes(&new), "after the call heard that the share ended");
        assert_eq!(new.comes().await, Came::Over);
        assert_eq!(new.tell(|| panic!("nor told")), Told::Over);
    }

    #[tokio::test]
    async fn late_word_of_one_given_up_doesnt_hide_the_end_of_the_next() {
        let turns = Turns::default();
        let (_old, given_up) = (up(&turns), turns.next(|| true));
        assert!(given_up.give_up());
        let next = turns.next(|| true);
        next.ended(CaptureEnd::SourceClosed, |_| panic!("nobody saw it"));
        given_up.ended(CaptureEnd::Stopped, |_| panic!("nor that"));
        let came = tokio::time::timeout(std::time::Duration::from_secs(1), next.comes()).await;
        assert_eq!(came, Ok(Came::Ended(CaptureEnd::SourceClosed)));
    }

    #[tokio::test]
    async fn one_that_ends_before_its_first_picture_leaves_the_old() {
        let turns = Turns::default();
        let (old, new) = (up(&turns), turns.next(|| true));
        let waiting = tokio::spawn({
            let new = new.clone();
            async move { new.comes().await }
        });
        tokio::task::yield_now().await;
        new.ended(CaptureEnd::SourceClosed, |_| panic!("nobody saw it"));
        assert_eq!(
            waiting.await.unwrap(),
            Came::Ended(CaptureEnd::SourceClosed)
        );
        assert!(passes(&old));
    }

    #[tokio::test]
    async fn one_that_fails_while_another_comes_is_silent_and_the_other_decides() {
        let failed = || CaptureEnd::Failed("it couldn't go on".into());
        for comes in [true, false] {
            let turns = Turns::default();
            let (old, new) = (up(&turns), turns.next(|| true));
            old.ended(failed(), |_| panic!("not yet"));
            assert!(!passes(&old), "nothing more of it");
            if comes {
                assert!(passes(&new));
                assert_eq!(new.comes().await, Came::Shown);
                assert_eq!(new.tell(|| {}), Told::Shown);
                assert_eq!(turns.ended_meanwhile(), None);
                assert!(passes(&new));
            } else {
                assert!(new.give_up());
                assert_eq!(turns.ended_meanwhile(), Some(failed()));
                assert!(!passes(&old) && !passes(&new), "the share is over");
                assert_eq!(turns.ended_meanwhile(), None, "said once");
            }
        }
    }

    /// Its window closed just before the call heard of the switch.
    #[test]
    fn a_picture_after_the_end_is_not_kept_once_the_share_is_over() {
        let turns = Turns::default();
        let _old = up(&turns);
        let new = turns.next(|| true);
        assert!(passes(&new));
        new.ended(CaptureEnd::SourceClosed, |_| {
            panic!("the call doesn't know it")
        });
        assert!(!turns.keeps_one());
        passes(&new);
        assert_eq!(new.tell(|| {}), Told::Ended(CaptureEnd::SourceClosed));
        assert!(!turns.keeps_one());
    }
}
