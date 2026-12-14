//! Your mentions: messages that mention you across every channel this device holds,
//! newest first. Opening one goes to it. A first piece of a personal home.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::cache::Mention;
use yapp_domain::ChannelId;

use crate::icons::{Icon, icon_button};
use crate::message_list::moment_label;
use crate::replies::preview;
use crate::search::ChannelEntry;
use crate::theme::Theme;

/// How many are listed at most.
pub const LIMIT: usize = 50;

/// One mention as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRow {
    pub channel: ChannelId,
    pub local_id: i64,
    /// "Alice in # general".
    pub title: String,
    pub text: String,
    pub when: String,
}

/// The listed form of `mention`, `place` being its channel as the sidebar names it.
pub fn mention_row(mention: &Mention, place: Option<&ChannelEntry>, tz: &TimeZone) -> MentionRow {
    let m = &mention.message;
    let who = &m.author.display_name;
    MentionRow {
        channel: mention.channel_id,
        local_id: m.local_id,
        title: match place {
            Some(p) => format!("{who} in {}", p.label),
            None => who.clone(),
        },
        text: preview(&m.body, m.attachments.len()),
        when: moment_label(m.created_at_ms, tz),
    }
}

pub enum MentionsEvent {
    Open { channel: ChannelId, local_id: i64 },
    Dismiss,
}

pub struct MentionsPanel {
    rows: Option<Result<Vec<MentionRow>, String>>,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<MentionsEvent> for MentionsPanel {}

impl Focusable for MentionsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MentionsPanel {
    /// A panel that lists the rows once `load` (run off the UI thread) answers.
    pub fn new(
        load: impl Future<Output = Result<Vec<MentionRow>, String>> + 'static,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            let rows = load.await;
            let _ = this.update(cx, |this, cx| {
                this.rows = Some(rows);
                cx.notify();
            });
        })
        .detach();
        MentionsPanel {
            rows: None,
            focus: cx.focus_handle(),
            theme,
        }
    }
}

impl Render for MentionsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let note = |text: SharedString| {
            div()
                .px(Theme::space(3))
                .py(Theme::space(2))
                .text_size(px(t.size.small))
                .text_color(c.ink_muted)
                .child(text)
        };
        let body = match &self.rows {
            None => note("Looking…".into()).into_any_element(),
            Some(Err(e)) => {
                note(format!("Couldn't list your mentions: {e}").into()).into_any_element()
            }
            Some(Ok(rows)) if rows.is_empty() => {
                note("Nobody has mentioned you in the messages this device holds.".into())
                    .into_any_element()
            }
            Some(Ok(rows)) => div()
                .flex()
                .flex_col()
                .children(rows.iter().enumerate().map(|(i, row)| {
                    let (channel, local_id) = (row.channel, row.local_id);
                    div()
                        .id(("mention", i))
                        .role(Role::ListItem)
                        .aria_label(SharedString::from(row.title.clone()))
                        .px(Theme::space(3))
                        .py(Theme::space(2))
                        .rounded(px(t.radius.sm))
                        .cursor_pointer()
                        .hover(|s| s.bg(c.surface_hover))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(MentionsEvent::Open { channel, local_id })
                        }))
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(Theme::space(2))
                                .child(
                                    div()
                                        .text_size(px(t.size.small))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(row.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(t.size.caption))
                                        .text_color(c.ink_muted)
                                        .child(row.when.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(t.size.small))
                                .text_color(c.ink_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(row.text.clone()),
                        )
                }))
                .into_any_element(),
        };
        div()
            .id("mentions")
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Your mentions")
            .w(px(560.0))
            .max_h(px(520.0))
            .flex()
            .flex_col()
            .bg(c.surface_base)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(Theme::space(4))
                    .py(Theme::space(3))
                    .border_b_1()
                    .border_color(c.line)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Your mentions"),
                    )
                    .child(
                        icon_button("mentions-close", Icon::Close, "Close", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(MentionsEvent::Dismiss))),
                    ),
            )
            .child(
                div()
                    .id("mentions-list")
                    .role(Role::List)
                    .p(Theme::space(2))
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_client_core::cache::{DeliveryState, MessageView};
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    fn mention(body: &str) -> Mention {
        Mention {
            channel_id: ChannelId::new(),
            message: MessageView {
                local_id: 7,
                id: None,
                seq: None,
                author: UserDto {
                    id: UserId::new(),
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar: None,
                },
                body: body.into(),
                created_at_ms: 0,
                state: DeliveryState::Sent,
                edited: false,
                attachments: Vec::new(),
                reactions: Vec::new(),
                reply_to: None,
            },
        }
    }

    #[test]
    fn who_where_and_what() {
        let m = mention("hey @bob\nsecond line");
        let place = ChannelEntry {
            id: m.channel_id,
            label: "# general".into(),
            context: "Acme".into(),
        };
        let row = mention_row(&m, Some(&place), &TimeZone::UTC);
        assert_eq!(row.title, "Alice in # general");
        assert_eq!(row.text, "hey @bob");
        assert_eq!(row.when, "1 Jan 1970, 00:00");
        assert_eq!((row.channel, row.local_id), (m.channel_id, 7));
        assert_eq!(mention_row(&m, None, &TimeZone::UTC).title, "Alice");
    }
}
