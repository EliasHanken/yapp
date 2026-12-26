//! What you had written in an edit whose message was deleted: it goes into the message box
//! of that chat or thread if nothing is there, and else a notice has it to copy, until you do
//! or close it. Nothing of it is sent, or copied, by itself.

use gpui::{
    AnyElement, ClipboardItem, Context, FocusHandle, StatefulInteractiveElement as _, Window,
};
use yapp_client_core::cache::Timeline;
use yapp_protocol::http::GifChange;

use crate::channel_gone::UNSENT_SHOWN_FOR;
use crate::composer::ComposeTarget;
use crate::editing::Editing;
use crate::notice;
use crate::shell::Shell;
use crate::unsent::excerpt;

const DELETED: &str = "The message you were editing was deleted.";

/// What edits had, whose messages were deleted.
#[derive(Default)]
pub(crate) struct LostEdits {
    /// Their words, to copy.
    text: String,
    /// What else you changed in them, which is gone.
    gone: Vec<&'static str>,
}

impl LostEdits {
    /// Add what you changed in `edit`: its words, `wrote`, if you changed those.
    pub(crate) fn add(&mut self, wrote: Option<&str>, edit: &Editing) {
        let gif = match edit.gif.request() {
            GifChange::Keep => None,
            GifChange::Remove => Some("its GIF"),
            GifChange::Replace { .. } => Some("the GIF you picked"),
        };
        let files = (!edit.removed.is_empty()).then_some("its files");
        self.join(LostEdits {
            text: wrote.unwrap_or_default().to_owned(),
            gone: gif.into_iter().chain(files).collect(),
        });
    }

    fn join(&mut self, more: LostEdits) {
        if !self.text.is_empty() && !more.text.is_empty() {
            self.text.push_str("\n\n");
        }
        self.text.push_str(&more.text);
        for what in more.gone {
            if !self.gone.contains(&what) {
                self.gone.push(what);
            }
        }
    }

    /// The note: that the message was deleted, `then` what became of your words, and what
    /// is gone.
    fn note(&self, then: Option<String>) -> String {
        let gone =
            (!self.gone.is_empty()).then(|| format!("Gone with it: {}.", self.gone.join(" and ")));
        let parts = [Some(DELETED.to_owned()), then, gone];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
    }
}

/// Where the keys mustn't stay, looked at before the next draw.
#[derive(Default)]
pub(crate) struct KeysOfLost {
    /// The parts of an edit that went.
    edit: Vec<FocusHandle>,
    /// Where its words went into the message box: Enter there would send them.
    filled: Option<Timeline>,
}

impl Shell {
    /// `edit` is about to go with its message, and the keys may be in it.
    pub(crate) fn mind_keys_of(&mut self, edit: Vec<FocusHandle>) {
        self.keys_of_lost.edit = edit;
    }

    /// Say what became of what `lost` edits had in `place`, which is open.
    pub(crate) fn tell_of_lost_edits(
        &mut self,
        place: Timeline,
        lost: LostEdits,
        cx: &mut Context<Self>,
    ) {
        if lost.text.is_empty() && lost.gone.is_empty() {
            return;
        }
        let then = match lost.text.is_empty() {
            true => None,
            false => {
                let Some(target) = self.put_in_empty_box(place, &lost.text, cx) else {
                    self.lost_edits.get_or_insert_default().join(lost);
                    return cx.notify();
                };
                self.keys_of_lost.filled = Some(place);
                let the_box = match target {
                    ComposeTarget::Channel => "the message box",
                    ComposeTarget::Thread => "the thread's message box",
                };
                Some(format!(
                    "What you had written is in {the_box} now, not sent."
                ))
            }
        };
        self.show_toast_for(lost.note(then), None, Some(UNSENT_SHOWN_FOR), cx);
    }

    /// Before drawing: the keys of an edit that went with its message are the window's, as
    /// you may be typing still. On the messages the letters pin and delete, and in the
    /// message box Enter would send what just came there. That holds until what covers the
    /// chat closes, which gives them to the message box.
    pub(crate) fn settle_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_the_edit = std::mem::take(&mut self.keys_of_lost.edit)
            .iter()
            .any(|keys| keys.is_focused(window) || keys.contains_focused(window, cx));
        let mut in_the_box = false;
        if !self.window_covered() {
            let filled = self.keys_of_lost.filled.take();
            let target = filled.and_then(|place| self.composer_showing(place));
            in_the_box = target.is_some_and(|target| self.keys_are_in(target, window, cx));
        }
        if in_the_edit || in_the_box {
            return window.focus(&self.focus, cx);
        }
    }

    /// What an edit had that found no room in the message box, to copy. It has no time to be
    /// gone by, as nothing else has it.
    pub(crate) fn render_lost_edits(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lost = self.lost_edits.as_ref()?;
        // Those are in the same place, and go by themselves.
        if self.call_lost.is_some() || self.says_you_moved() {
            return None;
        }
        let t = &self.theme;
        let actions = [
            notice::action(t, "lost-edit-copy", "Copy")
                .on_click(cx.listener(|this, _, _, cx| this.copy_lost_edits(cx))),
            notice::action(t, "lost-edit-close", "Close").on_click(cx.listener(
                |this, _, _, cx| {
                    this.lost_edits = None;
                    cx.notify();
                },
            )),
        ];
        let wrote = format!("You had written: “{}”", excerpt(&lost.text));
        let note = lost.note(Some(wrote)).into();
        Some(notice::render(t, "lost-edit", note, None, actions))
    }

    fn copy_lost_edits(&mut self, cx: &mut Context<Self>) {
        if let Some(lost) = self.lost_edits.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(lost.text));
            self.show_toast("Copied", None, cx);
        }
    }
}
