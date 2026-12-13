//! Editing and deleting messages from the chat: Edit puts a message's text in the
//! composer (Enter saves, Escape cancels; Up in an empty composer edits your newest
//! message); Delete asks for a second click.

use gpui::{Context, Window};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, MessageBody, MessageId};

use crate::errors;
use crate::message_actions::last_editable;
use crate::shell::Shell;

/// The message the composer is editing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Editing {
    pub channel: ChannelId,
    pub message: MessageId,
}

/// How far back Up looks for your newest message.
const EDIT_LOOKBACK: usize = 50;

impl Shell {
    pub(crate) fn start_edit(
        &mut self,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(message)) = (self.channel, row.id) else {
            return;
        };
        self.editing = Some(Editing { channel, message });
        self.composer_error = None;
        self.confirm_delete = None;
        let body = row.body.clone();
        self.composer.update(cx, |c, cx| c.set_text(body, cx));
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Up in an empty composer: edit your newest message here.
    pub(crate) fn edit_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let me = self.client.user().id;
        let Some(list) = self.list.as_mut() else {
            return;
        };
        let len = list.len();
        let rows: Vec<MessageView> = (len.saturating_sub(EDIT_LOOKBACK)..len)
            .filter_map(|i| list.row(i))
            .collect();
        if let Some(row) = last_editable(&rows, me).cloned() {
            self.start_edit(&row, window, cx);
        }
    }

    pub(crate) fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.composer_error = None;
            self.composer.update(cx, |c, cx| c.clear(window, cx));
            cx.notify();
        }
    }

    /// Enter while editing: save the new text. The draft stays until the server accepts it.
    pub(crate) fn save_edit(
        &mut self,
        editing: Editing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).text().to_string();
        if let Err(e) = MessageBody::parse(&text) {
            self.composer_error = Some(format!("Can't save: {e}"));
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .edit_message(editing.channel, editing.message, &text)
                .await
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                match result {
                    Ok(Ok(())) => {
                        if s.editing == Some(editing) {
                            s.editing = None;
                            s.composer.update(cx, |c, cx| c.clear(window, cx));
                        }
                    }
                    Ok(Err(e)) => {
                        s.composer_error = Some(format!(
                            "Not saved: {}",
                            errors::user_message(&e, "the server")
                        ))
                    }
                    Err(e) => s.composer_error = Some(format!("Not saved: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Delete on a message: the first click asks, the second deletes.
    pub(crate) fn delete_row(&mut self, row: &MessageView, cx: &mut Context<Self>) {
        let (Some(channel), Some(message)) = (self.channel, row.id) else {
            return;
        };
        if self.confirm_delete != Some(row.local_id) {
            self.confirm_delete = Some(row.local_id);
            cx.notify();
            return;
        }
        self.confirm_delete = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.delete_message(channel, message).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                let err = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(e) = err {
                    s.composer_error = Some(format!("Not deleted: {e}"));
                }
                cx.notify();
            });
        })
        .detach();
    }
}
