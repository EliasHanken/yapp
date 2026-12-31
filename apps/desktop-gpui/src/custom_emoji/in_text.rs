//! Custom emoji among the words of a message.
//!
//! GPUI has no room for pictures in a text, so there it's made of spaces: what's laid out has a
//! [`ROOM`] where the message has `:name:`, and the picture is drawn over it
//! ([`SelectableText::emoji`](crate::selectable_text::SelectableText::emoji)). Everything else
//! about the text stays as in any message. A place in what's laid out isn't one in the message
//! then: [`Words`] says which is which.

use std::ops::Range;
use std::path::PathBuf;

use yapp_client_core::format::Segment;

use super::{Piece, pieces};

/// How large a picture is among words, by the size of their letters.
pub(crate) const SIZE: f32 = 1.35;

/// The room for one: a little wider than it is. No line ends inside, for these spaces don't
/// break. Two are as wide as a digit, which hardly changes with the size of the letters; an
/// ordinary space gets narrower in large ones.
const ROOM: &str = "\u{2007}\u{2007}\u{a0}";
/// After one that another follows, so that a line may end between the two.
const MAY_BREAK: char = '\u{200b}';

/// One custom emoji in a text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Emoji {
    /// Its room, in the text as it's laid out.
    pub(crate) room: Range<usize>,
    /// Its `:name:`, in the text as it reads.
    reads: Range<usize>,
    pub(crate) name: String,
    pub(crate) image: PathBuf,
}

/// A text with room for its custom emoji.
pub(crate) struct Words {
    pub(crate) text: String,
    pub(crate) segments: Vec<Segment>,
    /// In order.
    pub(crate) emoji: Vec<Emoji>,
}

impl Words {
    /// `text`, whose look is `segments`, with room for each `:name:` that has an `image`. In
    /// code, and in an address that's a link by itself, it's what was written.
    pub(crate) fn new(
        text: &str,
        segments: Vec<Segment>,
        image: impl Fn(&str) -> Option<PathBuf>,
    ) -> Words {
        let is_as_written = |at: usize| {
            let next = segments.partition_point(|s| s.range.end <= at);
            (segments.get(next)).is_some_and(|s| s.style.code || s.is_address(text))
        };
        let found = pieces(text, |name| image(name).is_some());
        let mut words = Words {
            text: String::with_capacity(text.len()),
            segments: Vec::new(),
            emoji: Vec::new(),
        };
        let mut at = 0;
        let mut found = found.into_iter().peekable();
        while let Some(piece) = found.next() {
            let name = match piece {
                Piece::Text(words_between) => {
                    words.text.push_str(words_between);
                    at += words_between.len();
                    continue;
                }
                Piece::Emoji(name) => name,
            };
            let reads = at..at + name.len() + 2;
            at = reads.end;
            let picture = image(name).filter(|_| !is_as_written(reads.start));
            let Some(image) = picture else {
                words.text.push_str(&text[reads]);
                continue;
            };
            let from = words.text.len();
            words.text.push_str(ROOM);
            if let Some(Piece::Emoji(_)) = found.peek() {
                words.text.push(MAY_BREAK);
            }
            words.emoji.push(Emoji {
                room: from..words.text.len(),
                reads,
                name: name.to_owned(),
                image,
            });
        }
        words.segments = (segments.into_iter())
            .map(|s| Segment {
                range: words.laid_out(s.range),
                style: s.style,
            })
            .filter(|s| !s.range.is_empty())
            .collect();
        words
    }

    /// Where `range` of what the text reads is as it's laid out. Of an emoji that's only partly
    /// in it, what begins there has all and what ends there nothing.
    pub(crate) fn laid_out(&self, range: Range<usize>) -> Range<usize> {
        let place = |at: usize| {
            let next = self.emoji.partition_point(|e| e.reads.end <= at);
            match self.emoji.get(next) {
                Some(e) if e.reads.start < at => e.room.start,
                Some(e) => e.room.start - (e.reads.start - at),
                None => self.text.len() - (self.reads_len() - at.min(self.reads_len())),
            }
        };
        place(range.start)..place(range.end)
    }

    /// Where the place `at` in the text as it's laid out is in what it reads: beside an emoji,
    /// never inside, on the side that's nearer.
    pub(crate) fn reads(&self, at: usize) -> usize {
        reads(&self.emoji, at)
    }

    fn reads_len(&self) -> usize {
        self.reads(self.text.len())
    }

