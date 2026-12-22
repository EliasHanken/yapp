//! What counts as read while catching up, from what was on the screen (no GPUI state).

use gpui::{Bounds, Pixels, px};
use yapp_domain::Seq;

/// The rows on the screen, and where the unread ones start.
#[derive(Debug, Clone, Copy)]
pub(super) struct View {
    /// The first and last messages you can read on the screen now.
    pub first: Seq,
    pub last: Seq,
    /// Where you had read up to: zero if you never opened the channel.
    pub read: Seq,
    /// The first message after `read` that this device holds.
    pub first_new: Option<Seq>,
    /// Whether that is the first there is (nothing before it is missing here).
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

/// What a look marks read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Read {
    Nothing,
    /// Up to this message; what's after it stays new.
    To(Seq),
    /// The whole channel, whose newest on the screen is this one.
    All(Seq),
}

/// How far you've got in the open channel's unread messages. Starts again once nothing
/// is unread, and when another channel opens.
#[derive(Debug, Default)]
pub(crate) struct CatchingUp {
    /// The messages you've had on the screen without a gap, first and last.
    seen: Option<(Seq, Seq)>,
    /// You've had the first new message on the screen, so what you see after it is read.
    reached: bool,
    news: Option<News>,
    /// The last mark asked for, so drawing again meanwhile doesn't ask again.
    asked: Option<Read>,
    /// "Go to the first" is loading older messages.
    pub(super) fetching: bool,
}

impl CatchingUp {
    pub(super) fn news(&self) -> Option<News> {
        self.news
    }

    /// Take in what's on the screen: what that reads, if anything new.
    pub(super) fn look(&mut self, view: View) -> Read {
        let (from, to) = match self.seen {
            // Scrolled on from what you'd seen: one stretch. After a jump, start again.
            Some((from, to)) if view.first <= to && from <= view.last => {
                (from.min(view.first), to.max(view.last))
            }
            _ => (view.first, view.last),
        };
        self.seen = Some((from, to));
        self.reached |= match view.first_new {
            // Nowhere you stopped reading: it opens at the newest, which reads it.
            _ if view.read == Seq::ZERO => true,
            None => true,
            Some(first) => view.held && from <= first && first <= to,
        };
        self.news = match view.first_new {
            Some(first) if first > view.last => Some(News::Below),
            _ if self.reached => None,
            _ => Some(News::Above),
        };
        let read = match (self.reached, view.at_newest) {
            (false, _) => Read::Nothing,
            (true, true) => Read::All(to),
            (true, false) if to > view.read => Read::To(to),
            (true, false) => Read::Nothing,
        };
        if read == Read::Nothing || self.asked == Some(read) {
            return Read::Nothing;
        }
        self.asked = Some(read);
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

    /// Rows `first` to `last` on the screen, having read up to `read` of `newest`.
    fn view(first: i64, last: i64, read: i64, newest: i64) -> View {
        View {
            first: seq(first),
            last: seq(last),
            read: seq(read),
            first_new: (read < newest).then(|| seq(read + 1)),
            held: true,
            at_newest: last == newest,
        }
    }

    #[test]
    fn a_new_message_at_the_bottom_is_read_as_it_shows() {
        let mut up = CatchingUp::default();
        assert_eq!(up.look(view(91, 101, 100, 101)), Read::All(seq(101)));
        assert_eq!(up.news(), None, "no bar and no pill");
    }

    #[test]
    fn opening_with_more_than_a_screenful_new_reads_nothing_and_says_so() {
        let mut up = CatchingUp::default();
        assert_eq!(up.look(view(131, 142, 100, 142)), Read::Nothing);
        assert_eq!(up.news(), Some(News::Above));
    }

    #[test]
    fn reading_on_from_the_first_marks_as_far_as_you_got() {
        let mut up = CatchingUp::default();
        up.look(view(131, 142, 100, 142));
        // "Go to the first", then down.
        assert_eq!(up.look(view(101, 110, 100, 142)), Read::To(seq(110)));
        assert_eq!(up.look(view(105, 114, 110, 142)), Read::To(seq(114)));
        assert_eq!(up.news(), None, "the next new one is on the screen");
        assert_eq!(up.look(view(105, 114, 114, 142)), Read::Nothing);
        assert_eq!(up.news(), Some(News::Below));
        assert_eq!(up.look(view(131, 142, 114, 142)), Read::All(seq(142)));
    }

    #[test]
    fn scrolling_up_to_the_first_reads_everything_you_passed() {
        let mut up = CatchingUp::default();
        assert_eq!(up.look(view(131, 142, 100, 142)), Read::Nothing);
        assert_eq!(up.look(view(121, 132, 100, 142)), Read::Nothing);
        assert_eq!(up.look(view(110, 121, 100, 142)), Read::Nothing);
        assert_eq!(up.look(view(99, 110, 100, 142)), Read::To(seq(142)));
    }

    #[test]
    fn jumping_past_new_messages_reads_nothing() {
        let mut up = CatchingUp::default();
        up.look(view(131, 142, 100, 142));
        // A link to an old message: everything new is below it.
        assert_eq!(up.look(view(40, 50, 100, 142)), Read::Nothing);
        assert_eq!(up.news(), Some(News::Below));
        // A search hit in the middle of what's new.
        assert_eq!(up.look(view(118, 128, 100, 142)), Read::Nothing);
        assert_eq!(up.news(), Some(News::Above));
    }

    #[test]
    fn reading_old_messages_never_marks_back() {
        let mut up = CatchingUp::default();
        up.look(view(99, 110, 100, 142));
        assert_eq!(up.look(view(20, 30, 110, 142)), Read::Nothing);
    }

    #[test]
    fn the_first_held_isnt_the_first_while_older_ones_are_missing() {
        let mut up = CatchingUp::default();
        let missing = |v: View| View {
            first_new: Some(seq(551)),
            held: false,
            ..v
        };
        assert_eq!(up.look(missing(view(590, 600, 100, 600))), Read::Nothing);
        assert_eq!(up.look(missing(view(551, 561, 100, 600))), Read::Nothing);
        assert_eq!(up.news(), Some(News::Above), "the bar stays, to load them");
    }

    #[test]
    fn a_channel_you_never_opened_is_read_at_its_newest() {
        let mut up = CatchingUp::default();
        assert_eq!(up.look(view(590, 600, 0, 600)), Read::All(seq(600)));
        assert_eq!(up.news(), None);
    }

    #[test]
    fn the_same_mark_is_asked_for_once_and_a_later_one_again() {
        let mut up = CatchingUp::default();
        assert_eq!(up.look(view(91, 101, 100, 101)), Read::All(seq(101)));
        assert_eq!(up.look(view(91, 101, 100, 101)), Read::Nothing);
        assert_eq!(up.look(view(92, 102, 100, 102)), Read::All(seq(102)));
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
