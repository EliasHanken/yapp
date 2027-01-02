//! What you had written in an edit whose message was deleted: it goes into the message box
//! of that chat or thread if nothing is there, and else a notice has it to copy, until you do
//! or close it. Nothing of it is sent, or copied, by itself.
//!
//! The same notice has what wasn't sent and couldn't go back into its message box.

use std::collections::HashSet;

use gpui::{
    AnyElement, ClipboardItem, Context, FocusHandle, StatefulInteractiveElement as _, Window,
};
use yapp_client_core::cache::Timeline;
use yapp_protocol::http::GifChange;

use crate::channel_gone::UNSENT_SHOWN_FOR;
use crate::composer::ComposeTarget;
use crate::drafts::put_back;
use crate::editing::Editing;
use crate::escape::Layer;
use crate::notice;
use crate::shell::Shell;
use crate::unsent::excerpt;

const DELETED: &str = "The message you were editing was deleted.";
/// Of a message or a command that wasn't sent.
pub(crate) const NOT_SENT: &str = "Not sent, and not back in the message box.";
/// Of a voice message's caption. Still true once you've sent the voice message without it.
pub(crate) const NO_CAPTION: &str = "Your voice message came back without its caption.";

/// What edits had, whose messages were deleted, and what else found no room in its message
/// box.
#[derive(Default)]
pub(crate) struct LostEdits {
    wrote: Vec<Wrote>,
    /// What else you changed in the edits, which is gone.
    gone: Vec<&'static str>,
}

/// Your words.
struct Wrote {
    /// The chat or thread they were in.
    place: Timeline,
    text: String,
    /// What happened, in a sentence.
    why: &'static str,
}

impl LostEdits {
    /// Whether it has words that were in `place`.
    pub(crate) fn has_words_of(&self, place: Option<Timeline>) -> bool {
        self.wrote.iter().any(|wrote| Some(wrote.place) == place)
    }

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
                .map(|text| Wrote {
                    place,
                    text: text.to_owned(),
                    why: DELETED,
                })
                .into_iter()
                .collect(),
            gone: gif.into_iter().chain(files).collect(),
        });
    }

    /// Their words, to copy.
    fn text(&self) -> String {
        let texts: Vec<_> = self.wrote.iter().map(|w| w.text.as_str()).collect();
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

    /// The note: what happened, `then` what became of your words, and what is gone.
    fn note(&self, then: Option<String>) -> String {
        let mut why: Vec<_> = self.wrote.iter().map(|w| w.why).collect();
        if !self.gone.is_empty() {
            why.insert(0, DELETED);
        }
        let mut said = HashSet::new();
        why.retain(|why| said.insert(*why));
        let gone =
            (!self.gone.is_empty()).then(|| format!("Gone with it: {}.", self.gone.join(" and ")));
        let parts = [Some(why.join(" ")), then, gone];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
    }
}

/// Where the keys mustn't stay, looked at before the next draw.
#[derive(Default)]
pub(crate) struct KeysOfLost {
    /// The parts of an edit that went.
    edit: Vec<FocusHandle>,
    /// Where words of one went into the message box, and you haven't gone there yourself
    /// since: Enter there would send them.
    filled: Vec<Filled>,
}

/// A message box with words you didn't put there.
struct Filled {
    place: Timeline,
    /// What was open beside it as it came in sight, of what's open still; `None` until then.
    beside: Option<Beside>,
}

/// What may give the message box the keys as it closes.
struct Beside {
    layers: Vec<Layer>,
    /// What has the keys, if that isn't the window or the messages: a menu, say.
    keys: Option<FocusHandle>,
    /// The message box has them, and nothing had closed yet.
    went: bool,
}

