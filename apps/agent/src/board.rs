//! A message of ours that changes: how the work on an order stands, or what became of a Stop.

use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::MessageId;

/// How often one changes, at most, unless it's the end of it.
const EVERY: Duration = Duration::from_secs(3);
/// How often one changes that has done so for [`LONG`]. A day's messages would be used up in a few
/// hours otherwise.
const SLOW: Duration = Duration::from_secs(15);
const LONG: Duration = Duration::from_secs(5 * 60);
/// How often it's tried when it doesn't get there.
const TRIES: u8 = 3;

pub struct Board {
    /// The message that it answers, and goes by here.
    pub answers: MessageId,
    /// Where it is in the channel, once it's there.
    at: Option<MessageId>,
    text: String,
    /// What was sent last, and when.
    sent: Option<(String, Instant)>,
    /// When it was sent first.
    since: Option<Instant>,
    on_its_way: bool,
    /// It says the last it has to say.
    last: bool,
    /// People have to read it: if it can't be changed, it's said anew.
    pub must: bool,
    failed: u8,
}

/// To be sent: a new message, or another text for one that's there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Show {
    pub answers: MessageId,
    pub at: Option<MessageId>,
    pub text: String,
}

impl Board {
    pub fn new(answers: MessageId, must: bool) -> Board {
        Board {
            answers,
            at: None,
            text: String::new(),
            sent: None,
            since: None,
            on_its_way: false,
            last: false,
            must,
            failed: 0,
        }
    }

    pub fn says(&mut self, text: String) {
        if !self.last {
            self.text = text;
        }
    }

    /// The last it says.
    pub fn ends(&mut self, text: String) {
        self.says(text);
        self.last = true;
    }

    /// What's to be sent now, if anything.
    pub fn next(&mut self, now: Instant) -> Option<Show> {
        let same = |(text, _): &(String, Instant)| *text == self.text;
        if self.on_its_way || self.text.is_empty() || self.sent.as_ref().is_some_and(same) {
            return None;
        }
        let since = *self.since.get_or_insert(now);
        let every = match now.duration_since(since) < LONG {
            true => EVERY,
            false => SLOW,
        };
        let lately = |(_, sent): &(String, Instant)| now.duration_since(*sent) < every;
        let waits = !self.last || self.failed > 0;
        if waits && self.sent.as_ref().is_some_and(lately) {
            return None;
        }
        self.on_its_way = true;
        self.sent = Some((self.text.clone(), now));
        Some(Show {
            answers: self.answers,
            at: self.at,
            text: self.text.clone(),
        })
    }

    /// What was sent is there now, as `message`, or didn't get there.
    pub fn came(&mut self, message: Option<MessageId>) {
        self.on_its_way = false;
        if message.is_some() {
            self.at = message;
            self.failed = 0;
            return;
        }
        self.failed += 1;
        if self.must {
            self.at = None;
        }
        if let Some((text, _)) = &mut self.sent {
            text.clear();
        }
    }

    /// Whether people see it, or will in a moment.
    pub fn was_shown(&self) -> bool {
        self.sent.is_some()
    }

    /// Nothing more comes of it.
    pub fn is_over(&self) -> bool {
        let same = |(text, _): &(String, Instant)| *text == self.text;
        let said = self.last && !self.on_its_way && self.sent.as_ref().is_some_and(same);
        said || self.gave_up()
    }

    /// It didn't get there, however often it was tried.
    pub fn gave_up(&self) -> bool {
        self.failed >= TRIES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_that_goes_on_for_long_changes_less_often() {
        let (now, there) = (Instant::now(), MessageId::new());
        let mut board = Board::new(MessageId::new(), false);
        let mut sent = 0;
        for second in 0..3600 {
            board.says(format!("{second}"));
            if board.next(now + Duration::from_secs(second)).is_some() {
                sent += 1;
                board.came(Some(there));
            }
        }
        // 100 in the first five minutes, and 4 a minute from then on.
        assert_eq!(sent, 100 + 55 * 4);
        // The end of it doesn't wait.
        board.ends("done".into());
        assert!(board.next(now + Duration::from_secs(3600)).is_some());
    }

    #[test]
    fn it_changes_every_few_seconds_and_ends_at_once() {
        let (now, id, there) = (Instant::now(), MessageId::new(), MessageId::new());
        let mut board = Board::new(id, false);
        assert_eq!(board.next(now), None);
        board.says("one".into());
        assert_eq!(board.next(now).unwrap().at, None);
        // One at a time, or two messages come of it.
        board.says("two".into());
        assert_eq!(board.next(now + EVERY), None);
        board.came(Some(there));
        assert_eq!(board.next(now + EVERY / 2), None);
        let show = board.next(now + EVERY).unwrap();
        assert_eq!((show.at, &*show.text), (Some(there), "two"));
        board.came(Some(there));
        assert_eq!(board.next(now + 3 * EVERY), None);
        board.ends("done".into());
        assert!(!board.is_over());
        assert_eq!(board.next(now + EVERY).unwrap().text, "done");
        board.came(Some(there));
        board.says("more".into());
        assert_eq!(board.next(now + 9 * EVERY), None);
        assert!(board.is_over());
    }

    #[test]
    fn what_has_to_be_read_is_said_anew() {
        let (now, there) = (Instant::now(), MessageId::new());
        for (must, at) in [(true, None), (false, Some(there))] {
            let mut board = Board::new(MessageId::new(), must);
            board.says("one".into());
            board.next(now).unwrap();
            board.came(Some(there));
            board.ends("two".into());
            board.next(now).unwrap();
            board.came(None);
            assert_eq!(board.next(now), None);
            assert_eq!(board.next(now + EVERY).unwrap().at, at);
            board.came(None);
            board.next(now + 2 * EVERY).unwrap();
            board.came(None);
            assert!(board.is_over());
        }
    }
}
