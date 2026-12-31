//! The words in a drawing as people read them.

use std::collections::HashMap;

use resvg::usvg::layout::PositionedGlyph;
use resvg::usvg::roxmltree::{self as xml, Document, NodeId};
use resvg::usvg::{Group, Node, Rect, Tree};
use serde::{Deserialize, Serialize};

use crate::tokens::{self, as_copied};

/// How many texts that don't show are named, and how much of each.
const UNSEEN: usize = 3;
const UNSEEN_CHARS: usize = 40;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Words {
    /// What each `<text>` says in the source, one after the other. No font has a say in it.
    written: Vec<String>,
    /// The same of those that are drawn.
    drawn: Vec<String>,
    /// Those that touch on one line, from left to right: that's one word to whoever looks at it.
    side_by_side: Vec<String>,
    /// Those of `written` that aren't drawn whole.
    unseen: Vec<String>,
}

impl Words {
    /// Those of the drawing `xml`, which became this `tree`.
    pub fn of(xml: &Document<'_>, tree: &Tree) -> Words {
        let mut found = Vec::new();
        let mut letters = Letters::default();
        collect(tree.root(), &mut found, &mut letters);
        let written = written(xml);
        let drawn = found.iter().map(|(text, _)| text.clone()).collect();
        Words {
            unseen: letters.lacks(&written),
            written,
            drawn,
            side_by_side: side_by_side(found),
        }
    }

    /// The words that nobody sees in the picture, for the AI. The first of them, if they're many.
    pub fn unseen(&self) -> Option<String> {
        let one = |text: &String| {
            let short: String = text.trim().chars().take(UNSEEN_CHARS).collect();
            format!("{short:?}")
        };
        let some: Vec<_> = self.unseen.iter().take(UNSEEN).map(one).collect();
        (!some.is_empty()).then(|| some.join(", "))
    }

    /// Whether something in them looks like a token, or is one of `secrets`.
    pub fn look_like_a_token(&self, secrets: &[String]) -> bool {
        let known: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let is_one = |text: &String| tokens::looks_like_one(text, &known);
        self.side_by_side.iter().any(is_one)
            || say_a_token(&self.written, &known)
            || say_a_token(&self.drawn, &known)
    }
}

/// Whether one of `texts` does, or all of them together.
fn say_a_token(texts: &[String], known: &[&str]) -> bool {
    let is_one = |text: &String| tokens::looks_like_one(text, known);
    // All the words of a chart in one would look like a key that nobody knows. So of these
    // only what's known counts.
    let mut all = String::new();
    let mut begins = Vec::new();
    for text in texts {
        begins.push(all.len());
        all.extend(text.chars().filter(|c| !c.is_whitespace()));
    }
    texts.iter().any(is_one)
        || is_one(&texts.join(" "))
        || known.iter().any(|one| !one.is_empty() && all.contains(one))
        || begins.iter().any(|at| tokens::begins_like_one(&all[*at..]))
}

/// What each `<text>` of `xml` says, put together from its parts. Words that stand elsewhere are each
/// by themselves. Those that only say what the drawing is aren't part of it.
fn written(xml: &Document<'_>) -> Vec<String> {
    let mut all: Vec<(Option<NodeId>, String)> = Vec::new();
    for part in xml.descendants().filter(|node| node.is_text()) {
        let is = |node: &xml::Node<'_, '_>, name: &str| node.tag_name().name() == name;
        if part
            .ancestors()
            .any(|node| is(&node, "title") || is(&node, "desc"))
        {
            continue;
        }
        let of = part.ancestors().filter(|node| is(node, "text")).last();
        let (of, said) = (of.map(|text| text.id()), part.text().unwrap_or_default());
        match all.last_mut() {
            Some((last, text)) if of.is_some() && *last == of => text.push_str(said),
            _ => all.push((of, said.to_owned())),
        }
    }
    all.into_iter().map(|(_, text)| as_copied(&text)).collect()
}

/// How often each letter is drawn.
#[derive(Default)]
struct Letters(HashMap<char, usize>);

impl Letters {
    fn adds(&mut self, glyph: &PositionedGlyph) {
        // The first of a font is what stands there for a letter that it hasn't got.
        if glyph.id.0 != 0 {
            for letter in glyph.text.chars() {
                *self.0.entry(letter).or_default() += 1;
            }
        }
    }

    /// Those of `texts` with a letter that isn't there as often as they say it.
    fn lacks(mut self, texts: &[String]) -> Vec<String> {
        let mut is_there = |letter: char| match self.0.get_mut(&letter) {
            Some(left @ 1..) => {
                *left -= 1;
                true
            }
            _ => false,
        };
        let lacks = texts.iter().filter(|text| {
            let letters = text.chars().filter(|letter| !letter.is_whitespace());
            // All of them, so the next text doesn't get what's left of this one.
            letters.filter(|letter| !is_there(*letter)).count() > 0
        });
        lacks.cloned().collect()
    }
}

fn collect(group: &Group, found: &mut Vec<(String, Rect)>, letters: &mut Letters) {
    for node in group.children() {
        match node {
            Node::Group(inside) => collect(inside, found, letters),
            Node::Text(text) => {
                let said: String = text.chunks().iter().map(|chunk| chunk.text()).collect();
                found.push((as_copied(&said), text.abs_bounding_box()));
                let glyphs = text
                    .layouted()
                    .iter()
                    .flat_map(|span| &span.positioned_glyphs);
                glyphs.for_each(|glyph| letters.adds(glyph));
            }
            Node::Path(_) | Node::Image(_) => {}
        }
    }
}

fn side_by_side(mut texts: Vec<(String, Rect)>) -> Vec<String> {
    texts.sort_by(|(_, a), (_, b)| a.left().total_cmp(&b.left()));
    let mut lines: Vec<(String, Rect)> = Vec::new();
    for (text, at) in texts {
        match lines.iter_mut().find(|(_, last)| touches(last, &at)) {
            Some((line, last)) => {
                line.push_str(text.trim());
                *last = at;
            }
            None => lines.push((text.trim().to_owned(), at)),
        }
    }
    lines.into_iter().map(|(line, _)| line).collect()
}

/// Whether `next` goes on where `last` ends, with less than a word's space between them.
fn touches(last: &Rect, next: &Rect) -> bool {
    let height = last.height().min(next.height());
    let shared = last.bottom().min(next.bottom()) - last.top().max(next.top());
    let gap = next.left() - last.right();
    shared > height / 2.0 && gap < height / 2.0 && gap > -height
}
