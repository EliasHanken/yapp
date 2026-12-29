//! A panel listing messages from across channels: your mentions (from this device's
//! cache) or your saved messages (from the server). Opening one goes to it; saved ones
//! can be unsaved from here. First pieces of a personal home.

use gpui::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::cache::Mention;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::MessageDto;

use crate::composer::ComposeTarget;
use crate::form;
use crate::icons::Icon;
use crate::message_list::moment_label;
use crate::replies::preview;
use crate::search::{ChannelEntry, Target};
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::empty_state::{empty_state, moves_row};
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::scrollbar::Scrolls as _;

/// How many mentions are listed at most.
pub const MENTIONS_LIMIT: usize = 50;

/// One message as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelRow {
    pub channel: ChannelId,
    pub target: Target,
    /// The server's id, when known (needed to unsave).
    pub message: Option<MessageId>,
    /// "Alice in # general".
    pub title: String,
    pub text: String,
    pub when: String,
}

impl PanelRow {
    /// What a screen reader says it is.
    fn name(&self) -> SharedString {
        format!("{}, {}: {}", self.title, self.when, self.text).into()
    }
}

fn title(who: &str, place: Option<&ChannelEntry>, in_thread: bool) -> String {
    let thread = if in_thread { " in a thread" } else { "" };
    match place {
        Some(p) => format!("{who}{thread} in {}", p.label),
        None => format!("{who}{thread}"),
    }
}

/// The listed form of `mention`, `place` being its channel as the sidebar names it.
pub fn mention_row(mention: &Mention, place: Option<&ChannelEntry>, tz: &TimeZone) -> PanelRow {
    let m = &mention.message;
    // A reply only in a thread opens there (threads slice 6b), at its row here.
    let in_thread = match (m.seq, m.thread_root) {
        (None, Some(root)) => Some(Target::InThread {
            root,
            reply: crate::search::Reply::Held(m.local_id),
        }),
        _ => None,
    };
    PanelRow {
        channel: mention.channel_id,
        target: in_thread.unwrap_or(Target::Local(m.local_id)),
        message: m.id,
        title: title(&m.author.display_name, place, in_thread.is_some()),
        text: preview(&m.body, &m.attachments, m.gif.is_some()),
        when: moment_label(m.created_at_ms, tz),
    }
}

/// The listed form of a message from the server (saved or pinned). A reply only in a
/// thread says so, and opens in its thread (ADR-0015); `None` for a message that has
/// neither a seq nor a thread.
pub fn server_row(m: &MessageDto, place: Option<&ChannelEntry>, tz: &TimeZone) -> Option<PanelRow> {
    let target = Target::of_server(m)?;
    Some(PanelRow {
        channel: m.channel_id,
        target,
        message: Some(m.id),
        title: title(&m.author.display_name, place, m.thread_root.is_some()),
        text: preview(&m.body, &m.attachments, m.gif.is_some()),
        when: moment_label((m.created_at.unix_timestamp_nanos() / 1_000_000) as i64, tz),
    })
}

/// What the panel lists, and how.
#[derive(Clone, Copy)]
pub struct PanelKind {
    pub title: &'static str,
    /// Said when it's empty...
    pub empty: &'static str,
    /// ...with what goes there.
    pub hint: &'static str,
    /// It's filled from a message's own actions: when empty, it leads to the messages.
    pub from_a_message: bool,
    /// Rows have a button to take them off the list (unsave, unpin)...
    pub removable: bool,
    /// ...labelled this.
    pub remove_label: &'static str,
}

pub const MENTIONS: PanelKind = PanelKind {
    title: "Your mentions",
    empty: "No mentions yet",
    hint: "Messages kept on this device that mention you show here.",
    from_a_message: false,
    removable: false,
    remove_label: "",
};

pub const SAVED: PanelKind = PanelKind {
    title: "Saved messages",
    empty: "Nothing saved yet",
    hint: "Save a message from its actions to find it here.",
    from_a_message: true,
    removable: true,
    remove_label: "Unsave",
};

pub const PINNED: PanelKind = PanelKind {
    title: "Pinned messages",
    empty: "Nothing pinned yet",
    hint: "What everyone here should find again goes here.",
    from_a_message: false,
    removable: false,
    remove_label: "Unpin",
};

pub enum PanelEvent {
    Open {
        channel: ChannelId,
        target: Target,
    },
    Remove {
        channel: ChannelId,
        message: MessageId,
    },
    /// Go to the open channel's messages, to pick one.
    PickMessage,
    Dismiss,
}

pub struct MessagePanel {
    kind: PanelKind,
    /// The open channel has messages to pick from.
    pickable: bool,
    rows: Option<Result<Vec<PanelRow>, String>>,
    focus: FocusHandle,
    theme: Theme,
}

impl EventEmitter<PanelEvent> for MessagePanel {}

impl Focusable for MessagePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MessagePanel {
    /// A panel that lists the rows once `load` (run off the UI thread) answers.
    pub fn new(
        kind: PanelKind,
        pickable: bool,
        load: impl Future<Output = Result<Vec<PanelRow>, String>> + 'static,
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
        MessagePanel {
            kind,
            pickable,
            rows: None,
            focus: cx.focus_handle(),
            theme,
        }
    }
}

