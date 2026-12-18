//! The open thread, on the right in place of the details panel (ADR-0015): the message
//! it's under, its replies (drawn like the channel's rows), and its own composer. It
//! shows what the cache holds at once and catches up behind it; client-core keeps it
//! caught up while it's open. Text sent there is queued like any message, so it goes
//! out offline too, and what's typed and not sent is kept as the thread's draft.

use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::error::ClientError;
use yapp_domain::{ChannelId, MessageBody, MessageId};

use crate::composer::{ComposeTarget, ComposerState};
use crate::errors;
use crate::icons::Icon;
use crate::mention_pills;
use crate::message_list::{MessageList, PENDING_GRACE_MS, time_label};
use crate::selectable_text::SelectableText;
use crate::shell::{Shell, input_colors};
use crate::text_input::{
    BackTabbed, BackspaceAtStart, Cancel, CaretMoved, Changed, MESSAGE_ROW, Navigate, Submit,
    TextInput,
};
use crate::theme::Theme;
use crate::ui::icon_button::icon_button;

/// How wide the panel is: wider than the details panel, as it holds a conversation.
const PANEL_WIDTH: f32 = 400.0;

/// Under the thread's composer.
const HINT: &str = "Enter to reply · replies stay in the thread";

pub(crate) struct ThreadPanel {
    pub(crate) channel: ChannelId,
    pub(crate) root: MessageId,
    /// The message it's under, as this device holds it.
    pub(crate) root_row: Option<MessageView>,
    pub(crate) list: MessageList,
    pub(crate) composer: ComposerState,
    /// Why the replies couldn't be fetched or a reply queued, until the next try.
    pub(crate) error: Option<String>,
    _subs: Vec<Subscription>,
}

impl ThreadPanel {
    /// Whether it shows the thread under `root` in `channel`.
    pub(crate) fn shows(&self, channel: ChannelId, root: MessageId) -> bool {
        self.channel == channel && self.root == root
    }
}

