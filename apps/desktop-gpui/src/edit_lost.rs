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
    /// Their words, and the chat or thread each was in.
    wrote: Vec<(Timeline, String)>,
    /// What else you changed in them, which is gone.
    gone: Vec<&'static str>,
}

impl LostEdits {
    /// Add what you changed in `edit`, which was in `place`: its words, `wrote`, if you
    /// changed those.
    pub(crate) fn add(&mut self, place: Timeline, wrote: Option<&str>, edit: &Editing) {
        let gif = match edit.gif.request() {
            GifChange::Keep => None,
            GifChange::Remove => Some("its GIF"),
            GifChange::Replace { .. } => Some("the GIF you picked"),
        };
        let files = (!edit.removed.is_empty()).then_some("its files");
        self.join(LostEdits {
            wrote: wrote
                .map(|text| (place, text.to_owned()))
                .into_iter()
                .collect(),
            gone: gif.into_iter().chain(files).collect(),
        });
    }

    /// Their words, to copy.
    fn text(&self) -> String {
        let texts: Vec<_> = self.wrote.iter().map(|(_, text)| text.as_str()).collect();
        texts.join("\n\n")
    }

    fn join(&mut self, more: LostEdits) {
        self.wrote.extend(more.wrote);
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
    /// Where words of one went into the message box and you haven't seen it since: Enter
    /// there would send them.
    filled: Vec<Timeline>,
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
        let text = lost.text();
        if text.is_empty() && lost.gone.is_empty() {
            return;
        }
        let then = match text.is_empty() {
            true => None,
            false => {
                let Some(target) = self.put_in_empty_box(place, &text, cx) else {
                    self.lost_edits.get_or_insert_default().join(lost);
                    return cx.notify();
                };
                self.keys_of_lost.filled.push(place);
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
    /// message box Enter would send what came there. That box may be out of sight, and what
    /// brings it back gives it the keys: they leave it as it's first drawn again.
    pub(crate) fn settle_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_the_edit = std::mem::take(&mut self.keys_of_lost.edit)
            .iter()
            .any(|keys| keys.is_focused(window) || keys.contains_focused(window, cx));
        if in_the_edit {
            window.focus(&self.focus, cx);
        }
        let filled = std::mem::take(&mut self.keys_of_lost.filled);
        let (seen, unseen): (Vec<_>, _) = (filled.into_iter()).partition(|place| {
            self.composer_showing(*place)
                .is_some_and(|t| self.box_is_free(t, window))
        });
        self.keys_of_lost.filled = unseen;
        if !seen.is_empty() {
            // After whatever gives them back once this is drawn (`return_keys`).
            cx.defer_in(window, move |this, window, cx| {
                let mut boxes = seen
                    .iter()
                    .filter_map(|place| this.composer_showing(*place));
                if boxes.any(|target| this.keys_are_in(target, window, cx)) {
                    window.focus(&this.focus, cx);
                }
            });
        }
    }

    /// Whether `target`'s message box is in sight, with no list or menu of its own open that
    /// gives it the keys as it closes.
    fn box_is_free(&self, target: ComposeTarget, window: &Window) -> bool {
        let list = self.actions.is_some()
            || self.send_menu.is_open()
            || self.add_menu.is_open()
            || self.format_menu.is_open();
        !list && self.load_error.is_none() && self.composer_is_shown(target, window)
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
        let wrote = format!("You had written: “{}”", excerpt(&lost.text()));
        let note = lost.note(Some(wrote)).into();
        Some(notice::render(t, "lost-edit", note, None, actions))
    }

    /// YAPP is about to close: what still waits to be copied goes into the drafts of where it
    /// was, before what's there.
    pub(crate) fn keep_lost_edits(&mut self, cx: &mut Context<Self>) {
        let Some(lost) = self.lost_edits.take() else {
            return;
        };
        for (place, text) in lost.wrote.iter().rev() {
            self.put_back_draft(*place, text, cx);
            // It may not close after all.
            self.keys_of_lost.filled.push(*place);
        }
        cx.notify();
    }

    fn copy_lost_edits(&mut self, cx: &mut Context<Self>) {
        if let Some(lost) = self.lost_edits.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(lost.text()));
            self.show_toast("Copied", None, cx);
        }
    }
}