impl MessagePanel {
    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let PanelKind { empty, hint, .. } = self.kind;
        let pick = (self.kind.from_a_message && self.pickable).then(|| {
            secondary_button("panel-pick", "Pick a message", &self.theme)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::PickMessage)))
        });
        empty_state(Icon::Message, empty, Some(hint.into()), &self.theme)
            .children(moves_row(pick))
            .id("panel-empty")
            .role(Role::Status)
            .aria_label(empty)
            .aria_description(hint)
    }
}

impl Render for MessagePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let note = |text: SharedString| {
            div()
                .px(Theme::space(3))
                .py(Theme::space(2))
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(text)
        };
        let body = match &self.rows {
            None => note("Looking…".into()).into_any_element(),
            Some(Err(e)) => note(format!("Couldn't list them: {e}").into()).into_any_element(),
            Some(Ok(rows)) if rows.is_empty() => self.render_empty(cx).into_any_element(),
            Some(Ok(rows)) => div()
                .flex()
                .flex_col()
                .children(rows.iter().enumerate().map(|(i, row)| {
                    let (channel, target) = (row.channel, row.target);
                    let remove = row.message.filter(|_| self.kind.removable);
                    div()
                        .id(("panel-row", i))
                        .role(Role::ListItem)
                        .aria_label(row.name())
                        .map(reachable)
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(|s| s.border_color(c.focus_ring))
                        .px(Theme::space(3) - px(1.0))
                        .py(Theme::space(2) - px(1.0))
                        .rounded(px(t.radius.sm))
                        .cursor_pointer()
                        .hover(|s| s.bg(c.hover))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(PanelEvent::Open { channel, target })
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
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
                                        .text_color(c.muted)
                                        .flex_1()
                                        .child(row.when.clone()),
                                )
                                .children(remove.map(|message| {
                                    icon_button(
                                        ("panel-remove", i),
                                        Icon::Close,
                                        self.kind.remove_label,
                                        &t,
                                    )
                                    .aria_label(SharedString::from(format!(
                                        "{} {}",
                                        self.kind.remove_label, row.title
                                    )))
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(Ok(rows)) = &mut this.rows {
                                                rows.retain(|r| r.message != Some(message));
                                            }
                                            cx.emit(PanelEvent::Remove { channel, message });
                                            cx.notify();
                                        },
                                    ))
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(t.size.small))
                                .text_color(c.muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(row.text.clone()),
                        )
                }))
                .into_any_element(),
        };
        form::trap_focus(div().id("mentions"), &self.focus)
            .role(Role::Dialog)
            .aria_label(self.kind.title)
            .w(px(560.0))
            .max_h(px(520.0))
            .flex()
            .flex_col()
            .bg(c.panel)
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
                            .child(self.kind.title),
                    )
                    .child(
                        icon_button("mentions-close", Icon::Close, "Close", &t)
                            .focusable()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Dismiss))),
                    ),
            )
            .child(
                div()
                    .id("mentions-list")
                    .role(Role::List)
                    .p(Theme::space(2))
                    .child(body)
                    .scrolls(&t),
            )
    }
}

impl Shell {
    /// Go to `target` in `channel`, the one just opened.
    pub(crate) fn show_target(
        &mut self,
        channel: ChannelId,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A panel may be over the messages.
        self.leave_panel(cx);
        match target {
            Target::Local(local_id) => self.reveal_row(local_id, cx),
            Target::Remote { message, seq } => self.reveal_remote(channel, message, seq, cx),
            Target::InThread { root, reply } => {
                self.catching_up.opened_for_one();
                self.open_thread_at(channel, root, reply, window, cx)
            }
        }
    }

