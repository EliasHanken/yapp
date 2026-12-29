//! Files let go over the text, and where what's put in stands: under a line, and not in the
//! middle of a word that the pointer happened to be on.

use gpui::{Context, ExternalPaths, Pixels, Point, Window};

use super::TextEditor;
use super::text::Place;
use crate::text_input::{PastedFile, PastedFiles};

impl TextEditor {
    /// With nothing selected, the caret goes to the end of its line, or stays at its start.
    pub(crate) fn go_under_the_line(&mut self, cx: &mut Context<Self>) {
        let caret = self.selection.range().end;
        if self.selection.is_empty() && caret.byte > 0 && !self.is_composing() {
            let end = self.text.line(caret.paragraph).len();
            self.select(Place::new(caret.paragraph, end), false, cx);
        }
    }

    /// `files` were let go at `position`, or under the whole text. They're for whoever keeps
    /// it, as pasted ones are.
    pub(crate) fn dropped(
        &mut self,
        files: &ExternalPaths,
        position: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_composing(cx);
        window.focus(&self.focus_handle, cx);
        let place = match position {
            Some(position) => self.place_at(position, window).0,
            None => self.text.end(),
        };
        self.select(place, false, cx);
        self.go_under_the_line(cx);
        let files = files.paths().iter().cloned().map(PastedFile::Path);
        cx.emit(PastedFiles(files.collect()));
    }
}
