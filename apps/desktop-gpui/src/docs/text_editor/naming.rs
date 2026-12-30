//! Naming someone in the page: what's typed of a name after an `@`, where the list of people
//! goes, and the keys that are the list's while it's open. Who's offered is the owner's.

use gpui::{Context, Pixels, Point, Size, Window, point, px};
use yapp_client_core::composer::ListKey;
use yapp_domain::mention_at;

use super::TextEditor;
use super::text::{Part, Place};
use crate::text_input::Navigate;
use crate::text_input::history::How;

impl TextEditor {
    /// The bytes of the name the caret is in, `@` included, of its paragraph, and what's before
    /// the caret of it. Not in code, where a name tells nobody.
    fn name_here(&self) -> Option<(std::ops::Range<usize>, &str)> {
        let caret = self.selection.caret;
        let paragraph = self.text.paragraphs().get(caret.paragraph)?;
        let is_free = self.selection.is_empty() && self.marked.is_none();
        if !is_free || paragraph.part != Part::Words {
            return None;
        }
        mention_at(self.text.line(caret.paragraph), caret.byte)
    }

    /// As much of a name as is typed before the caret, if one is.
    pub(crate) fn name_typed(&self) -> Option<String> {
        self.name_here().map(|(_, typed)| typed.to_owned())
    }

    /// Put `name` in place of the one that's being typed.
    pub(crate) fn write_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let ix = self.selection.caret.paragraph;
        if let Some((range, _)) = self.name_here() {
            let range = Place::new(ix, range.start)..Place::new(ix, range.end);
            self.write(range, &format!("@{name} "), None, How::AtOnce, cx);
        }
    }

    /// Whether a list is open at the caret, so that ↑ ↓ Home End Enter and Tab are the list's.
    pub(crate) fn set_list_open(&mut self, open: bool) {
        self.list_open = open;
    }

    /// Send `key` to the list, if one is open. Whether it went there.
    pub(super) fn send_to_list(&self, key: ListKey, cx: &mut Context<Self>) -> bool {
        let goes = self.list_open && self.marked.is_none();
        if goes {
            cx.emit(Navigate(key));
        }
        goes
    }

    /// Where a list of `size` goes, from the top left of the text: under the name that's being
    /// typed, or over it if there's no room in view.
    pub(crate) fn beside_name(
        &mut self,
        size: Size<Pixels>,
        window: &mut Window,
    ) -> Option<Point<Pixels>> {
        let ix = self.selection.caret.paragraph;
        let start = self.name_here()?.0.start;
        let shaped = self.shape(ix, window)?;
        let at = shaped.caret(start, false);
        let top = self.top(ix) + at.y;
        let under = top + shaped.row;
        let (seen, over) = (self.seen.as_ref()?, top - size.height);
        let in_window = |y: Pixels| seen.bounds.top() + y;
        let fits_under = in_window(under) + size.height <= seen.view.bottom();
        let fits_over = in_window(over) >= seen.view.top();
        let y = if fits_under || !fits_over {
            under
        } else {
            over
        };
        Some(point(at.x.min(self.width - size.width).max(px(0.)), y))
    }
}
