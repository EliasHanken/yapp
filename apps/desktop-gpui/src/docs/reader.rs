//! A doc as it reads: its blocks ([`markdown`]) drawn in a column of a comfortable width.
//! Its words can be selected, a block or a cell at a time, and its links pressed; whoever shows it
//! hears both ([`Heard`]).

use std::borrow::Cow;
use std::ops::{Deref, Range};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{DocPictureId, SearchWords};

use super::cells;
use super::changes;
use super::in_place::Places;
use super::markdown::{Kind, Mark};
use super::nameable::Nameable;
use super::pictures::DocPictures;
use super::said::{self, Change, Said, Words};
use super::table::Side;
use super::under::{Under, name_at};
use crate::message_body::code_box;
use crate::panels::soft_ends;
use crate::rich_text::{Edit, RichColors};
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::shell::input_colors;
use crate::theme::Theme;
use crate::ui::check_box::check_box;

/// How wide the lines get.
pub(crate) const COLUMN: f32 = 680.0;
/// The room for an item's mark, and how much further in each list stands.
const MARK_WIDTH: f32 = 22.0;
/// How wide a table's column gets before its words go on below.
const CELL_WIDTH: f32 = 280.0;
/// How many blocks someone may put in at once, for those after them to be known again.
const MOST_AHEAD: usize = 40;
/// How far an arrow key moves a table that's wider than the page.
const TABLE_STEP: f32 = 80.0;
/// The bar beside what changed, and beside the change that was gone to.
const BAR: f32 = 3.0;
const BAR_HERE: f32 = 5.0;
/// How far out from the words it begins. Whoever shows changes leaves room for it.
const BAR_OUT: f32 = 20.0;

/// A text of a doc that's selected by itself: its block, and its cell in that. What's not a
/// table has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    block: usize,
    cell: usize,
}

/// What the pointer did to a doc.
pub(crate) enum Heard {
    /// Selected in this text.
    Select(Place, SelectEvent),
    /// Pressed a link: its text and its address.
    Link(SharedString, SharedString),
    /// Pressed somebody's name (`@ada`), whose bottom left is there.
    Name(SharedString, Point<Pixels>),
    /// Pressed the right button here: [`Reader::pressed_right`].
    Right(Pressed),
}

/// Where the right button went down: on a text, with the letter if it was on one, or only
/// somewhere on a block.
pub(crate) struct Pressed {
    block: usize,
    text: Option<(usize, Option<usize>)>,
}

/// What a right-click in a doc that's read is about.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ReadSpot {
    pub under: Under,
    /// Where its block is in the Markdown.
    pub source: Range<usize>,
    /// The start of its line in that.
    pub line: usize,
}

pub(crate) type OnHeard = Rc<dyn Fn(Heard, &mut Window, &mut App)>;

/// A block as it's drawn.
#[derive(Clone)]
struct Shown {
    said: Said,
    /// How far a table is moved sideways.
    scroll: ScrollHandle,
}

impl Deref for Shown {
    type Target = Said;

    fn deref(&self) -> &Said {
        &self.said
    }
}

struct Selected {
    at: Place,
    /// Where it began, and where it is now.
    from: usize,
    to: usize,
    dragging: bool,
}

impl Selected {
    fn range(&self) -> Range<usize> {
        self.from.min(self.to)..self.from.max(self.to)
    }
}

/// A doc's text, read once, with what's selected of it.
pub(crate) struct Reader {
    blocks: Vec<Shown>,
    selected: Option<Selected>,
    places: Places,
    /// The first block of each change, where two versions are compared.
    changes: Vec<usize>,
    /// Which of them was gone to.
    at_change: Option<usize>,
    /// Where the right button went down, until the menu for it is asked for.
    pressed: Option<Pressed>,
}

impl Reader {
    pub(crate) fn new(markdown: &str) -> Reader {
        Reader::of(said::read(markdown))
    }

