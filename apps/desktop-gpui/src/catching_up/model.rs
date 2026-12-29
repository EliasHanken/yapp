//! What counts as read while catching up, from what was on the screen (no GPUI state).

use gpui::{Bounds, Pixels, px};
use yapp_domain::Seq;

/// The rows on the screen, and how far you had read.
#[derive(Debug, Clone, Copy)]
pub(super) struct View {
    /// The first and last messages you can read on the screen now.
    pub first: Seq,
    pub last: Seq,
    /// Where you had read up to: zero if you never opened the channel.
    pub read: Seq,
    /// Whether this device holds everything after `read`.
    pub held: bool,
    /// The list is at its newest message and follows it.
    pub at_newest: bool,
}

/// Where the unread messages you haven't seen are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum News {
    Above,
    Below,
}

/// How far you've got in the open channel's unread messages. Starts again once nothing
/// is unread, and when another channel opens.
#[derive(Debug, Default)]
pub(crate) struct CatchingUp {
    /// The stretches of messages you've had on the screen, first and last.
    seen: Vec<(Seq, Seq)>,
    news: Option<News>,
    /// The last mark asked for, so drawing again meanwhile doesn't ask again.
    asked: Option<Seq>,
    /// The channel was opened for one message, not to read it at its newest.
    for_one: bool,
    /// How much was unread in the forum when it was last asked to be read.
    forum_asked: Option<u32>,
    /// "Go to the first" is loading older messages.
    pub(super) fetching: bool,
}

impl CatchingUp {
    /// The channel just opened for one message in it.
    pub(crate) fn opened_for_one(&mut self) {
        self.for_one = true;
    }

    /// What it was opened for is put away: from now on you're there to read.
    pub(crate) fn stays_for_all(&mut self) {
        self.for_one = false;
    }

    /// A forum's posts are on the screen, `unread` of what's in it being new: whether that
    /// reads it now. Not if it's there for the sake of one post.
    pub(super) fn reads_forum(&mut self, unread: u32) -> bool {
        if self.for_one {
            return false;
        }
        let asked = self.forum_asked.replace(unread);
        unread > 0 && asked != Some(unread)
    }

    /// Whether the message at `seq` has been on the screen.
    #[cfg(test)]
    pub(crate) fn has_seen(&self, seq: Seq) -> bool {
        (self.seen.iter()).any(|(from, to)| (from..=to).contains(&&seq))
    }

    pub(super) fn news(&self) -> Option<News> {
        self.news
    }

    /// Take in what's on the screen, `next` giving the first message held after one:
    /// how far that has you read, if further than before. A message is read once it has
    /// been on the screen, and the mark is one place in the channel, so it stops at the
    /// first you haven't had there, wherever you jump.
    pub(super) fn look(&mut self, view: View, next: impl Fn(Seq) -> Option<Seq>) -> Option<Seq> {
        let never_read = view.read == Seq::ZERO && self.seen.is_empty();
        let first = match never_read && view.at_newest && !self.for_one {
            // Nowhere you stopped reading: opening it at the newest reads it.
            true => Seq::ZERO,
            false => view.first,
        };
        self.see(first, view.last);
        let read = self.read_from(view, &next);
        self.news = next(read).map(|unseen| match unseen > view.last {
            true => News::Below,
            false => News::Above,
        });
        if read <= view.read || self.asked == Some(read) {
            return None;
        }
        self.asked = Some(read);
        Some(read)
    }

    /// Add what's on the screen to what you've seen, joined to what it overlaps.
    fn see(&mut self, first: Seq, last: Seq) {
        let mut joined = (first, last);
        self.seen.retain(|&(from, to)| {
            let apart = to < joined.0 || joined.1 < from;
            if !apart {
                joined = (from.min(joined.0), to.max(joined.1));
            }
            apart
        });
        self.seen.push(joined);
    }

    /// How far you've seen everything after what you had read.
    fn read_from(&self, view: View, next: impl Fn(Seq) -> Option<Seq>) -> Seq {
        let opened = self.seen.iter().find(|(from, _)| *from == Seq::ZERO);
        let mut read = match opened {
            Some((_, to)) => view.read.max(*to),
            // What comes next may not be here yet.
            None if !view.held => return view.read,
            None => view.read,
        };
        while let Some(unseen) = next(read)
            && let Some((_, to)) =
                (self.seen.iter()).find(|(from, to)| (from..=to).contains(&&unseen))
        {
            read = *to;
        }
        read
    }
}

