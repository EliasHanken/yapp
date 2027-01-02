//! What has the place beside the chat, how wide that is, and the way back from it.

use gpui::{AnyElement, App, Context, FocusHandle, IntoElement as _, Window};

use super::cards::Card;
use crate::shell::Shell;
use crate::thread_panel::{NARROWEST, PANEL_WIDTH};

/// The widest a page gets there, and how much of the room for both it has up to that.
const WIDEST: f32 = 560.0;
const PART: f32 = 0.5;

/// How wide a page that's at most so wide is beside the chat, with `room` points for the two.
/// `None`: they don't both fit, and the page is in the chat's place until it's closed.
fn beside(room: f32, widest: f32) -> Option<f32> {
    let left = room - NARROWEST;
    (left >= NARROWEST).then(|| left.min(widest))
}

impl Shell {
    /// What's open beside the chat, by what it came from: a thread, or the page of a job.
    pub(crate) fn what_is_beside(&self) -> Option<Card> {
        if let Some(root) = self.thread.as_ref().and_then(|t| t.root_row.as_ref()) {
            return Some(Card::Thread(root.local_id));
        }
        self.doc_beside_the_chat().or_else(|| self.panel_card())
    }

    /// Whether a page is there, not a thread.
    pub(crate) fn page_is_beside_the_chat(&self) -> bool {
        self.panel_beside_the_chat().is_some() || self.doc_beside_the_chat().is_some()
    }

    /// Whether Escape is for the page before what you write in the chat: that's under it, or
    /// doesn't have the keys.
    pub(crate) fn page_goes_first(&self, window: &Window, cx: &App) -> bool {
        let in_the_box = self.composer_focus.contains_focused(window, cx);
        self.page_is_beside_the_chat()
            && (self.side_covers_the_chat() || !(in_the_box || self.writing_somewhere(window, cx)))
    }

    /// Whether the page that goes back into `card` is still there to be drawn.
    pub(super) fn has_page_of(&self, card: &Card) -> bool {
        match card {
            // Without its tab there's nothing to draw.
            Card::Job(key, _) => {
                self.panel_that_leaves().as_ref() == Some(card) && self.panel_here(key).is_some()
            }
            Card::Doc(..) => self.doc_that_leaves().as_ref() == Some(card),
            Card::Thread(id) => {
                let root = self
                    .thread_leaves
                    .as_ref()
                    .and_then(|t| t.root_row.as_ref());
                root.is_some_and(|root| root.local_id == *id)
            }
            Card::Picture(..) => false,
        }
    }

    /// What was open beside the chat, while it goes back.
    pub(crate) fn render_page_that_leaves(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match &self.beside.leaves.as_ref()?.card {
            Card::Job(..) => self.render_leaving_panel(window, cx),
            Card::Doc(..) => Some(self.doc_to_draw_beside()?.into_any_element()),
            Card::Thread(_) => self.render_leaving_thread(window, cx),
            Card::Picture(..) => None,
        }
    }

    /// How wide what's open beside the chat is, if there's room for both.
    pub(crate) fn width_beside_the_chat(&self) -> Option<f32> {
        let room = self.room_of_the_channel();
        let widest = match self.thread {
            Some(_) => PANEL_WIDTH,
            None => (room * PART).clamp(PANEL_WIDTH, WIDEST),
        };
        beside(room, widest)
    }

    /// Whether what's open beside the chat is in the chat's place.
    pub(crate) fn side_covers_the_chat(&self) -> bool {
        let open = self.thread.is_some() || self.page_is_beside_the_chat();
        open && !self.call_fills() && self.width_beside_the_chat().is_none()
    }

    /// How wide the details are, if they're shown.
    pub(super) fn details_width(&self) -> f32 {
        match self.left_at.details_open && self.room_for_details() {
            true => self.theme.layout.inspector_width,
            false => 0.0,
        }
    }

    /// Call with each draw: what's beside the chat may be another than at the last one.
    pub(crate) fn settle_beside_chat(&mut self, window: &Window, cx: &mut Context<Self>) {
        // With a call in view, the call is beside the chat.
        if self.chat_is().is_some() {
            self.panel_takes_the_chats_place();
            self.doc_beside_leaves(cx);
        }
        let wide = self
            .width_beside_the_chat()
            .unwrap_or(self.room_of_the_channel());
        self.doc_beside_is_as_wide(wide, cx);
        let in_sight = !self.page_open() && self.gone.is_none();
        let open = self.what_is_beside();
        let room = match (&open, self.chat_is()) {
            (Some(_), None) => self.width_beside_the_chat().unwrap_or(0.0),
            _ => self.details_width(),
        };
        // With a call in view nothing goes its way here.
        let open = open.filter(|_| self.chat_is().is_none());
        // As a call comes into view or goes, what's open stays as it is.
        let call = self.chat_is().is_some();
        let turned = std::mem::replace(&mut self.beside.call_in_view, call) != call;
        let still = turned || cx.reduce_motion();
        let now = cx.background_executor().now();
        let channel = self.channel.filter(|_| in_sight);
        self.beside.follow(channel, open, room, still, now);
        if self.beside.card_keys.is_rendered(window) {
            self.beside.looks_for_card = false;
        }
        if self.beside.leaves.is_none() {
            self.thread_leaves = None;
            self.forget_leaving_panel();
            self.forget_leaving_doc(cx);
        }
        if self.beside.moves() {
            // Only these two are drawn again for it: the page, and the card it came from.
            let parts = [&self.sections.side, &self.sections.messages].map(|part| part.entity_id());
            window.on_next_frame(move |_, cx| parts.into_iter().for_each(|part| cx.notify(part)));
        }
    }

    /// Close the page beside the chat. The keys go to the card it goes back into, or to the
    /// message box if that isn't in sight.
    pub(crate) fn close_page_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let card = self.what_is_beside();
        // What came over a covered chat may have pushed the card away. That's known once the chat
        // is drawn (`card_is_gone`).
        let covered = self.side_covers_the_chat();
        self.beside.looks_for_card = covered;
        self.leave_panel(cx);
        self.doc_beside_leaves(cx);
        match covered || card.is_some_and(|card| self.beside.cards.is_seen(&card)) {
            true => window.focus(&self.beside.card_keys, cx),
            false => self.focus_composer(window, cx),
        }
        cx.notify();
    }

    /// Whether what `had_the_keys` is the card of a page you just closed, and the chat that was
    /// under it is drawn without that card.
    pub(crate) fn card_is_gone(&mut self, had_the_keys: Option<&FocusHandle>) -> bool {
        had_the_keys == Some(&self.beside.card_keys)
            && std::mem::take(&mut self.beside.looks_for_card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_leaves_the_chat_enough_or_has_its_place() {
        assert_eq!(beside(1200.0, 560.0), Some(560.0));
        assert_eq!(
            beside(700.0, 560.0),
            Some(400.0),
            "the chat keeps its least"
        );
        assert_eq!(beside(599.0, 560.0), None);
    }
}