    /// Of blocks that were read before, elsewhere.
    pub(super) fn of(blocks: Vec<Said>) -> Reader {
        let shown = |said| Shown {
            said,
            scroll: ScrollHandle::new(),
        };
        Reader {
            changes: changes::starts(&blocks),
            blocks: blocks.into_iter().map(shown).collect(),
            at_change: None,
            selected: None,
            places: Places::default(),
            pressed: None,
        }
    }

    /// It's in a page that scrolls with `scroll`, where what's read stays in its place when
    /// the text changes ([`Self::rewrite`]).
    pub(crate) fn scrolls_with(self, scroll: ScrollHandle) -> Reader {
        self.places.scrolls_with(scroll);
        self
    }

    /// The text is `markdown` now. What's selected stays, unless its block changed, and so
    /// does how far a table is moved.
    pub(crate) fn rewrite(&mut self, markdown: &str) {
        let mut new = Reader::new(markdown).blocks;
        let stays = where_they_are(&self.blocks, &new);
        let now = |ix: usize| stays.get(ix).copied().flatten();
        self.places.change(now);
        for (ix, block) in self.blocks.drain(..).enumerate() {
            if let Some(ix) = now(ix) {
                new[ix].scroll = block.scroll;
            }
        }
        (self.blocks, self.pressed) = (new, None);
        self.selected = self.selected.take().and_then(|s| {
            let block = now(s.at.block)?;
            let at = Place { block, ..s.at };
            Some(Selected { at, ..s })
        });
    }

    /// Have the words at `at` in the Markdown in view, and select them. They were found there by
    /// `looked_for`; where only their address or their markup says them, it's their block.
    pub(super) fn show_words(
        &mut self,
        at: Range<usize>,
        looked_for: &SearchWords,
        markdown: &str,
    ) {
        let after = self.blocks.partition_point(|b| b.source.start <= at.start);
        let Some(ix) = after.checked_sub(1) else {
            return;
        };
        let block = &self.blocks[ix];
        self.places.show(ix);
        let texts = block.texts.iter().enumerate();
        let mut shown = texts.flat_map(|(cell, words)| {
            let found = looked_for.places(&words.text).into_iter();
            found.map(move |found| (cell, found.at))
        });
        // As many stand before it in what shows as do in the Markdown.
        let before = markdown.get(block.source.start..at.start);
        let before = looked_for.places(before.unwrap_or_default());
        let last = shown.clone().last();
        if let Some((cell, found)) = shown.nth(before.len()).or(last) {
            let place = Place { block: ix, cell };
            self.select(place, SelectEvent::Select(found));
        }
    }

    /// How many changes it shows, and which of them was gone to.
    pub(super) fn changes(&self) -> (usize, Option<usize>) {
        (self.changes.len(), self.at_change)
    }

    /// Go to change `nth`, and have it drawn in view.
    pub(super) fn go_to_change(&mut self, nth: usize) {
        if let Some(block) = self.changes.get(nth) {
            self.at_change = Some(nth);
            self.places.show(*block);
        }
    }

    /// The change that was gone to, as it's read out.
    pub(super) fn change_in_words(&self) -> Option<SharedString> {
        let block = self.blocks.get(*self.changes.get(self.at_change?)?)?;
        let words = block.texts.iter().map(Words::spoken);
        let words = words.filter(|words| !words.is_empty()).map(String::from);
        let note = block.change.as_ref().and_then(|c| c.note.clone());
        let all: Vec<String> = words.chain(note.map(String::from)).collect();
        Some(all.join(". ").into())
    }

