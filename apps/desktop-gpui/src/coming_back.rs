//! Coming back to where you were: the channel you had open in each workspace, the place
//! you were reading in it, and the details panel open or closed.
//!
//! The channels and the panel outlast a restart ([`LeftAt`]); places last while the app
//! runs, as one from yesterday would only hide today's talk. A conversation is
//! never what the app starts on (see [`LeftAt`]).
//!
//! [`LeftAt`]: yapp_client_core::LeftAt

#[cfg(test)]
mod shell_tests;

use gpui::{Context, ListOffset, Pixels, Window};
use yapp_client_core::cache::WorkspaceView;
use yapp_domain::ChannelId;

use crate::shell::{ModalKind, Shell};
use crate::watch_and_talk::chat_place::Chat;

/// How wide the window is at least where the details are beside the chat.
const DETAILS_FROM: f32 = 900.0;

/// Where you were reading in a channel: the row at the top of the list, and how much of
/// it was scrolled past.
pub(crate) struct Place {
    local_id: i64,
    offset: Pixels,
}

impl Shell {
    /// The channel to open in workspace `ws`: the one you had open there last, else its
    /// first.
    pub(crate) fn channel_left_in(&self, ws: usize) -> Option<ChannelId> {
        let ws = self.workspaces.get(ws)?;
        let left = self.left_at.channel(ws.id);
        left.filter(|id| ws.channels.iter().any(|c| c.id == *id))
            .or_else(|| Some(ws.channels.first()?.id))
    }

    /// Where you were last: the workspace, and its channel. `None` if you've been
    /// nowhere yet, or it has gone.
    pub(crate) fn left_in(&self) -> Option<(usize, ChannelId)> {
        let last = self.left_at.workspace?;
        let ws = self.workspaces.iter().position(|w| w.id == last)?;
        Some((ws, self.channel_left_in(ws)?))
    }

    /// `channel` opened: ⌘K offers it again, and the app opens onto it next time unless
    /// it's a conversation.
    pub(crate) fn note_left_at(&mut self, channel: ChannelId) {
        let in_it = |w: &&WorkspaceView| w.channels.iter().any(|c| c.id == channel);
        let ws = self.workspaces.iter().find(in_it).map(|w| w.id);
        let went = self.left_at.went_to(channel);
        let opened = ws.is_some_and(|ws| self.left_at.opened(ws, channel));
        if went || opened {
            self.keep_left_at();
        }
    }

    /// Where you were before here, last first.
    pub(crate) fn been(&self) -> Vec<ChannelId> {
        let been = self.left_at.been().iter().copied();
        been.filter(|c| Some(*c) != self.channel).collect()
    }

    /// ⌃Tab: the last place you were, and from there back again. From a page over the
    /// channel (For you, Friends), that channel. Not while something covers the window, or
    /// ⇧⌘J's list is open.
    pub(crate) fn go_to_last_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.modal_is(ModalKind::Settings) && self.confirming.is_none();
        if (self.window_covered() && !settings) || self.actions.is_some() {
            return cx.propagate();
        }
        let under_a_page = self.channel.filter(|_| self.page_open());
        let there = |c: &ChannelId| self.is_listed(*c);
        let last = under_a_page.or_else(|| self.been().into_iter().find(there));
        if let Some(channel) = last {
            self.go_and_write(window, cx, move |this, cx| this.select_channel(channel, cx));
        }
    }

    /// Whether `channel` is a channel or conversation of yours still.
    fn is_listed(&self, channel: ChannelId) -> bool {
        let mut channels = self.workspaces.iter().flat_map(|w| w.channels.iter());
        channels.any(|c| c.id == channel) || self.directs.iter().any(|d| d.id == channel)
    }

    /// Whether the details can be beside the chat: not in a narrow window, nor in For you,
    /// nor where a thread, something large or the chat beside a call has the room.
    pub(crate) fn room_for_details(&self) -> bool {
        self.window_is.width >= DETAILS_FROM
            && self.what_is_beside().is_none()
            && !self.in_for_you()
            && !self.watching_large()
            && !matches!(self.chat_is(), Some(Chat::Beside(_)))
    }

    /// Show or hide the details panel, and keep it so. Where it has no room, say that.
    pub(crate) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        if !self.room_for_details() {
            return self.show_toast("There's no room for the details now", None, cx);
        }
        self.left_at.details_open = !self.left_at.details_open;
        self.going_on.forget();
        self.keep_left_at();
        cx.notify();
    }

    pub(crate) fn keep_left_at(&self) {
        // Benchmarks and fixtures start the same every time.
        if self.fixture {
            return;
        }
        if let Err(e) = self.client.keep_left_at(&self.left_at) {
            log::warn!("keeping where you were: {e}");
        }
    }

    /// Leaving the open channel: keep the place you're at, if you'd scrolled up from its
    /// newest message.
    pub(crate) fn keep_place(&mut self) {
        let (Some(channel), Some(list)) = (self.channel, self.list.as_mut()) else {
            return;
        };
        self.places.remove(&channel);
        if list.state.is_following_tail() {
            return;
        }
        let top = list.state.logical_scroll_top();
        if let Some(row) = list.row(top.item_ix) {
            let place = Place {
                local_id: row.local_id,
                offset: top.offset_in_item,
            };
            self.places.insert(channel, place);
        }
    }

    /// Back in `channel`, whose list just opened at its newest: go to the place you were.
    pub(crate) fn return_to_place(&mut self, channel: ChannelId) {
        let (Some(place), Some(list)) = (self.places.remove(&channel), self.list.as_ref()) else {
            return;
        };
        if let Ok(Some(ix)) = list.view.position_of(place.local_id) {
            list.state.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: place.offset,
            });
        }
    }

    /// `channel` is opened for its newest message (its notification): not at the place
    /// you were.
    pub(crate) fn forget_place(&mut self, channel: ChannelId) {
        self.places.remove(&channel);
    }
}
