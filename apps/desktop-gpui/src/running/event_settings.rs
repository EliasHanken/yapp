//! "Events" on the Channels page (docs/plans/2026-12-22-events.md): who may make one in this
//! workspace, for those who manage its settings.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{EventMakers, WorkspaceId};

use super::pages::EVENTS;
use super::saved_on_press::SavedOnPress;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

/// Who may make one, with the label.
const WHO: [(EventMakers, &str); 2] = [
    (EventMakers::Everyone, "Everyone"),
    (EventMakers::Moderators, "Moderators and up"),
];

pub(super) struct EventSettings {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    who: SavedOnPress<EventMakers>,
}

impl EventSettings {
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let from = client.clone();
        let ask = async move { from.event_makers(workspace).await };
        let who = SavedOnPress::read(&rt, ask, |this: &mut Self| &mut this.who, cx);
        EventSettings {
            theme,
            rt,
            client,
            workspace,
            who,
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn save(&mut self, who: EventMakers, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.workspace);
        let ask = async move { client.set_event_makers(ws, who).await };
        self.who.save(who, &self.rt, ask, |this| &mut this.who, cx);
    }

    fn render_choices(&self, now: EventMakers, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let who = segmented("event-makers", "Who can make events", &t).children(
            WHO.into_iter().enumerate().map(|(i, (who, label))| {
                segment(("event-makers", i), label, who == now, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.save(who, cx)))
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Who can make them"),
            )
            .child(who)
    }
}

impl Render for EventSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.who.render(
            EVENTS,
            "Everyone means everyone who may write in the channel. Those already made stay \
             when you change this.",
            &self.theme,
            |now| self.render_choices(now, cx),
        )
    }
}
