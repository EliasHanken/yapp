//! The list: one line for each thing, in columns that start in the same place in every row, under
//! names of groups and, with room for it, the names of the columns (docs/design/README.md,
//! "Lists"). Docs is the first to use it.
//!
//! - [`Room`]: how much room the list itself has. It loses columns by that, not by the window's.
//! - [`Column`]: how wide a column is in each room, and whether it's there.
//! - [`ListRow`]: one line: what it is, its name, what stands beside the name, and its cells.
//! - [`Heights`]: which rows are in sight, so that a long list draws only those.
//! - [`People`]: a list of people, each the same wherever they're listed, and its keys.
//!
//! The view keeps the list's focus: the list is one Tab stop, the arrows move in it, and the row
//! the keys are on is drawn as [`Held::Keys`].

mod heights;
mod people;
mod row;

use gpui::{
    AnyElement, Div, FontWeight, InteractiveElement as _, ParentElement as _, Pixels, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div, px,
};

pub(crate) use heights::Heights;
#[cfg(test)]
pub(crate) use people::faded;
pub(crate) use people::{Asked, Doing, FACE, People, PeopleKey, Person};
pub(crate) use row::{AFTER_LEAD, AFTER_LEAD_AIRY, Held, ListRow};

use crate::theme::Theme;

/// One line.
pub(crate) const ROW: f32 = 32.0;
/// The same in an [airy](ListRow::airy) list.
pub(crate) const AIRY: f32 = 38.0;
/// A row with words under its name ([`ListRow::under`]).
pub(crate) const TWO_LINES: f32 = 52.0;
/// The name of a group, with the space over it.
pub(crate) const GROUP: f32 = 36.0;
/// The names of the columns.
const NAMES: f32 = 30.0;
/// Between two columns, and in a narrow list.
const BETWEEN: f32 = 16.0;
const BETWEEN_NARROW: f32 = 8.0;
/// What can be done with a row stands here.
const ACTIONS: f32 = 28.0;
/// Left and right of all rows, and in each of them with its frame.
const AROUND: f32 = 8.0;

/// A list this wide shows all of its columns.
const WIDE_FROM: Pixels = px(720.0);
/// In a narrower one than this there's room for a name and little else.
const MIDDLE_FROM: Pixels = px(420.0);

/// How much room a list has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Room {
    Wide,
    Middle,
    Narrow,
}

impl Room {
    /// Of a list that's `width` wide.
    pub(crate) fn of(width: Pixels) -> Room {
        match width {
            w if w >= WIDE_FROM => Room::Wide,
            w if w >= MIDDLE_FROM => Room::Middle,
            _ => Room::Narrow,
        }
    }

    /// How far in each level of a tree stands.
    fn step_in(self) -> Pixels {
        match self {
            Room::Narrow => px(12.0),
            Room::Wide | Room::Middle => px(18.0),
        }
    }

    fn between(self) -> Pixels {
        match self {
            Room::Narrow => px(BETWEEN_NARROW),
            Room::Wide | Room::Middle => px(BETWEEN),
        }
    }
}

/// How wide a column is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Wide {
    Px(f32),
    /// Only as wide as what's in it, so in a row without it the name goes on.
    AsNeeded,
}

/// A column after the name's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Column {
    pub(crate) name: &'static str,
    wide: Option<Wide>,
    middle: Option<Wide>,
    narrow: Option<Wide>,
    /// In a narrow list it stands at the right edge.
    at_end: bool,
}

impl Column {
    /// One that's only in a wide list, `width` px wide there.
    pub(crate) const fn new(name: &'static str, width: f32) -> Column {
        Column {
            name,
            wide: Some(Wide::Px(width)),
            middle: None,
            narrow: None,
            at_end: false,
        }
    }

    pub(crate) const fn in_middle(mut self, width: Wide) -> Column {
        self.middle = Some(width);
        self
    }

    pub(crate) const fn in_narrow(mut self, width: Wide) -> Column {
        self.narrow = Some(width);
        self
    }

    pub(crate) const fn at_end(mut self) -> Column {
        self.at_end = true;
        self
    }

    /// How wide it is in `room`; `None` where it isn't there.
    fn width(&self, room: Room) -> Option<Wide> {
        match room {
            Room::Wide => self.wide,
            Room::Middle => self.middle,
            Room::Narrow => self.narrow,
        }
    }

    /// Its place in a row or over them.
    fn place(&self, room: Room) -> Option<Div> {
        let place = div().flex_none().flex().items_center().overflow_hidden();
        let place = match self.width(room)? {
            Wide::Px(width) => place.w(px(width)),
            Wide::AsNeeded => place,
        };
        Some(match self.at_end && room == Room::Narrow {
            true => place.justify_end(),
            false => place,
        })
    }
}

/// The names of `columns` over the rows, `first` over their names. Only a wide list has room for
/// them. A screen reader doesn't get them, as every row says all of itself.
pub(crate) fn column_names(
    first: &'static str,
    columns: &[Column],
    room: Room,
    t: &Theme,
) -> Option<Div> {
    if room != Room::Wide {
        return None;
    }
    let name = |name: &'static str| div().truncate().child(name);
    let named = columns
        .iter()
        .filter_map(|column| Some(column.place(room)?.child(name(column.name))));
    let names = div()
        .flex_none()
        .h(px(NAMES))
        .mx(px(AROUND))
        .px(px(AROUND))
        .border_b_1()
        .border_color(t.colors.line)
        .flex()
        .items_center()
        .gap(room.between())
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(name(first).flex_1().min_w_0())
        .children(named)
        .child(div().flex_none().w(px(ACTIONS)));
    Some(names)
}

/// The name of a group over its rows, with what `leads` it and how many are in it.
pub(crate) fn group_name(
    leads: Option<AnyElement>,
    name: SharedString,
    count: Option<usize>,
    t: &Theme,
) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .h(px(GROUP))
        .pt(px(6.0))
        .px(px(AROUND))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .children(leads)
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.soft)
                .child(name),
        )
        .children(count.map(|n| div().flex_none().child(n.to_string())))
}

/// A group for a screen reader, called `name`: its name and its rows go in it.
pub(crate) fn group(id: impl Into<gpui::ElementId>, name: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(name)
        .flex_none()
        .flex()
        .flex_col()
}

#[cfg(test)]
mod tests;
