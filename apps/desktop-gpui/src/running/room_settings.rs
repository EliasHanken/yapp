//! "Voice rooms" on the Channels page (docs/plans/2026-12-22-temporary-rooms.md): who may
//! make a temporary voice room in this workspace, and how many may be open at once, for
//! those who manage its settings.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{RoomMakers, WorkspaceId};
use yapp_protocol::rooms::RoomSettingsDto;

use super::pages::VOICE_ROOMS;
use super::saved_on_press::SavedOnPress;
use crate::segmented::{segment, segmented};
use crate::theme::Theme;

/// Who may make one, with the label.
const WHO: [(RoomMakers, &str); 3] = [
    (RoomMakers::Everyone, "Everyone"),
    (RoomMakers::Moderators, "Moderators and up"),
    (RoomMakers::Nobody, "Nobody"),
];

/// How many may be open at once, as offered.
const MOST_OPEN: [u32; 6] = [1, 3, 5, 10, 20, 50];

/// The numbers to offer when it's `current`: [`MOST_OPEN`], with `current` in its place if
/// it isn't among them.
fn most_open_choices(current: u32) -> Vec<u32> {
    let mut choices = MOST_OPEN.to_vec();
    if let Err(at) = choices.binary_search(&current) {
        choices.insert(at, current);
    }
    choices
}

pub(super) struct RoomSettings {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    settings: SavedOnPress<RoomSettingsDto>,
}

impl RoomSettings {
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let from = client.clone();
        let ask = async move { from.room_settings(workspace).await };
        let settings = SavedOnPress::read(&rt, ask, |this: &mut Self| &mut this.settings, cx);
        RoomSettings {
            theme,
            rt,
            client,
            workspace,
            settings,
        }
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Save what `change` makes of the settings.
    fn save(&mut self, change: impl FnOnce(&mut RoomSettingsDto), cx: &mut Context<Self>) {
        let Some(mut new) = self.settings.kept() else {
            return;
        };
        change(&mut new);
        let (client, ws) = (self.client.clone(), self.workspace);
        let ask = async move { client.set_room_settings(ws, new).await };
        self.settings
            .save(new, &self.rt, ask, |this| &mut this.settings, cx);
    }

    fn render_choices(&self, now: &RoomSettingsDto, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(text);
        let who = segmented("room-makers", "Who can start one", &t).children(
            WHO.into_iter().enumerate().map(|(i, (who, label))| {
                segment(("room-makers", i), label, who == now.who, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.save(|s| s.who = who, cx)))
            }),
        );
        let most = segmented("rooms-open", "How many can be open at once", &t).children(
            most_open_choices(now.max_open)
                .into_iter()
                .enumerate()
                .map(|(i, n)| {
                    segment(("rooms-open", i), n.to_string(), n == now.max_open, &t).on_click(
                        cx.listener(move |this, _, _, cx| this.save(|s| s.max_open = n, cx)),
                    )
                }),
        );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(heading("Who can start one"))
            .child(who)
            .child(heading("How many can be open at once"))
            .child(most)
    }
}

impl Render for RoomSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settings.render(
            VOICE_ROOMS,
            "A room someone starts for now, one each. It ends 3 minutes after everyone has \
             left, with its messages. Those open stay open when you change this.",
            &self.theme,
            |now| self.render_choices(&now, cx),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_set_elsewhere_is_offered_in_its_place() {
        assert_eq!(most_open_choices(10), MOST_OPEN);
        assert_eq!(most_open_choices(7), [1, 3, 5, 7, 10, 20, 50]);
    }
}
