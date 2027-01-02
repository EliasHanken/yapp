//! The tabs of jobs, for tests of what's beside the chat.

use yapp_client_core::panels::{PanelPage, PanelShows};

use super::*;

impl Shell {
    /// `channel` has these `tabs`, and the first one's page is here with this `content`.
    pub(crate) fn pretend_tabs(
        &mut self,
        channel: ChannelId,
        tabs: Vec<PanelDto>,
        content: Option<Vec<WidgetNode>>,
        cx: &mut gpui::Context<Shell>,
    ) {
        self.client.pretend_server_has_panels(true);
        let now = OffsetDateTime::now_utc();
        if let Some((tab, content)) = tabs.first().zip(content) {
            let page = PanelPage {
                rev: 1,
                content,
                changed_at: now,
                sent_at: now,
                quiet_since: None,
                ahead: time::Duration::ZERO,
                job: None,
            };
            (self.panels.held).insert(PanelKey::from(tab), PanelShows::Page(page));
        }
        self.panels_listed(channel, tabs, cx);
        cx.notify();
    }
}
