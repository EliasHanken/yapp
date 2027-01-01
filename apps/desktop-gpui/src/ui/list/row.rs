//! One line of a list.

use gpui::{
    AnyElement, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{ACTIONS, AIRY, AROUND, Column, ROW, Room, TWO_LINES};
use crate::theme::Theme;

/// Around a row, so what can be done with it shows with the pointer anywhere on it.
const HOVERED: &str = "list-row";
/// The arrow's place, and from there to the icon.
const ARROW: f32 = 16.0;
const AFTER_ARROW: f32 = 6.0;
/// From the icon to the name.
pub(crate) const AFTER_LEAD: f32 = 9.0;
pub(crate) const AFTER_LEAD_AIRY: f32 = 12.0;
/// The line that shows what's in what goes down through the middle of the arrow over it.
const LINE_AT: f32 = 7.0;
/// The words at the end of a row are cut before its name is, but never to less than this.
const END: f32 = 64.0;
/// How much faster what stands after a name gets shorter than the name.
const PATH_FIRST: f32 = 50.0;

/// What a row is to the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    No,
    /// It's the one that's shown beside the list, and the keys are somewhere else.
    Chosen,
    /// The keys are on it. The `frame` shows it to whoever uses them.
    Keys {
        frame: bool,
    },
}

impl Held {
    /// `on` says whether the keys are on the row, `list_has_them` whether they're in the list.
    pub(crate) fn of(on: bool, list_has_them: bool, window: &Window) -> Held {
        match on && list_has_them {
            true => Held::Keys {
                frame: window.last_input_was_keyboard(),
            },
            false => Held::No,
        }
    }
}

/// One line, put together and then [built](ListRow::build).
pub(crate) struct ListRow {
    room: Room,
    role: Role,
    says: SharedString,
    held: Held,
    level: usize,
    arrow: Option<Option<AnyElement>>,
    lead: Option<AnyElement>,
    name: AnyElement,
    beside: Vec<AnyElement>,
    path: Option<AnyElement>,
    under: Option<AnyElement>,
    cells: Vec<Div>,
    actions: Option<AnyElement>,
    always: Option<AnyElement>,
    airy: bool,
    end: Option<(AnyElement, bool)>,
}

impl ListRow {
    /// A row called `name`. `says` is all of it, for a screen reader.
    pub(crate) fn new(room: Room, role: Role, name: impl IntoElement, says: String) -> ListRow {
        ListRow {
            room,
            role,
            says: says.into(),
            held: Held::No,
            level: 1,
            arrow: None,
            lead: None,
            name: name.into_any_element(),
            beside: Vec::new(),
            path: None,
            under: None,
            cells: Vec::new(),
            actions: None,
            always: None,
            airy: false,
            end: None,
        }
    }

    pub(crate) fn held(mut self, held: Held) -> Self {
        self.held = held;
        self
    }

    /// It stands in a tree, `level` deep, from 1. With `arrow` if something is in it, and else
    /// with its place, so that names line up.
    pub(crate) fn in_tree(mut self, level: usize, arrow: Option<AnyElement>) -> Self {
        (self.level, self.arrow) = (level.max(1), Some(arrow));
        self
    }

    /// An icon or a face before the name.
    pub(crate) fn lead(mut self, lead: impl IntoElement) -> Self {
        self.lead = Some(lead.into_any_element());
        self
    }

    /// Something small right after the name, which is never cut: how many, a dot.
    pub(crate) fn beside(mut self, mark: impl IntoElement) -> Self {
        self.beside.push(mark.into_any_element());
        self
    }

    /// Quiet words after the name, such as where it is. They're cut before the name is.
    pub(crate) fn path(mut self, path: impl IntoElement) -> Self {
        self.path = Some(path.into_any_element());
        self
    }

    /// Quiet words on a line of their own under the name. The row is [`TWO_LINES`] high then.
    pub(crate) fn under(mut self, words: impl IntoElement) -> Self {
        self.under = Some(words.into_any_element());
        self
    }

    /// What it says in `column`; nothing where that isn't there, or for one that's empty and
    /// takes no room.
    pub(crate) fn cell(mut self, column: &Column, cell: Option<AnyElement>) -> Self {
        let takes_room = !matches!(column.width(self.room), Some(super::Wide::AsNeeded));
        if (cell.is_some() || takes_room)
            && let Some(place) = column.place(self.room)
        {
            self.cells.push(place.children(cell));
        }
        self
    }

    /// Higher, with more room and a lighter name: for a short list beside something else.
    pub(crate) fn airy(mut self) -> Self {
        self.airy = true;
        self
    }

    /// Quiet words at the right end. In a narrow list the [`actions`](Self::actions) take their
    /// place, with the keys on it too. `says` is whether there are any words now.
    pub(crate) fn end(mut self, words: impl IntoElement, says: bool) -> Self {
        self.end = Some((words.into_any_element(), says));
        self
    }

