//! Where a reply goes. There is one Reply: the line above what you write says who you
//! answer and whether it's said here or in the thread under that message, and it can be
//! flipped until it's sent (⇧⌘T, or a click) with the text left where it is. A message
//! that already has a thread starts with the thread picked. Once a reply went into a
//! thread, the thread opens beside the channel, so you see where it is; the caret stays
//! where you were writing.
//!
//! No agent reads a thread, so while the field asks one the answer goes here, and there's
//! nothing to choose.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::composer::{Answer, ChipMessage};
use yapp_domain::MessageId;

use crate::composer::ComposeTarget;
use crate::replies::preview;
use crate::segmented::{segment, segmented};
use crate::shell::Shell;
use crate::thread_summary::can_start_thread;
use crate::ui::tooltip::{Tips as _, Tooltip};

/// Where the next send goes: what it quotes and the thread it's in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Goes {
    pub(crate) reply_to: Option<MessageId>,
    pub(crate) thread_root: Option<MessageId>,
}

/// An answer to `row` (its message `id`), written in the channel: with its thread to
/// choose where it can have one, picked when the talk about it is already there.
fn in_channel(row: &MessageView, message: ChipMessage, server_has_threads: bool) -> Answer {
    let id = message.id;
    if can_start_thread(row, server_has_threads) {
        let has_replies = row.thread.as_ref().is_some_and(|t| t.reply_count > 0);
        return Answer::with_thread(message, id, has_replies);
    }
    match row.thread_root.filter(|_| server_has_threads) {
        // A thread's reply that shows in the channel too.
        Some(root) => Answer::with_thread(message, root, true),
        None => Answer::here(message),
    }
}

impl Shell {
    /// Answer `row` with the next message sent from `target`'s composer.
    pub(crate) fn start_reply(
        &mut self,
        target: ComposeTarget,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = row.id else { return };
        let threads = self.client.server_has_threads();
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let message = ChipMessage {
            id,
            author: row.author.display_name.clone(),
            snippet: preview(&row.body, &row.attachments, row.gif.is_some()),
        };
        composer.reply_to(match target {
            ComposeTarget::Channel => in_channel(row, message, threads),
            // Already in its thread; "Also send to" says it in the channel as well.
            ComposeTarget::Thread => Answer::here(message),
        });
        self.focus_composer_of(target, window, cx);
        cx.notify();
    }

    /// Where `target`'s next send goes.
    pub(crate) fn goes(&self, target: ComposeTarget) -> Goes {
        let answer = self.composer(target).and_then(|c| c.replying_to());
        if self.is_order(target) {
            return Goes {
                reply_to: answer.map(|a| a.message.id),
                thread_root: None,
            };
        }
        let own_thread = self.timeline_of(target).and_then(|t| t.thread_root());
        Goes {
            reply_to: answer.and_then(|a| a.quotes()),
            thread_root: own_thread.or(answer.and_then(|a| a.thread_root())),
        }
    }

    /// Whether what `target`'s composer sends is for an agent.
    pub(crate) fn is_order(&self, target: ComposeTarget) -> bool {
        target == ComposeTarget::Channel && self.asks_agent().is_some()
    }

    /// Say the reply being written in the thread, or here; you go on writing it.
    fn send_reply_in_thread(
        &mut self,
        in_thread: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.go_in_thread(in_thread);
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// ⇧⌘T: while replying, flip where the reply goes; else a thread under the newest
    /// message here.
    pub(crate) fn thread_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_use_thread_key() {
            return;
        }
        match self.composer.replying_to() {
            Some(_) if self.is_order(ComposeTarget::Channel) => {}
            Some(answer) if answer.may_go_in_thread() => {
                let in_thread = answer.thread_root().is_none();
                self.bring_chat_back(cx);
                self.send_reply_in_thread(in_thread, window, cx)
            }
            _ => self.thread_on_last(window, cx),
        }
    }

    /// The channel's reply went into a thread: show that thread beside it, the caret
    /// staying here. Nothing when it's open already, or its message isn't held.
    pub(crate) fn show_answered_thread(
        &mut self,
        target: ComposeTarget,
        goes: Goes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (ComposeTarget::Channel, Some(root), Some(channel)) =
            (target, goes.thread_root, self.channel)
        else {
            return;
        };
        let open = (self.thread.as_ref()).is_some_and(|t| t.shows(channel, root));
        if !open && let Ok(Some(row)) = self.client.message(root) {
            self.open_thread(&row, window, cx);
            self.focus_composer(window, cx);
        }
    }

    /// "Here" and "In a thread" on the reply line, where there's a choice.
    pub(crate) fn render_reply_place(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let answer = self.composer(target)?.replying_to()?;
        if !answer.may_go_in_thread() || self.is_order(target) {
            return None;
        }
        let t = self.theme;
        let picked = answer.thread_root().is_some();
        let choice = |id: &'static str, label, in_thread| {
            segment(id, label, picked == in_thread, &t)
                .debug_selector(move || id.to_owned())
                // As wide as its words: in equal shares the longer one is cut off.
                .flex_auto()
                .py(gpui::px(1.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.send_reply_in_thread(in_thread, window, cx)
                }))
        };
        let strip = segmented("reply-place", "Where your reply goes", &t)
            .tip(Tooltip::with_keys(
                "Switch",
                Some(crate::keys::THREAD_ON_LAST.shown()),
                t,
            ))
            .child(choice("reply-here", "Here", false))
            .child(choice("reply-in-thread", "In a thread", true));
        Some(div().flex_none().child(strip).into_any_element())
    }
}

#[cfg(test)]
mod tests;
