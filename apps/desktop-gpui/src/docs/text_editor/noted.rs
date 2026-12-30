//! Words of the page that something was said about: they have a tint, which stays on them while
//! the text around them changes, and a press on them is told ([`PressedOn`]). Also the words
//! somebody is about to say something about, which are held until that's said.

use std::ops::Range;

use gpui::{Context, Hsla, Window};
use yapp_domain::DocCommentId;

#[cfg(test)]
use super::Selection;
use super::TextEditor;
use super::text::{Count, Place};
use crate::theme::Theme;

/// Words with a comment, in characters from the start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Noted {
    pub id: DocCommentId,
    pub words: Range<usize>,
    /// It's the one that's being looked at.
    pub is_chosen: bool,
}

/// The mouse was pressed on words with this comment.
pub(crate) struct PressedOn(pub DocCommentId);

fn tint(is_chosen: bool, t: &Theme) -> Hsla {
    let strength = if is_chosen { 0.4 } else { 0.18 };
    t.colors.warning.opacity(strength)
}

impl TextEditor {
    /// The words with comments, to draw. They move with each edit by themselves.
    pub(crate) fn set_noted(&mut self, noted: Vec<Noted>, cx: &mut Context<Self>) {
        if self.noted != noted {
            self.noted = noted;
            cx.notify();
        }
    }

    /// Hold on to what's selected, to say something about it, and give those words. `None`, and
    /// nothing is held, if they're only spaces.
    pub(crate) fn hold_words(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let words = self.text.slice(self.selection.range());
        let words = Some(words).filter(|words| !words.trim().is_empty())?;
        let (from, to) = self.selected_chars();
        self.held_words = Some(from.min(to)..from.max(to));
        cx.notify();
        Some(words)
    }

    /// Hold on to `words`, which were chosen elsewhere.
    pub(crate) fn hold_these(&mut self, words: Range<usize>, cx: &mut Context<Self>) {
        self.held_words = Some(words);
        cx.notify();
    }

    /// Where the held words are now, in characters. Empty once they're deleted.
    pub(crate) fn held_words(&self) -> Option<Range<usize>> {
        self.held_words.clone()
    }

    pub(crate) fn let_go_of_words(&mut self, cx: &mut Context<Self>) {
        if self.held_words.take().is_some() {
            cx.notify();
        }
    }

    /// Bring the words from `at` on into view. The caret stays where it is.
    pub(crate) fn go_to_words(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.text.place(Count::Chars, at);
        self.scroll_to(at, window);
        cx.notify();
    }

    /// Put the caret before the words at `found`, in bytes, and have them in view and marked.
    /// Whether it could: not before the text was drawn once.
    pub(crate) fn show_found(
        &mut self,
        found: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.seen.is_none() {
            return false;
        }
        let place = |at| self.text.place(Count::Bytes, at);
        let (from, to) = (place(found.start), place(found.end));
        self.select(from, false, cx);
        self.scroll_to(from, window);
        // It's in view by that, with room around it.
        self.reveal = false;
        let chars = |at| self.text.count(Count::Chars, at);
        self.found_words = Some(chars(from)..chars(to));
        true
    }

    /// Those words, unless the caret went elsewhere.
    fn found(&self) -> Option<&Range<usize>> {
        let caret = self.text.count(Count::Chars, self.selection.caret);
        let stays = self.selection.is_empty();
        let found = self.found_words.as_ref();
        found.filter(|words| stays && words.start == caret)
    }

    /// The comment at `place`: of several, the one about the fewest words.
    pub(super) fn noted_at(&self, place: Place) -> Option<DocCommentId> {
        let at = self.text.count(Count::Chars, place);
        let there = self.noted.iter().filter(|n| n.words.contains(&at));
        there.min_by_key(|n| n.words.len()).map(|n| n.id)
    }

    /// The comment on the words the caret is in.
    pub(crate) fn noted_at_caret(&self) -> Option<DocCommentId> {
        self.noted_at(self.selection.caret)
    }

    /// What has a tint, from under to over.
    pub(super) fn tinted(&self) -> Vec<(Range<Place>, Hsla)> {
        let place = |at| self.text.place(Count::Chars, at);
        let noted = self.noted.iter().map(|n| (&n.words, n.is_chosen));
        let held = self.held_words.iter().map(|words| (words, true));
        let all = noted
            .chain(held)
            .map(|(words, is_chosen)| (words, tint(is_chosen, &self.theme)));
        let found = (self.found().into_iter()).map(|words| (words, self.theme.colors.accent_pill));
        let all = all.chain(found).filter(|(words, _)| !words.is_empty());
        all.map(|(words, color)| (place(words.start)..place(words.end), color))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn noted(&self) -> &[Noted] {
        &self.noted
    }

    #[cfg(test)]
    pub(crate) fn select_these(&mut self, anchor: usize, caret: usize, cx: &mut Context<Self>) {
        let place = |at| self.text.place(Count::Chars, at);
        self.selection = Selection {
            anchor: place(anchor),
            caret: place(caret),
        };
        cx.notify();
    }
}