    /// What can be done with it: seen with the pointer or the keys on it. At most two, and
    /// they're in its menu too.
    pub(crate) fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions = Some(actions.into_any_element());
        self
    }

    /// What can be done with it, in sight without the pointer too: as wide as it is, at the
    /// right end.
    pub(crate) fn always(mut self, actions: impl IntoElement) -> Self {
        self.always = Some(actions.into_any_element());
        self
    }

    /// The row, for the caller to give an `on_click` and what else it does.
    pub(crate) fn build(self, id: impl Into<gpui::ElementId>, t: &Theme) -> Stateful<Div> {
        let (c, room) = (t.colors, self.room);
        let (chosen, has_keys, frame) = match self.held {
            Held::No => (false, false, false),
            Held::Chosen => (true, false, false),
            Held::Keys { frame } => (true, true, frame),
        };
        let (row, after_lead, weight) = match self.airy {
            true => (AIRY, AFTER_LEAD_AIRY, FontWeight::NORMAL),
            false => (ROW, AFTER_LEAD, FontWeight::MEDIUM),
        };
        let fill = if chosen { c.selected } else { c.hover };
        let has_end = self.end.is_some();
        let lines = (1..self.level).map(|_| step_in(room, c.line));
        let arrow = self.arrow.map(|arrow| {
            let place = div().flex_none().w(px(ARROW)).mr(px(AFTER_ARROW));
            place.flex().justify_center().children(arrow)
        });
        let lead = self
            .lead
            .map(|lead| div().flex_none().mr(px(after_lead)).child(lead));
        let name = div()
            .min_w_0()
            .truncate()
            .debug_selector(|| "row-name".into())
            .font_weight(weight)
            .text_color(c.text)
            .child(self.name);
        let path = self.path.map(|path| {
            let mut path = div()
                .min_w_0()
                .truncate()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(path);
            path.style().flex_shrink = Some(PATH_FIRST);
            path
        });
        let high = if self.under.is_some() { TWO_LINES } else { row };
        let under = self.under.map(|words| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(words)
        });
        let named = div()
            .map(|d| match has_end {
                // As wide as it is, and then the words at the end get the rest.
                true => d.flex_auto(),
                false => d.flex_1(),
            })
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .children(lines)
            .children(arrow)
            .children(lead)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(name)
                            .children(self.beside)
                            .children(path),
                    )
                    .children(under),
            );
        // In a narrow list there's no place for it: it lies over the end of the row.
        let over = room == Room::Narrow;
        let over_words = over && has_end;
        let has_actions = self.actions.is_some();
        let end = self.end.map(|(words, says)| {
            let least = match (says, over && has_actions) {
                (true, _) => END,
                (false, true) => ACTIONS,
                (false, false) => 0.0,
            };
            let mut end = div()
                .debug_selector(|| "row-end".into())
                .min_w(px(least))
                .flex()
                .justify_end()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .when(over && has_actions, |d| {
                    d.when(chosen, |d| d.opacity(0.0))
                        .group_hover(HOVERED, |s| s.opacity(0.0))
                })
                .child(words);
            end.style().flex_shrink = Some(PATH_FIRST);
            end
        });
        let actions = self.actions.map(|actions| {
            div()
                .when(over, |d| {
                    d.absolute().right(px(1.0)).top(px(1.0)).bottom(px(1.0))
                })
                .when(!over, |d| d.flex_none().w(px(ACTIONS)))
                .flex()
                .items_center()
                .justify_end()
                .rounded(px(t.radius.sm))
                .opacity(if chosen && (!over || over_words) {
                    1.0
                } else {
                    0.0
                })
                .group_hover(HOVERED, move |s| {
                    let s = s.opacity(1.0);
                    if over && !over_words { s.bg(fill) } else { s }
                })
                .child(actions)
        });
        let always = (self.always).map(|actions| div().flex_none().child(actions));
        let no_actions = actions.is_none() && always.is_none() && end.is_none() && !over;
        div()
            .id(id)
            .role(self.role)
            .aria_label(self.says)
            .when(chosen, |d| d.aria_selected(true))
            .when(has_keys, |d| d.aria_active_descendant())
            .group(HOVERED)
            .relative()
            .flex_none()
            .w_full()
            .h(px(high))
            .px(px(AROUND - 1.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(match frame {
                true => c.focus_ring,
                false => gpui::transparent_black(),
            })
            .flex()
            .items_center()
            .gap(room.between())
            .cursor_pointer()
            .map(|d| match chosen {
                true => d.bg(c.selected),
                false => d.hover(|s| s.bg(c.hover)),
            })
            .child(named)
            .children(self.cells)
            .when(no_actions, |d| d.child(div().flex_none().w(px(ACTIONS))))
            .children(end)
            .children(actions)
            .children(always)
    }
}

/// One level further in, with the line that goes down from what it's in.
fn step_in(room: Room, line: Hsla) -> Div {
    div()
        .flex_none()
        .relative()
        .w(room.step_in())
        .h(px(ROW))
        .child(
            div()
                .absolute()
                .left(px(LINE_AT))
                .top_0()
                .bottom_0()
                .w(px(1.0))
                .bg(line),
        )
}
