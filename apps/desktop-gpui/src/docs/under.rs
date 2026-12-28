//! What's at a place in a page: what a right-click there is about besides the words.

use gpui::SharedString;
use yapp_client_core::format::{PairKind, opens, page_pairs};
use yapp_domain::{DocPictureId, code_blocks, mention_spans};

use super::cells::{self, CellAt};
use super::{markdown, marks};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Under {
    /// Its words, and its address.
    pub link: Option<(SharedString, SharedString)>,
    /// And what it's said to show.
    pub picture: Option<(DocPictureId, SharedString)>,
    /// Somebody's name, with its `@`. It may be nobody's.
    pub name: Option<SharedString>,
    /// Where its line is in the Markdown, and whether it's done.
    pub task: Option<(usize, bool)>,
    pub cell: Option<CellAt>,
}

impl Under {
    /// What's at the byte `at` of a page's Markdown. `on_words`: on that letter, and not only
    /// beside its line.
    pub(super) fn in_text(text: &str, at: usize, on_words: bool) -> Under {
        let Some((start, line)) = marks::line_at(text, at) else {
            return Under::default();
        };
        let mut blocks = code_blocks(text).into_iter();
        if blocks.any(|b| b.range.start <= at && at <= b.range.end) {
            return Under::default();
        }
        let column = at - start;
        let picture = markdown::picture(line.trim());
        let picture = picture.map(|(id, shows)| (id, SharedString::from(shows.to_owned())));
        let is_words = on_words && picture.is_none();
        let link = page_pairs(line)
            .into_iter()
            .filter(|_| is_words)
            .find(|p| p.kind == PairKind::Link && (p.open.start..p.close.end).contains(&column));
        let link = link.and_then(|p| {
            let address = line[p.close].strip_prefix("](")?.strip_suffix(')')?;
            let words = line[p.open.end..].split_once("](")?.0;
            Some((words.to_owned().into(), address.to_owned().into()))
        });
        Under {
            link: link.filter(|(_, address): &(_, SharedString)| opens(address)),
            picture,
            name: name_at(line, column).filter(|_| is_words),
            task: marks::task(line).map(|done| (start, done)),
            cell: cells::at(text, at),
        }
    }
}

/// The name, with its `@`, that the byte `at` of `words` is in.
pub(super) fn name_at(words: &str, at: usize) -> Option<SharedString> {
    let (range, _) = mention_spans(words).find(|(range, _)| range.contains(&at))?;
    Some(words[range].to_owned().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, place: &str) -> Under {
        Under::in_text(text, text.find(place).unwrap(), true)
    }

    #[test]
    fn a_line_says_what_is_there() {
        let text = "- [ ] ask @ada about [the **map**](https://a.example)\n\n`x`";
        let there = at(text, "ada");
        assert_eq!(there.name.as_deref(), Some("@ada"));
        assert_eq!((there.task, there.link), (Some((0, false)), None));
        let (words, address) = at(text, "map").link.unwrap();
        assert_eq!((&*words, &*address), ("the **map**", "https://a.example"));
        assert_eq!(at(text, "x`"), Under::default());
        let beside = Under::in_text(text, text.find("ada").unwrap(), false);
        assert_eq!((beside.name, beside.task), (None, Some((0, false))));
    }

    #[test]
    fn a_picture_is_the_whole_line() {
        let id = DocPictureId::new();
        let there = at(&format!("a\n![The @way](yapp:{id})"), "way");
        assert_eq!(there.picture, Some((id, "The @way".into())));
        assert_eq!((there.name, there.link), (None, None));
    }

    #[test]
    fn in_code_there_is_nothing() {
        assert_eq!(at("```\n- [ ] @ada |\n```", "ada"), Under::default());
    }
}
