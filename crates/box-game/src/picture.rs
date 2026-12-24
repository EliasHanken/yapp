//! What a game draws: blocks and lines of text on eight layers, in a space that is always
//! 640 by 360. A game sends only the layers that changed, and [`Canvas`] keeps the rest.
//!
//! What comes from the box is a stranger's. [`Canvas`] takes nothing it can't draw, and
//! never more than its limits, whatever is sent.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, RandomState};

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation as _;
use yapp_domain::has_hidden_characters;

/// How wide and high every game is, in its own measure.
pub const WIDE: f32 = 640.0;
pub const HIGH: f32 = 360.0;

pub const LAYERS: usize = 8;
/// Most things on all layers together.
pub const MAX_ITEMS: usize = 3_000;
/// Longest text, in characters, and all of them together: measuring text is the dear part.
pub const MAX_TEXT_CHARS: usize = 200;
pub const MAX_ALL_CHARS: usize = 10_000;
/// How many times over the whole space may be painted. The items may be few and still too
/// much for a graphics card.
pub const MAX_COVERS: f32 = 32.0;
/// The sizes of text there are. What a game asks for, from 4 to 200, becomes the nearest.
pub const TEXT_SIZES: [f32; 18] = [
    8.0, 10.0, 12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 40.0, 48.0, 56.0, 64.0, 80.0, 96.0, 128.0,
    160.0, 200.0,
];
const SIZES_ASKED: std::ops::RangeInclusive<f32> = 4.0..=200.0;
/// How much different text a game may draw in all, each character counted once for each size
/// and for bold, as a square of that size. The app keeps a picture of every one of them for
/// as long as it runs, of about 16 bytes for each of these: 32 MB.
pub const MAX_LETTERS: f32 = 2_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    /// The part of it inside the space, if any.
    fn seen(self) -> Option<Area> {
        let all = [self.x, self.y, self.w, self.h];
        if !all.iter().all(|n| n.is_finite()) {
            return None;
        }
        let (left, top) = (self.x.max(0.0), self.y.max(0.0));
        let right = (self.x + self.w).min(WIDE);
        let bottom = (self.y + self.h).min(HIGH);
        let there = right > left && bottom > top;
        there.then_some(Area {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        })
    }

    /// The part of it that's no farther from the space than the space is large.
    fn near(self) -> Area {
        let (left, top) = (self.x.max(-WIDE), self.y.max(-HIGH));
        Area {
            x: left,
            y: top,
            w: (self.x + self.w).min(2.0 * WIDE) - left,
            h: (self.y + self.h).min(2.0 * HIGH) - top,
        }
    }
}

/// A colour of the person's own theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ink {
    Ink,
    Quiet,
    Paper,
    Raised,
    Edge,
    Accent,
    OnAccent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Colour {
    Theme(Ink),
    /// Red, green, blue and how solid, red in the highest byte.
    Rgba(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub at: Area,
    pub radius: f32,
    pub fill: Colour,
}

/// One line in the app's font.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Text {
    pub at: Area,
    pub size: f32,
    pub bold: bool,
    pub align: Align,
    pub colour: Colour,
    pub words: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Block(Block),
    Text(Text),
}

impl Item {
    /// This item as it can be drawn, or `None` if nothing of it would be seen or it makes no
    /// sense.
    fn checked(self) -> Option<Item> {
        match self {
            Item::Block(block) => {
                let at = block.at.seen()?;
                let radius = block.radius.is_finite().then_some(block.radius)?;
                // Rounding a block that is cut at the edge would round the wrong corners.
                let radius = if at == block.at { radius } else { 0.0 };
                let radius = radius.clamp(0.0, at.w.min(at.h) / 2.0);
                Some(Item::Block(Block {
                    at,
                    radius,
                    ..block
                }))
            }
            Item::Text(text) => {
                // Its box isn't cut at the edge: it says where the middle and the end are.
                text.at.seen()?;
                let fine = SIZES_ASKED.contains(&text.size)
                    && text.words.chars().count() <= MAX_TEXT_CHARS
                    && !text.words.trim().is_empty()
                    && is_line(&text.words);
                fine.then(|| {
                    Item::Text(Text {
                        at: text.at.near(),
                        size: nearest(text.size),
                        ..text
                    })
                })
            }
        }
    }

