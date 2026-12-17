//! Muting channels and conversations in the desktop app: a muted row is dimmed and
//! shows only mentions of you. The setting lives on the server, so the change reaches
//! the sidebar (here and on your other devices) through the channel list.

use std::rc::Rc;

use gpui::Context;
use yapp_domain::ChannelId;

use crate::shell::Shell;
use crate::ui::toast::OnUndo;

impl Shell {
    /// Did you mute `channel` (a workspace channel or a conversation)?
    pub(crate) fn is_muted(&self, channel: ChannelId) -> bool {
        let channels = self.workspaces.iter().flat_map(|w| &w.channels);
        channels
            .map(|c| (c.id, c.muted))
            .chain(self.directs.iter().map(|d| (d.id, d.muted)))
            .any(|(id, muted)| id == channel && muted)
    }

    /// Mute the open channel or conversation, or unmute it; a toast offers Undo.
    pub(crate) fn toggle_muted(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else {
            return;
        };
        let on = !self.is_muted(channel);
        self.set_muted(channel, on, cx);
        let name = self
            .current_channel()
            .map_or_else(|| self.current_title(), crate::voice::prose_name);
        let text = match on {
            true => format!("Muted {name}"),
            false => format!("Unmuted {name}"),
        };
        let undo: OnUndo<Self> = Rc::new(move |this, _, cx| this.set_muted(channel, !on, cx));
        self.show_toast(text, Some(undo), cx);
    }

    /// Mute `channel` (`on`) or unmute it.
    fn set_muted(&mut self, channel: ChannelId, on: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_muted(channel, on).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let what = if on { "Not muted" } else { "Not unmuted" };
                match result {
                    Ok(Ok(())) => return,
                    Ok(Err(e)) => this.show_failure(Some(what), &e, cx),
                    Err(e) => this.show_problem(format!("{what}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
