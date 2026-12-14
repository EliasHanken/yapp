//! Muting channels and conversations in the desktop app: a muted row is dimmed and
//! shows only mentions of you. The setting lives on the server, so the change reaches
//! the sidebar (here and on your other devices) through the channel list.

use gpui::Context;
use yapp_domain::ChannelId;

use crate::errors;
use crate::shell::Shell;

impl Shell {
    /// Did you mute `channel` (a workspace channel or a conversation)?
    pub(crate) fn is_muted(&self, channel: ChannelId) -> bool {
        let channels = self.workspaces.iter().flat_map(|w| &w.channels);
        channels
            .map(|c| (c.id, c.muted))
            .chain(self.directs.iter().map(|d| (d.id, d.muted)))
            .any(|(id, muted)| id == channel && muted)
    }

    /// Mute the open channel or conversation, or unmute it.
    pub(crate) fn toggle_muted(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let on = !self.is_muted(channel);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_muted(channel, on).await });
        cx.spawn(async move |this, cx| {
            let error = match job.await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => errors::user_message(&e, "the server"),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                let what = if on { "muted" } else { "unmuted" };
                this.composer_error = Some(format!("Not {what}: {error}"));
                cx.notify();
            });
        })
        .detach();
    }
}