    /// Whether the block at `ix` is of the change that was gone to.
    fn is_at_change(&self, ix: usize) -> bool {
        let Some(at) = self.at_change else {
            return false;
        };
        let next = self.changes.get(at + 1).copied().unwrap_or(usize::MAX);
        (self.changes[at]..next).contains(&ix)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The pictures it names.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = DocPictureId> {
        self.blocks.iter().filter_map(|b| match b.kind {
            Kind::Picture(id) => Some(id),
            _ => None,
        })
    }

    /// The pointer did `event` in the text at `place`.
    pub(crate) fn select(&mut self, place: Place, event: SelectEvent) {
        let at = |from, to, dragging| {
            Some(Selected {
                at: place,
                from,
                to,
                dragging,
            })
        };
        match event {
            SelectEvent::Start(from) => self.selected = at(from, from, true),
            SelectEvent::Select(range) => self.selected = at(range.start, range.end, false),
            SelectEvent::Extend(to) => {
                if let Some(s) = self.selected.as_mut().filter(|s| s.at == place) {
                    s.to = to;
                }
            }
            SelectEvent::Finish => {
                if let Some(s) = &mut self.selected {
                    s.dragging = false;
                }
            }
        }
    }

    /// The right button went down there. A text is heard before the block it's in.
    pub(crate) fn pressed_right(&mut self, pressed: Pressed) {
        self.pressed.get_or_insert(pressed);
    }

    /// What that was about, once.
    pub(crate) fn right_spot(&mut self) -> Option<ReadSpot> {
        let pressed = self.pressed.take()?;
        let block = self.blocks.get(pressed.block)?;
        let source = block.source.clone();
        let mut spot = ReadSpot {
            line: source.start,
            source,
            under: Under::default(),
        };
        match block.kind {
            Kind::Picture(id) => {
                let shows = block.texts.first().map(|own| own.text.clone());
                spot.under.picture = Some((id, shows.unwrap_or_default()));
            }
            Kind::Item {
                mark: Mark::Tick(done),
                ..
            } => spot.under.task = Some((spot.line, done)),
            _ => {}
        }
        let Some((cell, letter)) = pressed.text else {
            return Some(spot);
        };
        if block.kind == Kind::Table {
            spot.under.cell = Some(cells::nth(spot.line, block.columns.len(), cell));
        }
        let words = block.texts.get(cell)?;
        if let Some(letter) = letter.filter(|_| block.kind != Kind::Code) {
            spot.under.link = words.link_at(letter);
            spot.under.name = name_at(&words.text, letter);
        }
        Some(spot)
    }

    /// The selected words, if any are. Without those that went, unless it's only them.
    pub(crate) fn selection(&self) -> Option<Cow<'_, str>> {
        let s = self.selected.as_ref()?;
        let texts = &self.blocks.get(s.at.block)?.texts;
        let (words, range) = (texts.get(s.at.cell)?, s.range());
        let is_there = !words.text.get(range.clone())?.is_empty();
        is_there.then(|| words.as_it_is(range))
    }

