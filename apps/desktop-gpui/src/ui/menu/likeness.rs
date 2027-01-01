//! A menu's rows as they were drawn last, for its box to take along as it goes: by then the
//! menu itself is gone. Only to be seen: nothing in it is pressed, or told to a screen reader.

use gpui::{
    AnyElement, Bounds, IntoElement as _, ParentElement as _, Pixels, ScrollHandle, div,
    transparent_black,
};

use super::row::{self, Look};
use super::{Entry, MenuItem, note_words, title_row};
use crate::icons::Icon;
use crate::theme::Theme;
use crate::ui::grows::Shown;

pub(super) struct Likeness {
    entries: Vec<Entry<()>>,
    /// Which have a submenu.
    opens: Vec<bool>,
    lit: Option<usize>,
    scroll: ScrollHandle,
    theme: Theme,
}

impl Likeness {
    /// Of `entries`, with the `lit` one; where they are, `scroll` tells once they're laid out.
    pub(super) fn of<A>(
        entries: &[Entry<A>],
        opens: Vec<bool>,
        lit: Option<usize>,
        scroll: ScrollHandle,
        t: &Theme,
    ) -> Self {
        Likeness {
            entries: entries.iter().map(Entry::likeness).collect(),
            opens,
            lit,
            scroll,
            theme: *t,
        }
    }
}

impl Shown for Likeness {
    fn places(&self) -> Vec<Bounds<Pixels>> {
        let moved = self.scroll.offset();
        let all = (0..self.entries.len()).map_while(|i| self.scroll.bounds_for_item(i));
        all.map(|place| place + moved).collect()
    }

    fn draw(&self, i: usize) -> AnyElement {
        let t = &self.theme;
        let room = row::room(&self.entries, i, t.colors.line);
        let room = match &self.entries[i] {
            Entry::Item(item) => {
                let look = Look {
                    lit: self.lit == Some(i),
                    active: false,
                    opens: self.opens[i].then_some(false),
                };
                let (_, row) = row::item(item.likeness(), "".into(), div(), look, t);
                room.child(row)
            }
            Entry::Note(text, color) => room.child(note_words(text.clone(), *color, t)),
            Entry::Title(text, keys) => {
                room.child(title_row(div().child(text.clone()), keys.clone(), t))
            }
            Entry::Back | Entry::Slider(_) | Entry::Picture(_) | Entry::Separator => room,
        };
        room.into_any_element()
    }
}

impl<A> Entry<A> {
    /// The same to look at. What can't be drawn twice leaves its place empty.
    fn likeness(&self) -> Entry<()> {
        match self {
            Entry::Back => Entry::Item(MenuItem::new((), "Back").icon(Icon::Previous)),
            Entry::Item(item) => Entry::Item(item.likeness()),
            Entry::Separator => Entry::Separator,
            Entry::Note(text, color) => Entry::Note(text.clone(), *color),
            Entry::Title(text, keys) => Entry::Title(text.clone(), keys.clone()),
            Entry::Slider(_) | Entry::Picture(_) => Entry::Note("".into(), transparent_black()),
        }
    }
}

impl<A> MenuItem<A> {
    fn likeness(&self) -> MenuItem<()> {
        MenuItem {
            action: (),
            label: self.label.clone(),
            detail: self.detail.clone(),
            glyph: self.glyph,
            lead: None,
            keys: self.keys,
            hint: self.hint.clone(),
            checked: self.checked,
            switch: self.switch,
            danger: self.danger,
            enabled: self.enabled,
            submenu: None,
        }
    }
}