    /// How much of the space is painted for it.
    fn covers(&self) -> f32 {
        let painted = match self {
            Item::Block(Block { at, .. }) => at.w * at.h,
            // Not its box: characters can lie on top of each other.
            Item::Text(text) => self.chars() as f32 * text.size * text.size,
        };
        painted / (WIDE * HIGH)
    }

    fn chars(&self) -> usize {
        match self {
            Item::Block(_) => 0,
            Item::Text(text) => text.words.chars().count(),
        }
    }
}

fn nearest(size: f32) -> f32 {
    let far = |step: &f32| (step - size).abs();
    let sizes = TEXT_SIZES.into_iter();
    sizes
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap_or(16.0)
}

/// Text on one line that hides nothing.
pub(crate) fn is_line(text: &str) -> bool {
    !text.chars().any(char::is_control) && !has_hidden_characters(text)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// 0 to 7; a higher one lies on top.
    pub layer: u8,
    /// On top of what's there, instead of in its place.
    pub add: bool,
    pub items: Vec<Item>,
}

/// Everything a game has drawn.
#[derive(Debug, Default)]
pub struct Canvas {
    layers: [Layer; LAYERS],
    letters: Letters,
}

/// The game drew more different text than [`MAX_LETTERS`]. It has to end.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("too many different characters and sizes")]
pub struct TooManyLetters;

/// All the different characters that were ever drawn, by size and boldness.
#[derive(Debug, Default)]
struct Letters {
    /// Only their hashes, which a game can't foresee.
    seen: HashSet<u64>,
    chance: RandomState,
    room: f32,
}

impl Letters {
    fn add(&mut self, text: &Text) -> Result<(), TooManyLetters> {
        // As a person sees them: a flag is one picture and two characters.
        for letter in text.words.graphemes(true) {
            let one = (letter, text.size.to_bits(), text.bold);
            if self.seen.insert(self.chance.hash_one(one)) {
                self.room += letter.chars().count() as f32 * text.size * text.size;
            }
            if self.room > MAX_LETTERS {
                return Err(TooManyLetters);
            }
        }
        Ok(())
    }
}

/// One layer, and what is on it added up: counting it again for each change would let a
/// small message ask for a lot of work.
#[derive(Debug, Default)]
struct Layer {
    items: Vec<Item>,
    chars: usize,
    covers: f32,
}

impl Canvas {
    /// Take everything off it. What was drawn before still counts for [`MAX_LETTERS`].
    pub fn clear(&mut self) {
        self.layers = Default::default();
    }

    /// Put `changes` on it, and return how many items were left out.
    pub fn change(&mut self, changes: Vec<Change>) -> Result<usize, TooManyLetters> {
        let mut left_out = 0;
        for Change { layer, add, items } in changes {
            let at = usize::from(layer);
            if at >= LAYERS {
                left_out += items.len();
                continue;
            }
            if !add {
                self.layers[at] = Layer::default();
            }
            for item in items {
                let fits = item.checked().filter(|item| self.has_room(item));
                let Some(item) = fits else {
                    left_out += 1;
                    continue;
                };
                if let Item::Text(text) = &item {
                    self.letters.add(text)?;
                }
                self.layers[at].add(item);
            }
        }
        Ok(left_out)
    }

    fn has_room(&self, item: &Item) -> bool {
        let all = self.layers.iter();
        let items: usize = all.clone().map(|layer| layer.items.len()).sum();
        let chars: usize = all.clone().map(|layer| layer.chars).sum();
        let covers: f32 = all.map(|layer| layer.covers).sum();
        items < MAX_ITEMS
            && chars + item.chars() <= MAX_ALL_CHARS
            && covers + item.covers() <= MAX_COVERS
    }

    /// What's on it, from the lowest to the highest.
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.layers.iter().flat_map(|layer| &layer.items)
    }
}