    /// With the names of `people` as mentions.
    pub(crate) fn render(
        &self,
        pictures: &DocPictures,
        people: &Nameable,
        t: &Theme,
        on: &OnHeard,
    ) -> Div {
        let blocks = self.blocks.iter().enumerate();
        let blocks = blocks.map(|(ix, block)| {
            let (on, own) = (
                on.clone(),
                self.render_block(ix, block, pictures, people, t, on),
            );
            let pressed = move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let pressed = Pressed {
                    block: ix,
                    text: None,
                };
                on(Heard::Right(pressed), window, cx)
            };
            let around = div().on_mouse_down(MouseButton::Right, pressed);
            let around = match &block.change {
                Some(change) => self.beside_change(ix, block, change, around.child(own), t),
                None => around.child(own),
            };
            around.into_any_element()
        });
        div()
            .w_full()
            .max_w(px(COLUMN))
            .flex()
            .flex_col()
            // A little more air than a message has: this is read, not skimmed.
            .line_height(gpui::relative(1.6))
            .child(self.places.hold(blocks.collect()))
    }

    /// A block that changed: a bar stands beside it, and under it what its words can't show.
    fn beside_change(
        &self,
        ix: usize,
        block: &Shown,
        change: &Change,
        around: Div,
        t: &Theme,
    ) -> Div {
        let c = t.colors;
        let (wide, out) = match self.is_at_change(ix) {
            true => (BAR_HERE, BAR_OUT + 1.0),
            false => (BAR, BAR_OUT),
        };
        let in_list = match block.kind {
            Kind::Item { depth, .. } => MARK_WIDTH * (depth + 1) as f32,
            _ => 0.0,
        };
        let note = change.note.clone().map(|note| {
            div()
                .id(("doc-change-note", ix))
                .role(Role::Note)
                .aria_label(note.clone())
                .pl(px(in_list))
                .pb(px(2.0))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(note)
        });
        let over = match block.kind {
            Kind::Heading(level) if ix > 0 => Theme::space(heading_look(level, t).1),
            _ => px(0.0),
        };
        let bar = div()
            .debug_selector(move || format!("doc-change-{ix}"))
            .absolute()
            .left(px(-out))
            .top(over + px(3.0))
            .bottom(px(3.0))
            .w(px(wide))
            .rounded(px(2.0))
            .bg(c.accent);
        around.relative().child(bar).children(note)
    }

    /// Whether the item at `ix` comes after one of another list: points after numbers, say.
    fn starts_a_list(&self, ix: usize) -> bool {
        let outer = |b: &&Shown| matches!(b.kind, Kind::Item { depth: 0, .. });
        let alike = |a: Kind, b: Kind| match (a, b) {
            (Kind::Item { mark: a, .. }, Kind::Item { mark: b, .. }) => {
                std::mem::discriminant(&a) == std::mem::discriminant(&b)
            }
            _ => false,
        };
        let is_item = |b: &Shown| matches!(b.kind, Kind::Item { .. });
        let (before, here) = self.blocks.split_at(ix);
        let list = before.iter().rev().take_while(|b| is_item(b));
        let last_outer = list.into_iter().find(outer);
        match (last_outer, here.first().filter(outer)) {
            (Some(last), Some(here)) => !alike(last.kind, here.kind),
            _ => false,
        }
    }

    /// The words at `place`, to select and with links to press.
    fn render_words(
        &self,
        place: Place,
        words: &Words,
        ink: Hsla,
        people: &Nameable,
        t: &Theme,
        on: &OnHeard,
    ) -> SelectableText {
        let (select, link, name, right) = (on.clone(), on.clone(), on.clone(), on.clone());
        let named = match self.blocks[place.block].kind {
            Kind::Code => Vec::new(),
            _ => people.pills_in(&words.text, &words.segments),
        };
        let here = self.selected.as_ref().filter(|s| s.at == place);
        let texts = &self.blocks[place.block].texts;
        let first_edited = || texts.iter().position(|words| !words.edits.is_empty());
        let shows = self.places.is_to_show(place.block);
        let edit = words
            .edits
            .first()
            .filter(|_| first_edited() == Some(place.cell));
        // What's gone to of a block that's to be in view: its first change, or what's selected.
        let part = match edit {
            Some((range, _)) => Some(range.clone()),
            None => here.map(Selected::range),
        };
        SelectableText::new(words.text.clone(), ink, move |event, window, cx| {
            select(Heard::Select(place, event), window, cx)
        })
        .highlight(here.map(Selected::range), input_colors(t).selection)
        .drag_active(here.is_some_and(|s| s.dragging))
        .formatted(words.segments.clone(), RichColors::of(t, ink))
        .edited(words.edits.clone(), t)
        .showing(part.filter(|_| shows))
        .mentions(named, t)
        .on_mention(move |who, at, window, cx| name(Heard::Name(who, at), window, cx))
        .on_link(move |text, address, window, cx| link(Heard::Link(text, address), window, cx))
        .on_right(move |letter, window, cx| {
            let pressed = Pressed {
                block: place.block,
                text: Some((place.cell, letter)),
            };
            right(Heard::Right(pressed), window, cx)
        })
    }

    /// A table, as wide as its words need. One wider than the page moves sideways by itself:
    /// by the wheel, by a trackpad, and by the arrow keys once Tab came to it.
    fn render_table(
        &self,
        ix: usize,
        block: &Shown,
        people: &Nameable,
        t: &Theme,
        on: &OnHeard,
    ) -> AnyElement {
        let c = t.colors;
        let width = block.columns.len();
        let rows = block.texts.len() / width.max(1);
        let cells = block.texts.iter().enumerate().map(|(cell, words)| {
            let (row, column) = (cell / width, cell % width);
            let names = row == 0;
            let name = match (&block.texts[column].text, words.spoken()) {
                (named, text) if names || named.is_empty() => text,
                (named, text) => format!("{named}: {text}").into(),
            };
            let role = match names {
                true => Role::ColumnHeader,
                false => Role::Cell,
            };
            let on_cell = on.clone();
            div()
                .id(("doc-cell", cell))
                // Also beside its words.
                .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                    let pressed = Pressed {
                        block: ix,
                        text: Some((cell, None)),
                    };
                    on_cell(Heard::Right(pressed), window, cx)
                })
                .debug_selector(move || format!("doc-cell-{ix}-{cell}"))
                .role(role)
                .aria_label(name)
                .aria_row_index(row)
                .aria_column_index(column)
                .flex()
                .map(|d| match block.columns[column] {
                    Side::Left => d,
                    Side::Middle => d.justify_center(),
                    Side::Right => d.justify_end(),
                })
                .px(Theme::space(3))
                .py(px(6.0))
                .border_color(c.line)
                .when(row > 0, |d| d.border_t_1())
                .when(column > 0, |d| d.border_l_1())
                .when(names, |d| d.bg(c.hover).font_weight(FontWeight::SEMIBOLD))
                .child(
                    div().max_w(px(CELL_WIDTH)).child(
                        self.render_words(Place { block: ix, cell }, words, c.text, people, t, on)
                            .hugging(),
                    ),
                )
        });
        let is_wide = is_wide(&block.scroll);
        let scroll = block.scroll.clone();
        let table = div()
            .id(("doc-block", ix))
            .debug_selector(move || format!("doc-table-{ix}"))
            .role(Role::Table)
            .aria_label("Table")
            .aria_row_count(rows)
            .aria_column_count(width)
            .when(is_wide, |d| d.focusable().tab_stop(true))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let step = match event.keystroke.key.as_str() {
                    "left" => TABLE_STEP,
                    "right" => -TABLE_STEP,
                    _ => return,
                };
                let mut at = scroll.offset();
                at.x = (at.x + px(step)).clamp(-scroll.max_offset().x, px(0.0));
                scroll.set_offset(at);
                window.refresh();
                cx.stop_propagation();
            })
            .max_w_full()
            .flex()
            .overflow_x_scroll()
            // The wheel over it still moves the page; with Shift it moves the table.
            .restrict_scroll_to_axis()
            .track_scroll(&block.scroll)
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(
                div()
                    .flex_none()
                    .grid()
                    .grid_cols_max_content(u16::try_from(width).unwrap_or(u16::MAX))
                    .children(cells),
            );
        div()
            .my(Theme::space(2))
            .flex()
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .child(table)
                    .child(soft_ends(&block.scroll, t)),
            )
            .into_any_element()
    }

    fn render_block(
        &self,
        ix: usize,
        block: &Shown,
        pictures: &DocPictures,
        people: &Nameable,
        t: &Theme,
        on: &OnHeard,
    ) -> AnyElement {
        let c = t.colors;
        let ink = match block.kind {
            Kind::Quote
            | Kind::Item {
                mark: Mark::Tick(true),
                ..
            } => c.soft,
            _ => c.text,
        };
        if block.kind == Kind::Table {
            return self.render_table(ix, block, people, t, on);
        }
        let Some(own) = block.texts.first() else {
            return div().into_any_element();
        };
        if let Kind::Picture(id) = block.kind {
            let is_gone = matches!(&block.change, Some(c) if c.all == Some(Edit::Removed));
            let drawn = pictures.render(ix, id, &own.text, t);
            return match is_gone {
                true => div().opacity(0.5).child(drawn).into_any_element(),
                false => drawn,
            };
        }
        let text = self.render_words(Place { block: ix, cell: 0 }, own, ink, people, t, on);
        let named = |role: Role, name: SharedString| {
            let selector = name.clone();
            div()
                .id(("doc-block", ix))
                .debug_selector(move || format!("doc-block: {selector}"))
                .role(role)
                .aria_label(name)
        };
        let words = own.spoken();
        match block.kind {
            Kind::Heading(level) => {
                let (size, over) = heading_look(level, t);
                named(Role::Heading, words)
                    .when(ix > 0, |d| d.mt(Theme::space(over)))
                    .mb(Theme::space(1))
                    .text_size(px(size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text)
                    .into_any_element()
            }
            Kind::Item { depth, mark } => {
                let (name, sign) = match mark {
                    Mark::Point => (words, div().child("•").into_any_element()),
                    Mark::Number(n) => (
                        format!("{n}. {words}").into(),
                        div().child(format!("{n}.")).into_any_element(),
                    ),
                    Mark::Tick(ticked) => (
                        match ticked {
                            true => format!("Done: {words}").into(),
                            false => format!("Not done: {words}").into(),
                        },
                        div()
                            .pt(px(3.0))
                            .child(check_box(t, ticked))
                            .into_any_element(),
                    ),
                };
                named(Role::ListItem, name)
                    .when(self.starts_a_list(ix), |d| d.mt(Theme::space(2)))
                    .pl(px(MARK_WIDTH * depth as f32))
                    .py(px(1.0))
                    .flex()
                    .items_start()
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(MARK_WIDTH))
                            .pr(px(4.0))
                            .text_color(c.muted)
                            .child(sign),
                    )
                    .child(div().flex_1().min_w_0().child(text))
                    .into_any_element()
            }
            Kind::Quote => named(Role::Blockquote, words)
                .my(Theme::space(2))
                .pl(Theme::space(3))
                .border_l_2()
                .border_color(c.line)
                .child(text)
                .into_any_element(),
            Kind::Code => {
                let (code, language) = (
                    own.as_it_is(0..own.text.len()).into_owned(),
                    block.language.clone(),
                );
                let around = match &block.change {
                    // Nothing else says what of it is new.
                    Some(_) => named(Role::Group, format!("Code. {words}").into()),
                    None => div().id(("doc-block", ix)),
                };
                around
                    .my(Theme::space(1))
                    .child(code_box(text, code, language, (usize::MAX, ix), t))
                    .into_any_element()
            }
            // Tables and pictures are drawn above.
            Kind::Line | Kind::Table | Kind::Picture(_) => div()
                .my(Theme::space(4))
                .h(px(1.0))
                .bg(c.line)
                .into_any_element(),
            Kind::Paragraph | Kind::AsWritten => named(Role::Paragraph, words)
                .py(Theme::space(1))
                .child(text)
                .into_any_element(),
        }
    }
}