    /// Show a panel of `kind` as the `modal`, listing what `load` answers; `remove`
    /// takes a row off (for a removable kind).
    pub(crate) fn open_message_panel(
        &mut self,
        modal: ModalKind,
        kind: PanelKind,
        load: impl Future<Output = Result<Vec<PanelRow>, String>> + 'static,
        remove: fn(&mut Shell, ChannelId, MessageId, &mut Context<Shell>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme;
        // Not while a page or a panel covers the messages.
        let pickable = !self.chat_put_away() && self.list.as_ref().is_some_and(|l| l.len() > 0);
        let panel = cx.new(|cx| MessagePanel::new(kind, pickable, load, theme, cx));
        let sub = cx.subscribe_in(
            &panel,
            window,
            move |this, _, ev: &PanelEvent, window, cx| match *ev {
                PanelEvent::Open { channel, target } => {
                    this.close_modal(window, cx);
                    this.select_channel(channel, cx);
                    this.show_target(channel, target, window, cx);
                }
                PanelEvent::Remove { channel, message } => remove(this, channel, message, cx),
                PanelEvent::PickMessage => {
                    this.close_modal(window, cx);
                    this.go_to_rows(ComposeTarget::Channel, window, cx);
                }
                PanelEvent::Dismiss => this.close_modal(window, cx),
            },
        );
        self.open_modal(modal, panel, sub, window, cx);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use yapp_client_core::cache::{DeliveryState, MessageView};
    use yapp_domain::UserId;
    use yapp_protocol::http::UserDto;

    fn mention(body: &str) -> Mention {
        Mention {
            channel_id: ChannelId::new(),
            message: MessageView {
                components: Vec::new(),
                local_id: 7,
                id: None,
                seq: None,
                author: UserDto {
                    id: UserId::new(),
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar: None,
                    bot: false,
                },
                body: body.into(),
                created_at_ms: 0,
                state: DeliveryState::Sent,
                edited: false,
                attachments: Vec::new(),
                reactions: Vec::new(),
                reply_to: None,
                gif: None,
                call: None,
                thread_root: None,
                thread_seq: None,
                thread: None,
                poll: None,
                event: None,
                silent: false,
                deleted: false,
                forwarded: None,
                link_cards: Vec::new(),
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
            kind: crate::search::EntryKind::Channel(crate::icons::Icon::Channel),
        };
        let row = mention_row(&m, Some(&place), &TimeZone::UTC);
        assert_eq!(row.title, "Alice in # general");
        assert_eq!(row.text, "hey @bob");
        assert_eq!(row.when, "1 Jan 1970, 00:00");
        assert_eq!((row.channel, row.target), (m.channel_id, Target::Local(7)));
        assert_eq!(mention_row(&m, None, &TimeZone::UTC).title, "Alice");
    }

    /// Threads slice 6b: a mention in a reply only in a thread says so and opens there;
    /// one also sent to the channel opens in the channel.
    #[test]
    fn a_mention_in_a_thread_opens_the_thread() {
        let (root, id) = (MessageId::new(), MessageId::new());
        let mut m = mention("@bob noon?");
        m.message.id = Some(id);
        m.message.thread_root = Some(root);
        m.message.thread_seq = Some(yapp_domain::Seq::try_from(1).unwrap());
        let row = mention_row(&m, None, &TimeZone::UTC);
        assert_eq!(
            row.target,
            Target::InThread {
                root,
                reply: crate::search::Reply::Held(m.message.local_id)
            }
        );
        assert_eq!(row.title, "Alice in a thread");
        m.message.seq = Some(yapp_domain::Seq::try_from(4).unwrap());
        assert_eq!(
            mention_row(&m, None, &TimeZone::UTC).target,
            Target::Local(7)
        );
    }

    #[test]
    fn a_saved_message_opens_from_the_server() {
        let m = message();
        let row = server_row(&m, None, &TimeZone::UTC).unwrap();
        assert_eq!(
            row.target,
            Target::Remote {
                message: m.id,
                seq: m.seq.unwrap()
            }
        );
        assert_eq!((row.message, row.text.as_str()), (Some(m.id), "Photo"));
        assert_eq!(row.when, "1 Jan 1970, 00:00");
        assert_eq!(row.title, m.author.display_name, "not in a thread");
    }

    /// A message with a file, from the server.
    pub(crate) fn message() -> MessageDto {
        MessageDto {
            forum_post: None,
            forwarded: None,
            components: Vec::new(),
            id: MessageId::new(),
            channel_id: ChannelId::new(),
            seq: Some(yapp_domain::Seq::try_from(4).unwrap()),
            author: mention("").message.author,
            client_message_id: yapp_domain::ClientMessageId::new(),
            body: String::new(),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            edited_at: None,
            deleted: false,
            rev: 0,
            attachments: vec![yapp_protocol::http::AttachmentDto {
                id: yapp_domain::AttachmentId::new(),
                name: "a.png".into(),
                size: 1,
                content_type: "image/png".into(),
                image: None,
                sticker: false,
                voice: None,
                video: None,
            }],
            reply_to: None,
            reactions: None,
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            poll: None,
            event: None,
            silent: false,
            link_cards: None,
        }
    }

    /// Pinned and saved replies in a thread are listed "in a thread", and open there
    /// (threads slice 4).
    #[test]
    fn a_pinned_or_saved_thread_reply_says_so_and_opens_its_thread() {
        let root = MessageId::new();
        let m = MessageDto {
            seq: None,
            thread_root: Some(root),
            thread_seq: Some(yapp_domain::Seq::try_from(1).unwrap()),
            ..message()
        };
        let place = ChannelEntry {
            id: m.channel_id,
            label: "# general".into(),
            context: String::new(),
            kind: crate::search::EntryKind::Conversation(Vec::new()),
        };
        let row = server_row(&m, Some(&place), &TimeZone::UTC).unwrap();
        assert_eq!(
            row.target,
            Target::InThread {
                root,
                reply: crate::search::Reply::Server(m.id)
            }
        );
        let who = &m.author.display_name;
        assert_eq!(row.title, format!("{who} in a thread in # general"));
        let lost = MessageDto {
            thread_root: None,
            ..m
        };
        assert!(
            server_row(&lost, None, &TimeZone::UTC).is_none(),
            "nowhere to open it"
        );
    }
}