impl Filled {
    fn new(place: Timeline) -> Self {
        let beside = None;
        Filled { place, beside }
    }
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
                self.keys_of_lost.filled.push(Filled::new(place));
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
        // Once you saw it and left that chat, it's a draft as any other.
        let mut filled = std::mem::take(&mut self.keys_of_lost.filled);
        filled.retain(|f| f.beside.is_none() || self.composer_showing(f.place).is_some());
        let mut seen = false;
        for filled in &mut filled {
            match self.box_in_sight(filled.place, window) {
                Some(_) => seen = true,
                None => filled.beside = None,
            }
        }
        self.keys_of_lost.filled = filled;
        if seen {
            // After whatever gives them back once this is drawn (`return_keys`).
            cx.defer_in(window, |this, window, cx| {
                let mut filled = std::mem::take(&mut this.keys_of_lost.filled);
                filled.retain_mut(|filled| this.minds_the_keys(filled, window, cx));
                this.keys_of_lost.filled = filled;
            });
        }
    }

    /// You clicked into the text of `target`'s message box: you're there yourself, whatever
    /// that click closed beside it.
    pub(crate) fn clicked_into(&mut self, target: ComposeTarget) {
        let place = self.timeline_of(target);
        (self.keys_of_lost.filled).retain(|filled| Some(filled.place) != place);
    }

    /// The message box that shows `place`, if you see it.
    fn box_in_sight(&self, place: Timeline, window: &Window) -> Option<ComposeTarget> {
        self.composer_showing(place)
            .filter(|target| self.composer_is_shown(*target, window))
    }

    /// The keys leave `filled` if it was given them, by being in sight again or by what
    /// closed beside it. Whether that may still happen: not once you went there yourself, or
    /// nothing is open that would.
    fn minds_the_keys(
        &self,
        filled: &mut Filled,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = self.box_in_sight(filled.place, window) else {
            return true;
        };
        let before = filled.beside.take();
        // Its own lists and menus are around it, and aren't it.
        let list = self.actions.is_some()
            || self.send_menu.is_open()
            || self.add_menu.is_open()
            || self.format_menu.is_open();
        if !list && self.keys_are_in(target, window, cx) {
            let given = before.as_ref().is_none_or(|before| {
                let closed = |l: &Layer| !self.is_open(*l, cx);
                before.layers.iter().any(closed)
                    || (before.keys.as_ref()).is_some_and(|keys| !keys.is_rendered(window))
            });
            if !given {
                // What a key closed just now is gone with the next draw.
                let unsure = before.filter(|before| !before.went);
                filled.beside = unsure.map(|before| Beside {
                    went: true,
                    ..before
                });
                if filled.beside.is_some() {
                    cx.notify();
                }
                return filled.beside.is_some();
            }
            window.focus(&self.focus, cx);
        }
        let messages = [ComposeTarget::Channel, ComposeTarget::Thread].map(|t| self.rows_focus(t));
        let mut keys = (window.focused(cx))
            .filter(|keys| *keys != self.focus && !messages.contains(&Some(keys)));
        let mut layers = self.open_beside_the_box(cx);
        if let Some(before) = before {
            // What you opened since is yours to close.
            layers.retain(|l| before.layers.contains(l));
            keys = (before.keys).and_then(|had| match had.is_rendered(window) {
                true => Some(had),
                false => keys,
            });
        }
        let any = keys.is_some() || !layers.is_empty();
        let went = false;
        filled.beside = Some(Beside { layers, keys, went });
        any
    }

    /// Put `text`, which wasn't sent, back into the message box of `place`. If that takes
    /// nothing now, the notice has it to copy, and says `why`. Whether it's in the box.
    pub(crate) fn put_back_unsent(
        &mut self,
        place: Timeline,
        text: &str,
        why: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        let went_in = self.put_back_draft(place, text, cx);
        if !went_in {
            let text = text.to_owned();
            let lost = self.lost_edits.get_or_insert_default();
            lost.wrote.push(Wrote { place, text, why });
            cx.notify();
        }
        went_in
    }

    /// What found no room in the message box, to copy. It has no time to be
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
        let notice = notice::render(self, "lost-edit", note, None, actions);
        Some(self.reached_from_dialogs(vec![notice]))
    }

    /// YAPP is about to close: what still waits to be copied goes into the drafts of where it
    /// was, before what's there. In a message box where an input method is in the middle of a
    /// word it doesn't, and stays to be copied ([`Self::keep_waiting_edits`]).
    pub(crate) fn keep_lost_edits(&mut self, cx: &mut Context<Self>) {
        let Some(mut lost) = self.lost_edits.take() else {
            return;
        };
        for wrote in std::mem::take(&mut lost.wrote).into_iter().rev() {
            if self.put_back_draft(wrote.place, &wrote.text, cx) {
                // It may not close after all.
                self.keys_of_lost.filled.push(Filled::new(wrote.place));
            } else {
                lost.wrote.insert(0, wrote);
            }
        }
        if !lost.wrote.is_empty() {
            self.lost_edits = Some(lost);
        }
        cx.notify();
    }

    /// What didn't go into its message box goes before what was just saved of that, for the
    /// next time YAPP opens.
    pub(crate) fn keep_waiting_edits(&mut self) {
        for wrote in self.lost_edits.iter().flat_map(|l| l.wrote.iter().rev()) {
            let typed = self.drafts.get(&self.client, wrote.place);
            (self.drafts).put(wrote.place, put_back(&wrote.text, &typed));
        }
    }

    pub(crate) fn copy_lost_edits(&mut self, cx: &mut Context<Self>) {
        if let Some(lost) = self.lost_edits.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(lost.text()));
            self.show_toast("Copied", None, cx);
        }
    }
}