/// Where each of `old` is among `new`, in the same order; `None` for one that isn't.
fn where_they_are(old: &[Shown], new: &[Shown]) -> Vec<Option<usize>> {
    let same = |(a, b): &(&Shown, &Shown)| a.says_the_same(b);
    let before = old.iter().zip(new).take_while(same).count();
    let room = old.len().min(new.len()) - before;
    let back = old.iter().rev().zip(new.iter().rev());
    let after = back.take(room).take_while(same).count();
    let mut from = before;
    let between = old[before..old.len() - after].iter().map(|block| {
        let rest = new[from..new.len() - after].iter();
        let ahead = rest.take(MOST_AHEAD).position(|b| b.says_the_same(block))?;
        from += ahead + 1;
        Some(from - 1)
    });
    let mut all: Vec<Option<usize>> = (0..before).map(Some).collect();
    all.extend(between);
    all.extend((new.len() - after..new.len()).map(Some));
    all
}

/// Whether it's wider than the page: known once it's been laid out.
fn is_wide(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().x > px(1.0)
}

/// How large a heading is, and the step of space over it.
fn heading_look(level: u8, t: &Theme) -> (f32, u8) {
    match level {
        // The page's name.
        0 => (t.size.title + 9.0, 5),
        1 => (t.size.title + 5.0, 5),
        2 => (t.size.title + 1.0, 5),
        _ => (t.size.body + 0.5, 4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(block: usize) -> Place {
        Place { block, cell: 0 }
    }

    #[test]
    fn whats_selected_is_what_shows_without_its_markup() {
        let mut reader = Reader::new("# Join\n\nThe address is `mc.example:25565`");
        assert_eq!(reader.selection().as_deref(), None);
        reader.select(text(1), SelectEvent::Start(15));
        assert_eq!(
            reader.selection().as_deref(),
            None,
            "a click selects nothing"
        );
        reader.select(text(1), SelectEvent::Extend(30));
        reader.select(text(0), SelectEvent::Extend(2));
        reader.select(text(1), SelectEvent::Finish);
        assert_eq!(reader.selection().as_deref(), Some("mc.example:2556"));
        reader.select(text(0), SelectEvent::Select(0..4));
        assert_eq!(reader.selection().as_deref(), Some("Join"));
    }

    #[test]
    fn whats_copied_of_changes_leaves_out_what_went() {
        let (old, new) = ("Bring 2 friends.\n\nOld.", "Bring 4 friends.");
        let mut reader = Reader::of(changes::compare(("A", old), ("A", new)).blocks);
        reader.select(text(1), SelectEvent::Select(0..18));
        assert_eq!(reader.selection().as_deref(), Some("Bring 4 friends."));
        reader.select(text(2), SelectEvent::Select(0..4));
        assert_eq!(
            reader.selection().as_deref(),
            Some("Old."),
            "all of it went"
        );
    }

    #[test]
    fn a_cell_is_selected_by_itself() {
        let mut reader = Reader::new("|Boss|Tries|\n|--|--|\n|**Zul**|12|");
        reader.select(Place { block: 0, cell: 2 }, SelectEvent::Start(0));
        reader.select(Place { block: 0, cell: 3 }, SelectEvent::Extend(2));
        assert_eq!(
            reader.selection().as_deref(),
            None,
            "not from one to another"
        );
        reader.select(Place { block: 0, cell: 2 }, SelectEvent::Extend(3));
        assert_eq!(reader.selection().as_deref(), Some("Zul"));
    }

    #[test]
    fn whats_selected_stays_while_others_write_around_it() {
        let mut reader = Reader::new("# One\n\ntwo\n\nthree");
        reader.select(text(1), SelectEvent::Select(0..3));
        reader.rewrite("new\n\n# One\n\ntwo\n\nthree\n\nfour");
        assert_eq!(
            reader.selection().as_deref(),
            Some("two"),
            "new on both ends"
        );
        reader.rewrite("new\n\nand more\n\n# One\n\ntwo\n\nthree!");
        assert_eq!(reader.selection().as_deref(), Some("two"));
        reader.rewrite("new\n\nand more\n\n# One\n\ntoo\n\nthree!");
        assert_eq!(reader.selection().as_deref(), None);
        reader.rewrite("");
        assert!(reader.is_empty());
    }

    #[test]
    fn a_list_of_another_kind_stands_a_little_apart() {
        let reader = Reader::new("1. a\n2. b\n   - in b\n\n- [ ] c\n- [x] d\n\nwords\n\n- e");
        let starts: Vec<usize> = (0..reader.blocks.len())
            .filter(|ix| reader.starts_a_list(*ix))
            .collect();
        assert_eq!(starts, [3], "c, after the numbers");
    }

    #[test]
    fn a_picture_from_elsewhere_stays_the_text_it_is() {
        let line = "![a](https://a.example/a.png)";
        let reader = Reader::new(line);
        assert_eq!(reader.blocks[0].texts[0].text, line);
        assert_eq!(reader.pictures().count(), 0, "nothing is asked for");
    }

    #[test]
    fn markup_in_code_is_left_alone() {
        let reader = Reader::new("```\n**not bold**\n```");
        assert_eq!(reader.blocks[0].texts[0].text, "**not bold**");
    }
}
