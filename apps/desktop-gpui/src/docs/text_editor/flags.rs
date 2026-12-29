//! The names at others' cursors: beside the cursor's top while they move or the pointer is on it,
//! and else a small mark in their colour.

use gpui::{
    App, Bounds, DispatchPhase, Entity, Hsla, MouseMoveEvent, Pixels, ShapedLine, SharedString,
    TextAlign, Window, fill, point, px, size, white,
};

use super::{Other, TextEditor};
use crate::text_layout::runs_for;

const WORDS: f32 = 11.0;
const HIGH: f32 = 16.0;
/// Left and right of the name.
const BESIDE: f32 = 5.0;
/// The mark over a cursor whose name isn't shown.
const MARK: f32 = 6.0;
/// So far from a cursor the pointer is still on it.
const NEAR: f32 = 5.0;
/// A longer name is cut off.
const LONGEST: usize = 24;

pub(super) struct Flag {
    id: u32,
    caret: Bounds<Pixels>,
    fill: Hsla,
    /// The name and where it stands, if it's shown.
    name: Option<(Bounds<Pixels>, ShapedLine)>,
}

impl Flag {
    #[cfg(test)]
    pub(super) fn name(&self) -> Option<(String, Bounds<Pixels>)> {
        let (at, name) = self.name.as_ref()?;
        Some((name.text.to_string(), *at))
    }

    fn mark(&self) -> Bounds<Pixels> {
        let middle = self.caret.center().x;
        let corner = point(middle - px(MARK / 2.), self.caret.top() - px(MARK / 2.));
        Bounds::new(corner, size(px(MARK), px(MARK)))
    }

    fn is_near(&self, at: gpui::Point<Pixels>) -> bool {
        self.caret.dilate(px(NEAR)).contains(&at)
    }
}

fn cut_off(name: &SharedString) -> SharedString {
    match name.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", name[..end].trim_end()).into(),
        None => name.clone(),
    }
}

impl TextEditor {
    /// What's at the cursor of `other`, which is at `caret` in the window.
    pub(super) fn flag(&self, other: &Other, caret: Bounds<Pixels>, window: &Window) -> Flag {
        let name = self.look.as_ref().filter(|_| self.shows_name(other.id));
        let name = name.map(|look| {
            // One line, whatever somebody calls themselves.
            let name: SharedString = other.name.replace(['\n', '\r'], " ").into();
            let name = cut_off(&name);
            let runs = runs_for(name.len(), look.font.clone(), white(), None);
            let line = (window.text_system()).shape_line(name, px(WORDS), &runs, None);
            let over = point(caret.left(), caret.top() - px(HIGH));
            let room = size(line.width + px(2. * BESIDE), px(HIGH));
            (Bounds::new(over, room), line)
        });
        Flag {
            id: other.id,
            caret,
            fill: other.fill,
            name,
        }
    }
}

/// Keep the names within the `text` and in `view`, none over another, and off the row where
/// `yours`, your caret, is.
pub(super) fn arrange(
    flags: &mut [Flag],
    text: Bounds<Pixels>,
    view: Option<Bounds<Pixels>>,
    yours: Option<Bounds<Pixels>>,
) {
    let mut taken: Vec<Bounds<Pixels>> = Vec::new();
    for flag in flags {
        let Some((at, _)) = &mut flag.name else {
            continue;
        };
        let last = text.right() - at.size.width;
        at.origin.x = at.origin.x.min(last).max(text.left());
        // There's no room over the first row in view, or you write there: under it then.
        let hides_yours = |yours: Bounds<Pixels>| {
            at.top() < yours.bottom()
                && yours.top() < at.bottom()
                && flag.caret.top() >= yours.bottom()
        };
        let goes_under =
            view.is_some_and(|view| at.top() < view.top()) || yours.is_some_and(hides_yours);
        if goes_under {
            at.origin.y = flag.caret.bottom();
        }
        while let Some(other) = taken.iter().find(|other| other.intersects(at)) {
            at.origin.y = match goes_under {
                true => other.bottom(),
                false => other.top() - at.size.height,
            };
        }
        taken.push(*at);
    }
}

pub(super) fn paint(
    editor: &Entity<TextEditor>,
    flags: Vec<Flag>,
    window: &mut Window,
    cx: &mut App,
) {
    for flag in &flags {
        match &flag.name {
            Some((at, name)) => {
                window.paint_quad(fill(*at, flag.fill).corner_radii(px(3.)));
                let words = at.origin + point(px(BESIDE), px(0.));
                let _ = name.paint(words, at.size.height, TextAlign::Left, None, window, cx);
            }
            None => window.paint_quad(fill(flag.mark(), flag.fill).corner_radii(px(1.5))),
        }
    }
    let was = editor.read(cx).pointed;
    if flags.is_empty() && was.is_none() {
        return;
    }
    let editor = editor.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let on = flags.iter().find(|flag| flag.is_near(event.position));
        let on = on.map(|flag| flag.id);
        if on != editor.read(cx).pointed {
            editor.update(cx, |editor, cx| {
                editor.pointed = on;
                cx.notify();
            });
        }
    });
}