/// The first and last of `rows` you can read in `window`: wholly in it, or filling at
/// least half of it (a long message, a tall picture). `None` if there are none.
pub(super) fn in_view(
    rows: &[(Seq, Bounds<Pixels>)],
    window: Bounds<Pixels>,
) -> Option<(Seq, Seq)> {
    // Rows land on fractions of a pixel.
    let slack = px(1.0);
    let readable = rows.iter().filter(|(_, row)| {
        let whole = row.top() >= window.top() - slack && row.bottom() <= window.bottom() + slack;
        let shown = row.bottom().min(window.bottom()) - row.top().max(window.top());
        whole || shown * 2.0 >= window.size.height
    });
    let seqs = readable.map(|(seq, _)| *seq);
    seqs.fold(None, |found, seq| match found {
        None => Some((seq, seq)),
        Some((first, last)) => Some((seq.min(first), seq.max(last))),
    })
}

#[cfg(test)]
mod tests {
    use gpui::{point, size};

    use super::*;

    fn seq(n: i64) -> Seq {
        Seq::try_from(n).unwrap()
    }

    /// What `up` makes of rows `first` to `last` on the screen, having read up to `read`
    /// of `newest`.
    fn look(up: &mut CatchingUp, first: i64, last: i64, read: i64, newest: i64) -> Option<i64> {
        let view = View {
            first: seq(first),
            last: seq(last),
            read: seq(read),
            held: true,
            at_newest: last == newest,
        };
        let next = |after: Seq| (after < seq(newest)).then(|| seq(after.get() + 1));
        up.look(view, next).map(Seq::get)
    }

    #[test]
    fn a_new_message_at_the_bottom_is_read_as_it_shows() {
        let mut up = CatchingUp::default();
        assert_eq!(look(&mut up, 91, 101, 100, 101), Some(101));
        assert_eq!(up.news(), None, "no bar and no pill");
    }

    #[test]
    fn opening_with_more_than_a_screenful_new_reads_nothing_and_says_so() {
        let mut up = CatchingUp::default();
        assert_eq!(look(&mut up, 131, 142, 100, 142), None);
        assert_eq!(up.news(), Some(News::Above));
    }

    #[test]
    fn reading_on_from_the_first_marks_as_far_as_you_got() {
        let mut up = CatchingUp::default();
        look(&mut up, 131, 142, 100, 142);
        // "Go to the first", then down.
        assert_eq!(look(&mut up, 101, 110, 100, 142), Some(110));
        assert_eq!(look(&mut up, 105, 114, 110, 142), Some(114));
        assert_eq!(look(&mut up, 105, 114, 114, 142), None);
        assert_eq!(up.news(), Some(News::Below));
    }

    #[test]
    fn a_jump_to_the_newest_leaves_what_it_skipped_unread() {
        let mut up = CatchingUp::default();
        look(&mut up, 101, 110, 100, 142);
        assert_eq!(look(&mut up, 131, 142, 110, 142), None);
        assert_eq!(up.news(), Some(News::Above));
        // Read up to what you'd seen, and that is read with it.
        assert_eq!(look(&mut up, 111, 120, 110, 142), Some(120));
        assert_eq!(look(&mut up, 120, 130, 120, 142), Some(142));
        assert_eq!(up.news(), None);
    }

    #[test]
    fn a_jump_further_on_leaves_what_it_skipped_unread() {
        let mut up = CatchingUp::default();
        look(&mut up, 101, 110, 100, 142);
        assert_eq!(look(&mut up, 120, 130, 110, 142), None);
        assert_eq!(up.news(), Some(News::Above));
    }

    #[test]
    fn a_link_into_a_channel_you_never_opened_reads_nothing_before_it() {
        let mut up = CatchingUp::default();
        assert_eq!(look(&mut up, 40, 50, 0, 600), None);
        assert_eq!(up.news(), Some(News::Above));
        assert_eq!(look(&mut up, 590, 600, 0, 600), None, "the pill");
        assert_eq!(up.news(), Some(News::Above));
    }

