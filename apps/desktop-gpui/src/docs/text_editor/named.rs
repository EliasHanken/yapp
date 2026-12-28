//! The people named in the page, drawn as in a message. A press puts the caret there, as
//! anywhere in the text; with ⌘ (Ctrl elsewhere) it's for the person ([`PressedName`]).

use gpui::{
    Bounds, Context, Div, InteractiveElement as _, ParentElement as _, Pixels, Point, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};

use super::super::nameable::Nameable;
use super::TextEditor;
use super::text::{Paragraph, Part};
use crate::mention_pills::Pill;
use crate::ui::tooltip::Tooltip;

/// The mouse was pressed on this name (`@ada`), for whose it is. And its bottom left.
pub(crate) struct PressedName(pub SharedString, pub Point<Pixels>);

/// A name in view, and where it is from the top left of the text: once a row.
pub(super) type NameAt = (SharedString, Bounds<Pixels>);

const HOW: &str = if cfg!(target_os = "macos") {
    "⌘-click to see who this is"
} else {
    "Ctrl-click to see who this is"
};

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

    /// The name under the pointer at `position`, and its bottom left in the window.
    pub(super) fn name_under(&self, position: Point<Pixels>) -> Option<PressedName> {
        let origin = self.seen.as_ref()?.bounds.origin;
        let mut names = self.names_at.iter();
        let (name, at) = names.find(|(_, at)| (*at + origin).contains(&position))?;
        Some(PressedName(name.clone(), (*at + origin).bottom_left()))
    }

    /// Over each name, what a press with the key does, and a hand while that's held.
    pub(super) fn over_names(
        &self,
        element: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_held = window.modifiers().secondary(cx);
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
                .when(is_held, |d| d.cursor_pointer())
                .tooltip(Tooltip::builder(HOW, self.theme))
        });
        element
            .relative()
            .on_modifiers_changed(cx.listener(|this, _, _, cx| {
                if !this.names_at.is_empty() {
                    cx.notify();
                }
            }))
            .children(names)
    }
}