impl Layer {
    fn add(&mut self, item: Item) {
        self.chars += item.chars();
        self.covers += item.covers();
        self.items.push(item);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn block(x: f32, y: f32, w: f32, h: f32) -> Item {
        Item::Block(Block {
            at: Area { x, y, w, h },
            radius: 0.0,
            fill: Colour::Theme(Ink::Ink),
        })
    }

    fn text(words: &str) -> Item {
        Item::Text(Text {
            at: Area {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 20.0,
            },
            size: 16.0,
            bold: false,
            align: Align::Start,
            colour: Colour::Rgba(0xff00_00ff),
            words: words.into(),
        })
    }

    fn sized(words: &str, size: f32) -> Item {
        let Item::Text(plain) = text(words) else {
            unreachable!()
        };
        Item::Text(Text { size, ..plain })
    }

    fn texts(canvas: &Canvas) -> Vec<&Text> {
        let texts = canvas.items().filter_map(|item| match item {
            Item::Text(text) => Some(text),
            Item::Block(_) => None,
        });
        texts.collect()
    }

    fn change(layer: u8, add: bool, items: Vec<Item>) -> Vec<Change> {
        vec![Change { layer, add, items }]
    }

    #[test]
    fn only_the_layer_that_changed_changes() {
        let mut canvas = Canvas::default();
        canvas
            .change(change(1, false, vec![text("above")]))
            .unwrap();
        canvas
            .change(change(0, false, vec![block(0.0, 0.0, 9.0, 9.0)]))
            .unwrap();
        canvas
            .change(change(0, true, vec![block(0.0, 0.0, 8.0, 8.0)]))
            .unwrap();
        let all: Vec<_> = canvas.items().cloned().collect();
        let below = [block(0.0, 0.0, 9.0, 9.0), block(0.0, 0.0, 8.0, 8.0)];
        assert_eq!(all, [&below[..], &[text("above")]].concat());

        canvas.change(change(0, false, vec![])).unwrap();
        assert_eq!(canvas.items().count(), 1);
    }

    #[test]
    fn what_makes_no_sense_or_isnt_seen_is_left_out() {
        let odd = vec![
            block(f32::NAN, 0.0, 1.0, 1.0),
            block(0.0, 0.0, f32::INFINITY, 1.0),
            block(f32::MAX, 0.0, f32::MAX, 1.0),
            block(0.0, 0.0, -5.0, 5.0),
            block(700.0, 0.0, 5.0, 5.0),
            text(""),
            text("two\nlines"),
            text("hid\u{202e}den"),
            text(&"a".repeat(MAX_TEXT_CHARS + 1)),
        ];
        let mut canvas = Canvas::default();
        assert_eq!(canvas.change(change(0, false, odd.clone())), Ok(odd.len()));
        assert_eq!(
            canvas.change(change(8, false, vec![text("no layer")])),
            Ok(1)
        );
        assert_eq!(canvas.items().count(), 0);

        for size in [f32::NAN, 3.9, 200.1, -16.0, f32::INFINITY] {
            let odd = change(0, false, vec![sized("a", size)]);
            assert_eq!(canvas.change(odd), Ok(1), "{size}");
        }
    }

    #[test]
    fn a_block_over_the_edge_is_cut_there() {
        let mut canvas = Canvas::default();
        canvas
            .change(change(0, false, vec![block(-10.0, 350.0, 20.0, 1e9)]))
            .unwrap();
        let cut = block(0.0, 350.0, 10.0, 10.0);
        assert_eq!(canvas.items().collect::<Vec<_>>(), [&cut]);
    }

    /// What a change costs depends on that change, not on all that is drawn already.
    #[test]
    fn a_full_canvas_doesnt_make_small_changes_dear() {
        let mut canvas = Canvas::default();
        canvas
            .change(change(0, false, vec![block(0.0, 0.0, 1.0, 1.0); MAX_ITEMS]))
            .unwrap();
        let empty = change(1, true, vec![]).remove(0);
        let began = std::time::Instant::now();
        canvas.change(vec![empty; 80_000]).unwrap();
        // Milliseconds. Counting everything for each of them takes many seconds.
        assert!(began.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(canvas.items().count(), MAX_ITEMS);
    }

    #[test]
    fn there_is_an_end_to_how_much_it_holds() {
        let small = |n| vec![block(0.0, 0.0, 1.0, 1.0); n];
        let mut canvas = Canvas::default();
        assert_eq!(canvas.change(change(0, false, small(MAX_ITEMS))), Ok(0));
        assert_eq!(canvas.change(change(1, true, small(5))), Ok(5));
        // Room is counted after the layer was cleared.
        assert_eq!(canvas.change(change(0, false, small(MAX_ITEMS))), Ok(0));

        let mut canvas = Canvas::default();
        let long = vec![text(&"a".repeat(MAX_TEXT_CHARS)); 60];
        assert_eq!(canvas.change(change(0, false, long)), Ok(10));

        let mut canvas = Canvas::default();
        let whole = vec![block(0.0, 0.0, WIDE, HIGH); 40];
        assert_eq!(canvas.change(change(0, false, whole)), Ok(8));
    }

    #[test]
    fn text_comes_in_a_few_sizes() {
        let asked = [4.0, 16.0, 17.9, 18.1, 199.0].map(|size| sized("a", size));
        let mut canvas = Canvas::default();
        canvas.change(change(0, false, asked.to_vec())).unwrap();
        let drawn: Vec<f32> = texts(&canvas).iter().map(|text| text.size).collect();
        assert_eq!(drawn, [8.0, 16.0, 16.0, 20.0, 200.0]);
    }

    #[test]
    fn a_texts_box_is_near_the_space_and_keeps_its_middle() {
        let within = |at: Area| {
            let Item::Text(plain) = text("a") else {
                unreachable!()
            };
            let mut canvas = Canvas::default();
            let one = vec![Item::Text(Text { at, ..plain })];
            canvas.change(change(0, false, one)).unwrap();
            texts(&canvas)[0].at
        };
        let area = |x, y, w, h| Area { x, y, w, h };
        // Coming in from the left: as it is.
        let half = area(-50.0, 10.0, 100.0, 20.0);
        assert_eq!(within(half), half);
        let huge = within(area(-1e30, -1e30, 2e30, 2e30));
        assert_eq!(huge, area(-WIDE, -HIGH, 3.0 * WIDE, 3.0 * HIGH));
    }

    #[test]
    fn text_counts_for_what_it_covers() {
        // Each covers a little over half of what may be, wherever its characters lie.
        let large = vec![sized(&"a".repeat(100), 200.0); 3];
        let mut canvas = Canvas::default();
        assert_eq!(canvas.change(change(0, false, large)), Ok(2));
    }

    #[test]
    fn there_is_an_end_to_how_many_different_characters_a_game_draws() {
        // One at a time, so there's never much on it.
        let draw = |canvas: &mut Canvas, letter: char, size| {
            let one = change(0, false, vec![sized(&letter.to_string(), size)]);
            canvas.change(one).map(|_| ())
        };
        let chinese = |n: u32| char::from_u32(0x4e00 + n).unwrap();
        let mut canvas = Canvas::default();
        for n in 0..50 {
            assert_eq!(draw(&mut canvas, chinese(n), 200.0), Ok(()));
        }
        // The same ones again are nothing new, in a size that becomes the same too.
        for n in 0..50 {
            assert_eq!(draw(&mut canvas, chinese(n), 199.0), Ok(()));
        }
        assert_eq!(draw(&mut canvas, 'a', 8.0), Err(TooManyLetters));
        // Playing again gives no new room, and takes none away.
        canvas.clear();
        assert_eq!(canvas.items().count(), 0);
        assert_eq!(draw(&mut canvas, 'b', 8.0), Err(TooManyLetters));

        // Enough for a game with a lot to read, in Chinese as well.
        let mut canvas = Canvas::default();
        for n in 0..3_000 {
            assert_eq!(draw(&mut canvas, chinese(n), 20.0), Ok(()));
        }
    }

    #[test]
    fn a_flag_is_a_character_of_its_own() {
        // Two characters each, and only 26 different ones of those.
        let part = |n: u32| char::from_u32(0x1f1e6 + n).unwrap();
        let flags = (0..26).flat_map(|a| (0..26).map(move |b| [part(a), part(b)]));
        let mut canvas = Canvas::default();
        let mut drawn = flags.map(|flag| {
            let flag = sized(&String::from_iter(flag), 200.0);
            canvas.change(change(0, false, vec![flag]))
        });
        assert_eq!(drawn.position(|gave| gave.is_err()), Some(25));
    }
}