impl Shell {
    /// Open the thread under `root` (a message in the open channel) with the replies
    /// held here and its draft, catch it up, and put the caret in its composer.
    pub(crate) fn open_thread(
        &mut self,
        root: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(root_id)) = (self.channel, root.id) else {
            return;
        };
        if self
            .thread
            .as_ref()
            .is_some_and(|t| t.shows(channel, root_id))
        {
            self.focus_composer_of(ComposeTarget::Thread, window, cx);
            return;
        }
        self.leave_thread(cx);
        let view = match self.client.open_thread(channel, root_id) {
            Ok(view) => view,
            Err(e) => {
                self.show_problem(format!("Could not open the thread: {e}"));
                cx.notify();
                return;
            }
        };
        let theme = self.theme;
        let input = cx.new(|cx| {
            TextInput::new("Reply in the thread", input_colors(&theme), cx)
                .multiline(10)
                .formatted(crate::shell::rich_colors(&theme))
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                this.submit_in_thread(window, cx)
            }),
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                this.composer_typed(ComposeTarget::Thread, cx)
            }),
            cx.subscribe(&input, |this, _, _: &BackspaceAtStart, cx| {
                this.unchip_command(ComposeTarget::Thread, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &BackTabbed, window, cx| {
                this.options_back(ComposeTarget::Thread, window, cx)
            }),
            cx.subscribe(&input, |this, input, _: &CaretMoved, cx| {
                this.selection_moved(&input, cx);
                this.refresh_suggestions(ComposeTarget::Thread, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, key: &Navigate, window, cx| {
                this.list_key(ComposeTarget::Thread, key.0, window, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Cancel, window, cx| {
                this.escape(window, cx);
            }),
            cx.on_focus(&input.focus_handle(cx), window, |this, _, _| {
                this.writing_in = ComposeTarget::Thread;
            }),
        ];
        self.thread = Some(ThreadPanel {
            channel,
            root: root_id,
            root_row: Some(root.clone()),
            list: MessageList::new_thread(view),
            composer: ComposerState::new(input),
            error: None,
            _subs: subs,
        });
        self.restore_thread_draft(cx);
        self.client.show_thread(Some((channel, root_id)));
        self.fetch_thread(channel, root_id, cx);
        self.focus_composer_of(ComposeTarget::Thread, window, cx);
        cx.notify();
    }

    /// Close the thread; the caret goes back to the channel's composer.
    pub(crate) fn close_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_thread(cx);
        self.writing_in = ComposeTarget::Channel;
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Close the thread, if one is open: keep what's typed in it, and stop keeping it
    /// caught up.
    pub(crate) fn leave_thread(&mut self, cx: &mut Context<Self>) {
        if self.thread.is_none() {
            return;
        }
        self.keep_thread_draft(cx);
        self.thread = None;
        self.client.show_thread(None);
    }

    /// Catch the replies up: those sent while this device was away aren't pushed.
    fn fetch_thread(&mut self, channel: ChannelId, root: MessageId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.refresh_thread(channel, root).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this.thread.as_mut().filter(|t| t.shows(channel, root)) else {
                    return;
                };
                // Offline, the replies held here are what there is: no need to say so.
                panel.error = match result {
                    Ok(Ok(_)) | Ok(Err(ClientError::Network(_))) => None,
                    Ok(Err(e)) => Some(format!(
                        "Could not load the replies: {}",
                        errors::user_message(&e, "the server")
                    )),
                    Err(e) => Some(format!("Could not load the replies: {e}")),
                };
                this.refresh_thread_list();
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-read the open thread's replies and its root (they changed, or may have).
    pub(crate) fn refresh_thread_list(&mut self) {
        let client = self.client.clone();
        let Some(panel) = self.thread.as_mut() else {
            return;
        };
        if let Err(e) = panel.list.refresh() {
            panel.error = Some(format!("Could not refresh the replies: {e}"));
        }
        match client.message(panel.root) {
            Ok(Some(root)) => panel.root_row = Some(root),
            Ok(None) => {}
            Err(e) => log::warn!("reading a thread's root: {e}"),
        }
    }

    /// The thread's composer's text goes into the outbox, as a reply in the thread.
    pub(crate) fn submit_in_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.thread.as_mut() else {
            return;
        };
        if panel.composer.model().form().is_some() {
            return self.submit_form(ComposeTarget::Thread, window, cx);
        }
        let draft = panel.composer.draft_text(cx);
        let Some(text) = self.command_or_message(ComposeTarget::Thread, &draft, window, cx) else {
            return;
        };
        let Some(panel) = self.thread.as_mut() else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        // Validate before clearing, so a rejected draft stays editable.
        if let Err(e) = MessageBody::parse(&text) {
            panel.error = Some(format!("Can't send: {e}"));
            cx.notify();
            return;
        }
        panel.error = None;
        panel.composer.input.update(cx, |c, cx| c.clear(window, cx));
        let (channel, root) = (panel.channel, panel.root);
        let replying_to = panel.composer.take_reply();
        let quote = replying_to.as_ref().map(|r| r.id);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.send_in_thread(channel, root, &text, quote).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                let err = match result {
                    Ok(Ok(_)) => return,
                    Ok(Err(e)) => e.to_string(),
                    Err(e) => e.to_string(),
                };
                if let Some(panel) = s.thread.as_mut().filter(|t| t.shows(channel, root)) {
                    panel.error = Some(format!("Not queued: {err}"));
                    panel.composer.reply_again(replying_to);
                }
                cx.notify();
            });
            // Redraw once the grace period is over, so a send still in flight shows
            // "Sending…".
            let grace = Duration::from_millis(PENDING_GRACE_MS as u64 + 20);
            cx.background_executor().timer(grace).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(crate) fn render_thread_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.thread.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let place = self
            .current_channel()
            .map(crate::voice::prose_name)
            .unwrap_or_default();
        let state = panel.list.state.clone();
        let replies = panel.list.len();
        let error = panel.error.clone();
        let root = panel.root_row.clone();
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .h(px(t.layout.header_height))
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Thread"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(place),
            )
            .child(
                icon_button("thread-close", Icon::Close, "Close the thread", &t)
                    .on_click(cx.listener(|this, _, window, cx| this.close_thread(window, cx))),
            );
        let root = root.map(|row| self.render_thread_root(&row, cx));
        let count = match replies {
            0 => "No replies yet".to_owned(),
            1 => "1 reply".to_owned(),
            n => format!("{n} replies"),
        };
        let divider = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .px(Theme::space(4))
            .py(Theme::space(1))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(count),
            )
            .child(div().flex_1().h(px(1.0)).bg(c.line));
        let composer = self.render_thread_composer(error, window, cx);
        Some(
            div()
                .id("thread-panel")
                .role(Role::Complementary)
                .aria_label("Thread")
                .flex_none()
                .w(px(PANEL_WIDTH))
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(c.line)
                .bg(c.bg)
                .child(header)
                .children(root)
                .child(divider)
                .child(
                    div()
                        .id("thread-replies")
                        .role(Role::List)
                        .aria_label("Replies")
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            list(
                                state,
                                cx.processor(|this, ix, _window, cx| {
                                    this.render_row(ComposeTarget::Thread, ix, cx)
                                }),
                            )
                            .flex_1()
                            .pb(Theme::space(2)),
                        ),
                )
                .child(composer)
                .into_any_element(),
        )
    }

    /// The message the thread is under, at its top: who, when and everything it holds,
    /// without actions (they're on its row in the channel).
    fn render_thread_root(&mut self, row: &MessageView, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let picture = self.render_avatar(&row.author, t.layout.avatar_size, cx);
        // A right-click on the author's picture or name opens their menu (#144).
        let picture = div()
            .id("thread-root-author-picture")
            .flex_none()
            .on_mouse_down(MouseButton::Right, {
                let author = row.author.clone();
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.open_person_menu(author.clone(), press, window, cx)
                })
            })
            .child(picture);
        let time = time_label(row.created_at_ms, &self.tz);
        let body = match (
            row.body.trim().is_empty(),
            row.attachments.len(),
            row.gif.is_some(),
        ) {
            (false, _, _) => row.body.clone(),
            (true, 0, true) => "GIF".to_owned(),
            (true, 0, false) => String::new(),
            (true, 1, _) => "A file".to_owned(),
            (true, n, _) => format!("{n} files"),
        };
        let label = SharedString::from(format!(
            "{}{}, {time}: {}",
            row.author.display_name,
            if row.author.bot { " (bot)" } else { "" },
            body.chars().take(280).collect::<String>()
        ));
        // What the message holds, as in the channel: its text (custom emoji as images),
        // then its files and GIF.
        let text = (!row.body.trim().is_empty()).then(|| {
            let rich = self.render_body_with_emoji(&row.body, c.text);
            div()
                .text_size(px(t.size.body))
                .line_height(px(MESSAGE_ROW))
                .child(rich.unwrap_or_else(|| {
                    let shown = yapp_client_core::format::rendered(&row.body);
                    let pills = mention_pills::pills(&shown.text, self.client.username());
                    SelectableText::read_only(shown.text, c.text)
                        .formatted(shown.segments, crate::rich_text::RichColors::of(&t, c.text))
                        .mentions(pills, &t)
                        .on_mention(self.mention_opens_card(cx))
                        .on_link(self.link_opener(cx))
                        .into_any_element()
                }))
        });
        let files = (!row.attachments.is_empty()).then(|| {
            self.render_attachments(&row.attachments, cx)
                .into_any_element()
        });
        let gif = row
            .gif
            .as_ref()
            .map(|g| self.render_gif(g, row.local_id, cx));
        div()
            .id("thread-root")
            .role(Role::Article)
            .aria_label(label)
            .flex_none()
            .max_h(px(240.0))
            .overflow_y_scroll()
            .flex()
            .gap(Theme::space(3))
            .px(Theme::space(4))
            .py(Theme::space(3))
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(Theme::space(2))
                            .child(
                                div()
                                    .id("thread-root-author")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .on_mouse_down(MouseButton::Right, {
                                        let author = row.author.clone();
                                        cx.listener(move |this, press, window, cx| {
                                            cx.stop_propagation();
                                            this.open_person_menu(author.clone(), press, window, cx)
                                        })
                                    })
                                    .child(row.author.display_name.clone()),
                            )
                            .when(row.author.bot, |d| d.child(crate::ui::pill::bot_tag(&t)))
                            .child(
                                div()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .child(time),
                            ),
                    )
                    .children(text)
                    .children(files)
                    .children(gif),
            )
            .into_any_element()
    }

    /// The thread's composer: text, emoji, `@` names and quotes of replies (files, GIFs
    /// and stickers come in a later slice of threads).
    fn render_thread_composer(
        &self,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let Some(composer) = self.composer(ComposeTarget::Thread) else {
            return div().into_any_element();
        };
        let focused = composer.input.focus_handle(cx).is_focused(window);
        let hint = match &error {
            Some(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e.clone()),
            None => div().text_color(c.muted).child(HINT),
        };
        div()
            .flex_none()
            .px(Theme::space(4))
            .pb(Theme::space(3))
            .children(self.render_suggestions(ComposeTarget::Thread, cx))
            .child(
                div()
                    .relative()
                    .children(self.render_actions(ComposeTarget::Thread, cx))
                    .child(
                        crate::composer::frame(&t, focused)
                            .id("thread-composer")
                            .role(Role::Group)
                            .aria_label("Thread composer")
                            .children(self.render_reply_bar(ComposeTarget::Thread, cx))
                            .children(self.render_form(ComposeTarget::Thread, cx))
                            .when(!self.has_form(ComposeTarget::Thread), |d| {
                                d.child(
                                    div()
                                        .pl(Theme::space(3))
                                        .pr(Theme::space(2))
                                        .py(Theme::space(2))
                                        .line_height(px(MESSAGE_ROW))
                                        .flex()
                                        .items_start()
                                        .gap(Theme::space(2))
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                self.render_text_row(ComposeTarget::Thread, cx),
                                            ),
                                        )
                                        .child(
                                            icon_button("thread-emoji", Icon::Emoji, "Emoji", &t)
                                                .size(px(MESSAGE_ROW))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    let target =
                                                        crate::emoji_picker::EmojiTarget::Composer(
                                                            ComposeTarget::Thread,
                                                        );
                                                    this.open_emoji_picker(target, window, cx)
                                                })),
                                        )
                                        .child(
                                            icon_button(
                                                "thread-send",
                                                Icon::Send,
                                                "Reply (Enter)",
                                                &t,
                                            )
                                            .size(px(MESSAGE_ROW))
                                            .on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.submit_in_thread(window, cx)
                                                }),
                                            ),
                                        ),
                                )
                            })
                            .children(self.render_typo_line(ComposeTarget::Thread, cx)),
                    ),
            )
            .child(
                div()
                    .pt(Theme::space(1))
                    .text_size(px(t.size.caption))
                    .when(error.is_some(), |d| d.font_weight(FontWeight::MEDIUM))
                    .child(hint),
            )
            .into_any_element()
    }
}
