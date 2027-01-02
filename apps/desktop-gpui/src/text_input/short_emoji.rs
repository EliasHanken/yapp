//! `:)` becomes 🙂 in a message as you write it: once Space or a line break ends the word, or
//! as it's sent ([`TextInput::ends_word`]). ⌫ right after gives back what you typed, and then it
//! stays so. Which ones there are, and where they're left alone, is client-core's
//! ([`emoji::short_at`]).
//!
//! Only a word typed here from its first letter counts. So what was pasted stays as it is, and so
//! does what you got back. Moving the caret or changing the text another way forgets both the word
//! and what ⌫ would give back: all that does goes through `TextInput::select`.

use std::ops::Range;
use std::rc::Rc;

use gpui::{Context, Window};
use yapp_client_core::emoji;

use super::{Changed, How, TextInput};

/// Whether it's turned on in Settings now.
type Wanted = Rc<dyn Fn() -> bool>;

#[derive(Default)]
pub(super) struct Short {
    /// `None` in a field that never does it.
    wanted: Option<Wanted>,
    /// Where the word that's being typed starts. It ends at the caret.
    pub word: Option<usize>,
    turned: Option<Turned>,
}

/// What ⌫ gives back.
struct Turned {
    /// The emoji, and the space after it.
    now: Range<usize>,
    typed: String,
}

impl Short {
    pub fn forget(&mut self) {
        self.word = None;
        self.turned = None;
    }
}

impl TextInput {
    /// `:)` and its kin become emoji here, as long as `wanted` says so.
    pub fn short_emoji(mut self, wanted: impl Fn() -> bool + 'static) -> Self {
        self.short.wanted = Some(Rc::new(wanted));
        self
    }

    /// Where the word being typed starts once `text` is typed over `range`.
    pub(super) fn word_after(&self, range: &Range<usize>, text: &str) -> Option<usize> {
        let goes_on = self.short.word.filter(|start| *start <= range.start);
        let before = self.content.get(..range.start)?.chars().next_back();
        let begins = !text.is_empty() && before.is_none_or(char::is_whitespace);
        goes_on.or(begins.then_some(range.start))
    }

    /// The word before the caret is done, as what it's in is sent.
    pub fn ends_word(&mut self, cx: &mut Context<Self>) {
        self.turn_short(0, cx);
    }

    /// The word that ends `back` bytes before the caret becomes its emoji, if it has one.
    pub(super) fn turn_short(&mut self, back: usize, cx: &mut Context<Self>) {
        let Some(start) = self
            .short
            .word
            .take()
            .filter(|_| self.marked_range.is_none())
        else {
            return;
        };
        let caret = self.cursor_offset();
        let found = emoji::short_at(&self.content, caret - back);
        let Some((word, emoji)) = found.filter(|(word, _)| word.start == start) else {
            return;
        };
        if !self.short.wanted.as_ref().is_some_and(|wanted| wanted()) {
            return;
        }
        let typed = self.content[start..caret].to_owned();
        let end = start + emoji.len() + back;
        // A step of its own, so that Undo takes back only this.
        self.splice_in(word, emoji, Some(end..end), How::AtOnce);
        let now = start..end;
        self.short.turned = Some(Turned { now, typed });
        cx.emit(Changed);
        cx.notify();
    }

    /// ⌫ right after a word became an emoji: what was typed is back. Whether it was so.
    pub(super) fn give_back_short(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(Turned { now, typed }) = self.short.turned.take() else {
            return false;
        };
        self.splice_in(now, &typed, None, How::AtOnce);
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(Changed);
        cx.notify();
        true
    }
}
