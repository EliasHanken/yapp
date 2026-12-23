//! Pinned messages on the desktop: a Pin action on messages for those who may pin (owners
//! and admins in a workspace's channels, anyone in a conversation), and a panel listing
//! the open channel's pins, from the server. The open channel's pinned ids are kept to
//! show Pin or Unpin, loaded when it opens.

use gpui::{Context, Window};
use yapp_domain::{ChannelId, MessageId};

use crate::errors;
use crate::id_set::IdSet;
use crate::message_actions;
use crate::message_panel::{self, PINNED, PanelKind};
use crate::shell::{ModalKind, Shell};

/// The pinned messages of one channel, as last heard from the server (empty until the
/// first load answers).
pub(crate) struct PinnedHere {
    channel: ChannelId,
    ids: IdSet,
}

impl Shell {
    /// May you pin in the open channel?
    pub(crate) fn may_pin(&self) -> bool {
        self.channel.is_some() && message_actions::may_pin(self.moderator_role())
    }

    /// Learn which messages are pinned in `channel`, if you may pin there (others
    /// don't see the action, so they don't need to know).
    pub(crate) fn load_pinned(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if !self.may_pin() {
            self.pinned = None;
            return;
        }
        let here = self.pinned.get_or_insert_with(|| PinnedHere {
            channel,
            ids: IdSet::default(),
        });
        if here.channel != channel {
            *here = PinnedHere {
                channel,
                ids: IdSet::default(),
            };
        }
        let mark = here.ids.mark();
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.pins(channel).await });
        cx.spawn(async move |this, cx| {
            let pins = job.await;
            let _ = this.update(cx, |this, cx| match pins {
                Ok(Ok(messages)) => {
                    let Some(here) = this.pinned.as_mut().filter(|p| p.channel == channel) else {
                        return; // switched away meanwhile
                    };
                    let ids = messages.iter().map(|m| m.id).collect();
                    if !here.ids.apply_loaded(mark, ids) {
                        return this.load_pinned(channel, cx); // you pinned meanwhile
                    }
                    cx.notify();
                }
                Ok(Err(e)) => log::warn!("loading pinned messages: {e}"),
                Err(e) => log::warn!("loading pinned messages: {e}"),
            });
        })
        .detach();
    }

    pub(crate) fn is_pinned(&self, channel: ChannelId, message: MessageId) -> bool {
        self.pinned
            .as_ref()
            .is_some_and(|p| p.channel == channel && p.ids.contains(message))
    }

    fn mark_pinned(&mut self, channel: ChannelId, message: MessageId, on: bool) {
        if let Some(p) = self.pinned.as_mut().filter(|p| p.channel == channel) {
            p.ids.set(message, on);
        }
    }

    /// Pin or unpin: shown at once, undone if the server refuses.
    pub(crate) fn set_pinned(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        self.mark_pinned(channel, message, on);
        cx.notify();
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.pin_message(channel, message, on).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let what = if on { "Not pinned" } else { "Not unpinned" };
                match result {
                    Ok(Ok(())) => return this.look_again(cx),
                    Ok(Err(e)) => this.show_failure(Some(what), &e, cx),
                    Err(e) => this.show_problem(format!("{what}: {e}")),
                }
                this.mark_pinned(channel, message, !on);
                cx.notify();
            });
        })
        .detach();
    }

    /// The open channel's pinned messages, listed from the server.
    pub(crate) fn open_pins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Pins) {
            return self.close_modal(window, cx);
        }
        let Some(channel) = self.channel else {
            return;
        };
        let (client, entries, tz) = (self.client.clone(), self.channel_entries(), self.tz.clone());
        let job = self.rt.spawn(async move { client.pins(channel).await });
        let load = async move {
            match job.await {
                Ok(Ok(messages)) => Ok(messages
                    .iter()
                    .filter_map(|m| {
                        let place = entries.iter().find(|e| e.id == m.channel_id);
                        message_panel::server_row(m, place, &tz)
                    })
                    .collect()),
                Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            }
        };
        let kind = PanelKind {
            removable: self.may_pin(),
            from_a_message: self.may_pin(),
            ..PINNED
        };
        let unpin = |this: &mut Shell, channel, message, cx: &mut Context<Shell>| {
            this.set_pinned(channel, message, false, cx)
        };
        self.open_message_panel(ModalKind::Pins, kind, load, unpin, window, cx);
    }
}
