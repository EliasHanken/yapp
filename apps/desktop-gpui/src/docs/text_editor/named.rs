//! The people named in the page, drawn as in a message. A click puts the caret there, as
//! anywhere in the text, and is for the person too ([`PressedName`]): their card opens, and the
//! keys stay with the text. What selects isn't: a drag, Shift, a second click.

use gpui::{
    Bounds, Context, Div, InteractiveElement as _, ParentElement as _, Pixels, Point, SharedString,
    Stateful, Styled as _, Window, div,
};

use super::super::nameable::Nameable;
use super::TextEditor;
use super::text::{Paragraph, Part};
use crate::mention_pills::Pill;

/// This name (`@ada`) was clicked, for whose it is. Its bottom left, and where the mouse went
/// down.
#[derive(Clone)]
pub(crate) struct PressedName(pub SharedString, pub Point<Pixels>, pub Point<Pixels>);

/// A name in view, and where it is from the top left of the text: once a row.
pub(super) type NameAt = (SharedString, Bounds<Pixels>);

impl TextEditor {
    /// Whose names are drawn.
    pub(crate) fn set_nameable(&mut self, people: Nameable, cx: &mut Context<Self>) {
        if self.nameable.as_ref() != Some(&people) {
            self.nameable = Some(people);
            cx.notify();
        }
    }

    /// Those named in `paragraph`. In code nobody is.
    pub(super) fn named_in(&self, paragraph: &Paragraph) -> Vec<Pill> {
        match (&self.nameable, paragraph.part) {
            (Some(people), Part::Words) => people.pills(&paragraph.text),
            _ => Vec::new(),
        }
    }

    /// These are in view now.
    pub(super) fn names_are_at(&mut self, names: Vec<NameAt>, window: &Window) {
        if self.names_at != names {
            self.names_at = names;
            // What the pointer hears of them is made before they're laid out.
            window.on_next_frame(|window, _| window.refresh());
        }
    }

    /// The name under the pointer at `position`.
    pub(super) fn name_under(&self, position: Point<Pixels>) -> Option<PressedName> {
        let origin = self.seen.as_ref()?.bounds.origin;
        let mut names = self.names_at.iter();
        let (name, at) = names.find(|(_, at)| (*at + origin).contains(&position))?;
        let under = (*at + origin).bottom_left();
        Some(PressedName(name.clone(), under, position))
    }

    /// The mouse went down at `position`, on a name if there's one: once it comes up there too,
    /// that's for the person.
    pub(super) fn name_pressed(&mut self, position: Point<Pixels>) {
        self.on_name = self.name_under(position);
    }

    /// It came up at `position`.
    pub(super) fn name_let_go(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(pressed) = self.on_name.take() else {
            return;
        };
        let there = self.name_under(position);
        if there.is_some_and(|there| (&there.0, there.1) == (&pressed.0, pressed.1)) {
            cx.emit(pressed);
        }
    }

    /// Over each name a hand, as over one in a message.
    pub(super) fn over_names(&self, element: Stateful<Div>) -> Stateful<Div> {
        let names = self.names_at.iter().enumerate().map(|(ix, (name, at))| {
            let selector = format!("page-name: {name}");
            div()
                .id(("page-name", ix))
                .debug_selector(move || selector)
                .absolute()
                .left(at.left())
                .top(at.top())
                .w(at.size.width)
                .h(at.size.height)
                .cursor_pointer()
        });
        element.children(names)
    }
}
