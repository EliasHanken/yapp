//! Mentions in the desktop app: who can read the open channel, fetched for the `@`
//! suggestions in the composer (matched by the composer's action engine, see
//! `suggestions.rs`) and for the people on apps' cards (`app_nodes.rs`).

use gpui::Context;
use yapp_domain::ChannelId;

use crate::shell::Shell;

impl Shell {
    /// Fetch who can read `channel`, for suggestions. Kept from the last fetch meanwhile;
    /// without it there are no suggestions.
    pub(crate) fn load_channel_people(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.channel_members(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(people)) => {
                    this.channel_people.insert(channel, people);
                    // A card may show some of them.
                    cx.notify();
                }
                Ok(Err(e)) => log::warn!("loading who can read a channel: {e}"),
                Err(e) => log::warn!("loading who can read a channel: {e}"),
            });
        })
        .detach();
    }
}