    /// Whether there's nothing but emoji: then they're large.
    pub(crate) fn is_only_emoji(&self) -> bool {
        let mut at = 0;
        let mut between = String::new();
        for e in &self.emoji {
            between.push_str(&self.text[at..e.room.start]);
            at = e.room.end;
        }
        !self.emoji.is_empty() && (between + &self.text[at..]).trim().is_empty()
    }
}

/// See [`Words::reads`].
pub(crate) fn reads(emoji: &[Emoji], at: usize) -> usize {
    let before = emoji.partition_point(|e| e.room.end <= at);
    if let Some(e) = emoji.get(before).filter(|e| e.room.start < at) {
        return match at - e.room.start > e.room.len() / 2 {
            true => e.reads.end,
            false => e.reads.start,
        };
    }
    match before.checked_sub(1) {
        Some(last) => emoji[last].reads.end + (at - emoji[last].room.end),
        None => at,
    }
}

/// What `range` of the laid out `text` reads, each emoji by its `:name:`.
pub(crate) fn as_read(text: &str, emoji: &[Emoji], range: Range<usize>) -> String {
    let mut out = String::new();
    let mut at = range.start;
    let inside = |e: &&Emoji| range.start <= e.room.start && e.room.end <= range.end;
    for e in emoji.iter().filter(inside) {
        out.push_str(&text[at..e.room.start]);
        out.push_str(&format!(":{}:", e.name));
        at = e.room.end;
    }
    out.push_str(&text[at..range.end]);
    out
}

#[cfg(test)]
mod tests {
    use yapp_client_core::format::rendered;

    use super::*;

    fn words(body: &str) -> Words {
        let shown = rendered(body);
        Words::new(&shown.text, shown.segments, |name| {
            matches!(name, "blob_wave" | "ok2").then(|| PathBuf::from(name))
        })
    }

    #[test]
    fn every_place_beside_an_emoji_goes_there_and_back() {
        for body in [
            "hi :ok2: there",
            ":ok2::blob_wave:",
            "**é:ok2:** and\n:blob_wave: `x` é",
            "none",
            "",
        ] {
            let (shown, words) = (rendered(body).text, words(body));
            for at in (0..=shown.len()).filter(|&at| shown.is_char_boundary(at)) {
                let inside = |e: &Emoji| e.reads.start < at && at < e.reads.end;
                if words.emoji.iter().any(inside) {
                    continue;
                }
                let there = words.laid_out(at..at).start;
                assert!(words.text.is_char_boundary(there), "{body}: {at}");
                assert_eq!(words.reads(there), at, "{body}");
            }
            let all = 0..words.text.len();
            assert_eq!(as_read(&words.text, &words.emoji, all), shown, "{body}");
            assert_eq!(words.laid_out(0..shown.len()), 0..words.text.len());
        }
    }

    #[test]
    fn inside_an_emoji_the_nearer_side_counts() {
        let words = words("a:ok2:b");
        let room = words.emoji[0].room.clone();
        assert_eq!(words.reads(room.start + 3), 1);
        assert_eq!(words.reads(room.end - 2), 6);
    }

    #[test]
    fn the_look_covers_the_text_and_goes_with_its_words() {
        let words = words("**go :ok2: now** `:ok2:` [the :blob_wave:](https://x.example)");
        let mut at = 0;
        for s in &words.segments {
            assert_eq!(s.range.start, at);
            at = s.range.end;
        }
        assert_eq!(at, words.text.len());
        assert_eq!(words.emoji.len(), 2, "none in code");
        let look = |part: &str| {
            let at = words.text.find(part).unwrap();
            let s = words.segments.iter().find(|s| s.range.contains(&at));
            s.unwrap().style.clone()
        };
        assert!(look("now").bold);
        assert!(look(":ok2:").code);
        assert!(look("the").link.is_some());
        let link = words.segments.iter().find(|s| s.style.link.is_some());
        let link = as_read(&words.text, &words.emoji, link.unwrap().range.clone());
        assert_eq!(link, "the :blob_wave:");
    }

    /// What's pressed is what's read.
    #[test]
    fn an_address_shows_no_pictures() {
        let words = words(":ok2: https://a.example/:ok2:/x");
        assert_eq!(words.emoji.len(), 1);
        assert!(words.text.ends_with("https://a.example/:ok2:/x"));
    }

    #[test]
    fn only_emoji_are_told_from_emoji_among_words() {
        assert!(words(":ok2: :blob_wave:\n:ok2:").is_only_emoji());
        for body in ["", "hi", ":ok2: hi", "hi :ok2:", ":unknown:", "`:ok2:`"] {
            assert!(!words(body).is_only_emoji(), "{body}");
        }
    }
}
