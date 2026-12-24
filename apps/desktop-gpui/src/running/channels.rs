//! The Channels page: the channels you can see, each with a way to its editor for those
//! who manage them, and how voice rooms work here for those who manage the workspace.

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_domain::{ChannelKind, ChannelMedium, Power};

use super::pages::VOICE;
use super::{After, RunEvent, RunPanel, card, check_row};
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::IconButton;

fn glyph(channel: &ChannelSummary) -> Icon {
    match (channel.kind, channel.medium) {
        (ChannelKind::Private, _) => Icon::PrivateChannel,
        (_, ChannelMedium::Voice) => Icon::Voice,
        _ => Icon::Channel,
    }
}

impl RunPanel {
    /// The channels of this workspace, for those who manage them. A room someone started
    /// for now is its maker's, and ends by itself.
    pub(super) fn render_channels(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.target.standing.may(Power::ManageChannels) {
            return None;
        }
        let t = self.theme;
        let all = self.client.workspaces().unwrap_or_default().into_iter();
        let here = all.filter(|w| w.id == self.target.workspace);
        let rows = here.flat_map(|w| w.channels);
        let rows = rows.filter(|c| self.client.room(c.id).is_none());
        let rows = rows.enumerate().map(|(i, channel)| {
            let id = channel.id;
            let edit = IconButton::new(
                ("channel-edit", i),
                Icon::Edit,
                format!("Edit {}", channel.name),
            )
            .build(&t)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(RunEvent::EditChannel(id))));
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(icon(glyph(&channel), 15.0, t.colors.muted).flex_none())
                .child(div().flex_none().max_w_1_2().truncate().child(channel.name))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.colors.muted)
                        .child(channel.topic),
                )
                .child(edit)
        });
        let rows: Vec<_> = rows.collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(div().flex().child(
                    button::primary_button("run-new-channel", "New channel…", true, &t).on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.emit(RunEvent::NewChannel(this.target.workspace))
                        }),
                    ),
                ))
                .child(div().flex().flex_col().gap(Theme::space(1)).children(rows))
                .into_any_element(),
        )
    }

    /// Whether everyone here may move people between the voice rooms.
    pub(super) fn render_voice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.has(VOICE) {
            return None;
        }
        let ws = self.target.workspace;
        let on = self.client.everyone_moves(ws);
        let row = check_row(
            "everyone-moves",
            "Everyone can move people",
            "Between voice rooms, by dragging or from someone's menu, but nobody above them. Moderators always can.",
            on,
            &self.theme,
        );
        let flip = cx.listener(move |this, _, _, cx| {
            let client = this.client.clone();
            let job = async move { client.set_everyone_moves(ws, !on).await };
            this.act(job, After::Stay, cx);
        });
        Some(
            card(VOICE, &self.theme)
                .child(row.on_click(flip))
                .into_any_element(),
        )
    }
}