    #[test]
    fn nor_does_one_to_its_newest() {
        let mut up = CatchingUp::default();
        up.opened_for_one();
        assert_eq!(look(&mut up, 590, 600, 0, 600), None);
        assert_eq!(up.news(), Some(News::Above));
        assert_eq!(
            look(&mut up, 1, 10, 0, 600),
            Some(10),
            "reading on from there"
        );
    }

    #[test]
    fn scrolling_up_to_the_first_reads_everything_you_passed() {
        let mut up = CatchingUp::default();
        assert_eq!(look(&mut up, 131, 142, 100, 142), None);
        assert_eq!(look(&mut up, 121, 132, 100, 142), None);
        assert_eq!(look(&mut up, 110, 121, 100, 142), None);
        assert_eq!(look(&mut up, 99, 110, 100, 142), Some(142));
    }

    #[test]
    fn jumping_past_new_messages_reads_nothing() {
        let mut up = CatchingUp::default();
        look(&mut up, 131, 142, 100, 142);
        // A link to an old message: everything new is below it.
        assert_eq!(look(&mut up, 40, 50, 100, 142), None);
        assert_eq!(up.news(), Some(News::Below));
        // A search hit in the middle of what's new.
        assert_eq!(look(&mut up, 118, 128, 100, 142), None);
        assert_eq!(up.news(), Some(News::Above));
    }

    #[test]
    fn deleted_messages_leave_no_gap() {
        let mut up = CatchingUp::default();
        // 105 was deleted, so 106 comes after 104.
        let next = |after: Seq| {
            let next = after.get() + 1;
            (next <= 110).then(|| seq(if next == 105 { 106 } else { next }))
        };
        let view = |first, last, read| View {
            first: seq(first),
            last: seq(last),
            read: seq(read),
            held: true,
            at_newest: last == 110,
        };
        assert_eq!(up.look(view(101, 104, 100), next), Some(seq(104)));
        assert_eq!(up.look(view(106, 110, 104), next), Some(seq(110)));
    }

    #[test]
    fn reading_old_messages_never_marks_back() {
        let mut up = CatchingUp::default();
        look(&mut up, 99, 110, 100, 142);
        assert_eq!(look(&mut up, 20, 30, 110, 142), None);
    }

    #[test]
    fn the_first_held_isnt_the_first_while_older_ones_are_missing() {
        let mut up = CatchingUp::default();
        // 101 to 550 aren't here.
        let next = |after: Seq| (after < seq(600)).then(|| seq((after.get() + 1).max(551)));
        for (first, last) in [(590, 600), (551, 561)] {
            let view = View {
                first: seq(first),
                last: seq(last),
                read: seq(100),
                held: false,
                at_newest: last == 600,
            };
            assert_eq!(up.look(view, next), None);
        }
        assert_eq!(up.news(), Some(News::Above), "the bar stays, to load them");
    }

    #[test]
    fn a_channel_you_never_opened_is_read_at_its_newest() {
        let mut up = CatchingUp::default();
        assert_eq!(look(&mut up, 590, 600, 0, 600), Some(600));
        assert_eq!(up.news(), None);
    }

    #[test]
    fn the_same_mark_is_asked_for_once_and_a_later_one_again() {
        let mut up = CatchingUp::default();
        assert_eq!(look(&mut up, 91, 101, 100, 101), Some(101));
        assert_eq!(look(&mut up, 91, 101, 100, 101), None);
        assert_eq!(look(&mut up, 92, 102, 100, 102), Some(102));
    }

    #[test]
    fn a_row_counts_when_its_whole_or_fills_half_the_window() {
        let window = Bounds::new(point(px(0.), px(100.)), size(px(300.), px(400.)));
        let row = |n, top: f32, height: f32| {
            let at = Bounds::new(point(px(0.), px(top)), size(px(300.), px(height)));
            (seq(n), at)
        };
        let rows = [
            row(1, 60., 60.),   // cut by the top
            row(2, 120., 40.),  // whole
            row(3, 160., 340.), // whole, down to the bottom
            row(4, 500., 40.),  // drawn below it
        ];
        assert_eq!(in_view(&rows, window), Some((seq(2), seq(3))));
        let tall = [row(7, -900., 1200.), row(8, 300., 900.)];
        assert_eq!(in_view(&tall, window), Some((seq(7), seq(8))));
        assert_eq!(in_view(&[row(1, 60., 60.)], window), None);
    }
}
