//! Saved messages on the desktop: a Save action on each sent message, and a panel
//! listing them (from the server, so every device sees the same list). Which messages
//! are saved is kept here to show the action's state, refreshed on each connection.

use std::collections::HashSet;

use gpui::{Context, Window};
use yapp_domain::{ChannelId, MessageId};

use crate::errors;
use crate::message_panel::{self, SAVED};
use crate::shell::{ModalKind, Shell};

/// The saved messages' ids, as last heard from the server.
pub(crate) type SavedIds = HashSet<MessageId>;

impl Shell {
    /// Ask the server which messages are saved.
    pub(crate) fn load_saved_ids(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.saved().await });
        cx.spawn(async move |this, cx| {
            let saved = job.await;
            let _ = this.update(cx, |this, cx| match saved {
                Ok(Ok(messages)) => {
                    this.saved_ids = messages.iter().map(|m| m.id).collect();
                    cx.notify();
                }
                Ok(Err(e)) => log::warn!("loading saved messages: {e}"),
                Err(e) => log::warn!("loading saved messages: {e}"),
            });
        })
        .detach();
    }

    pub(crate) fn is_saved(&self, message: MessageId) -> bool {
        self.saved_ids.contains(&message)
    }

    /// Save or unsave: shown at once, undone if the server refuses.
    pub(crate) fn set_saved(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        if on {
            self.saved_ids.insert(message);
        } else {
            self.saved_ids.remove(&message);
        }
        cx.notify();
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.save_message(channel, message, on).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let error = match result {
                    Ok(Ok(())) => return,
                    Ok(Err(e)) => errors::user_message(&e, "the server"),
                    Err(e) => e.to_string(),
                };
                if on {
                    this.saved_ids.remove(&message);
                } else {
                    this.saved_ids.insert(message);
                }
                let what = if on { "saved" } else { "unsaved" };
                this.composer_error = Some(format!("Not {what}: {error}"));
                cx.notify();
            });
        })
        .detach();
    }

    /// The saved messages panel, listed from the server.
    pub(crate) fn open_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Saved) {
            return self.close_modal(window, cx);
        }
        let (client, entries, tz) = (self.client.clone(), self.channel_entries(), self.tz.clone());
        let job = self.rt.spawn(async move { client.saved().await });
        let load = async move {
            match job.await {
                Ok(Ok(messages)) => Ok(messages
                    .iter()
                    .map(|m| {
                        let place = entries.iter().find(|e| e.id == m.channel_id);
                        message_panel::server_row(m, place, &tz)
                    })
                    .collect()),
                Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            }
        };
        let unsave = |this: &mut Shell, channel, message, cx: &mut Context<Shell>| {
            this.set_saved(channel, message, false, cx)
        };
        self.open_message_panel(ModalKind::Saved, SAVED, load, unsave, window, cx);
    }
}
