//! What you had written in an edit whose message was deleted: it goes into the message box
//! of that chat or thread if nothing is there, and else a notice has it to copy, until you do
//! or close it. Nothing of it is sent, or copied, by itself. The same notice has what wasn't
//! sent and couldn't go back into its message box.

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
const NOT_BACK: &str =
    "What wasn't sent couldn't go back in the message box while you were typing.";

/// What edits had, whose messages were deleted, and what wasn't sent and found no way back
/// into its message box.
#[derive(Default)]
pub(crate) struct LostEdits {
    /// What became of them, each said once.
    why: Vec<&'static str>,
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
            why: vec![DELETED],
            wrote: wrote
                .map(|text| (place, text.to_owned()))
                .into_iter()
                .collect(),
            gone: gif.into_iter().chain(files).collect(),
        });
    }

    /// `text`, which wasn't sent from `place` and isn't in its message box.
    fn not_back(place: Timeline, text: &str) -> Self {
        LostEdits {
            why: vec![NOT_BACK],
            wrote: vec![(place, text.to_owned())],
            gone: Vec::new(),
        }
    }

    /// Their words, to copy.
    fn text(&self) -> String {
        let texts: Vec<_> = self.wrote.iter().map(|(_, text)| text.as_str()).collect();
        texts.join("\n\n")
    }

    fn join(&mut self, more: LostEdits) {
        for why in more.why {
            if !self.why.contains(&why) {
                self.why.push(why);
            }
        }
        self.wrote.extend(more.wrote);
        for what in more.gone {
            if !self.gone.contains(&what) {
                self.gone.push(what);
            }
        }
    }

    /// The note: why they're here, `then` what became of your words, and what is gone.
    fn note(&self, then: Option<String>) -> String {
        let gone =
            (!self.gone.is_empty()).then(|| format!("Gone with it: {}.", self.gone.join(" and ")));
        let parts = [Some(self.why.join(" ")), then, gone];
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

    /// `text` wasn't sent from `timeline`: put it back in its draft, or, if an input method is
    /// in the middle of a word there, keep it in the notice to copy. Whether it's back.
    pub(crate) fn put_back_unsent(
        &mut self,
        timeline: Timeline,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let back = self.put_back_draft(timeline, text, cx);
        if !back {
            let lost = LostEdits::not_back(timeline, text);
            self.lost_edits.get_or_insert_default().join(lost);
            cx.notify();
        }
        back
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
        Some(notice::render(t, "lost-edit", note, None, actions))
    }

    /// YAPP is about to close: what still waits to be copied goes into the drafts of where it
    /// was, before what's there. In a message box where an input method is in the middle of a
    /// word it doesn't, and stays to be copied ([`Self::keep_waiting_edits`]).
    pub(crate) fn keep_lost_edits(&mut self, cx: &mut Context<Self>) {
        let Some(mut lost) = self.lost_edits.take() else {
            return;
        };
        for (place, text) in std::mem::take(&mut lost.wrote).into_iter().rev() {
            if self.put_back_draft(place, &text, cx) {
                // It may not close after all.
                self.keys_of_lost.filled.push(Filled::new(place));
            } else {
                lost.wrote.insert(0, (place, text));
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
        for (place, text) in self.lost_edits.iter().flat_map(|l| l.wrote.iter().rev()) {
            let typed = self.drafts.get(&self.client, *place);
            self.drafts.put(*place, put_back(text, &typed));
        }
    }

    pub(crate) fn copy_lost_edits(&mut self, cx: &mut Context<Self>) {
        if let Some(lost) = self.lost_edits.take() {
            cx.write_to_clipboard(ClipboardItem::new_string(lost.text()));
            self.show_toast("Copied", None, cx);
        }
    }
}
