//! The open thread, on the right in place of the details panel (ADR-0015): the message
//! it's under, its replies (drawn like the channel's rows, with the same actions), and
//! its own composer: the channel's component, with its own draft, files and GIF. It
//! shows what the cache holds at once and catches up behind it; client-core keeps it
//! caught up while it's open. Text sent there is queued like any message, so it goes
//! out offline too, and what's typed and not sent is kept as the thread's draft.

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, ExternalPaths, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_client_core::composer::Composer;
use yapp_client_core::error::ClientError;
use yapp_domain::{ChannelId, MessageId};

use crate::ahead::opens_card;
use crate::blocking::shown_name;
use crate::composer::{ComposeTarget, ComposerState};
use crate::errors;
use crate::files_said::files_said;
use crate::icons::Icon;
use crate::message_list::{MessageList, Refreshed, time_label};
use crate::message_row::RowMenu;
use crate::person_menu::MenuPlace;
use crate::profile_card::Opener;
use crate::search::Reply;
use crate::shell::{Shell, input_colors};
use crate::text_input::{
    BackTabbed, BackspaceAtStart, Cancel, CaretMoved, Changed, EmptyUp, MESSAGE_ROW, Navigate,
    PastedFiles, Submit, TextInput,
};
use crate::theme::Theme;
use crate::thread_also::AlsoSend;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::scrollbar::{HasScrollbar as _, Scrolls as _};
use crate::ui::sheet;
use crate::ui::waiting::shapes::{self, coming};

/// How wide the panel is: wider than the details panel, as it holds a conversation.
pub(crate) const PANEL_WIDTH: f32 = 400.0;
/// The narrowest that it, and the chat beside it, get.
pub(crate) const NARROWEST: f32 = 300.0;

/// Under the thread's composer, while "Also send" isn't offered.
const HINT: &str = "Replies stay in the thread";

/// Where focus goes back to when a thread closes: the summary button under its root,
/// in the channel, so a keyboard user carries on from where they opened it.
pub(crate) struct ThreadReturn {
    /// The root's row (its local id), set when its thread opens.
    root: Option<i64>,
    /// Tracked by that row's summary button.
    pub(crate) focus: FocusHandle,
}

impl ThreadReturn {
    pub(crate) fn new(focus: FocusHandle) -> Self {
        Self { root: None, focus }
    }

    pub(crate) fn opened(&mut self, root: i64) {
        self.root = Some(root);
    }

    /// Whether the summary under row `local_id` is the one to come back to.
    pub(crate) fn is(&self, local_id: i64) -> bool {
        self.root == Some(local_id)
    }

    /// Where focus goes as the thread closes, given where the channel draws the
    /// root's summary (`summary_at`), and whether the channel follows its newest
    /// message. There you type on: the composer has it, also with the summary on screen,
    /// where letters would go nowhere, Space open the thread again, and new messages push
    /// it out. Further up you're reading: the summary takes focus, as it is or scrolled to.
    pub(crate) fn on_close(
        &self,
        summary_at: impl FnOnce(i64) -> Option<SummaryAt>,
        following_tail: bool,
    ) -> AfterClose {
        match self.root.and_then(summary_at) {
            Some(at) if !following_tail => AfterClose::Summary {
                reveal: (!at.on_screen).then_some(at.ix),
            },
            _ => AfterClose::Composer,
        }
    }
}

/// Where the root's summary is drawn in the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SummaryAt {
    /// Its row's place in the list.
    pub(crate) ix: usize,
    /// Known to be on screen (not above or below it, nor not laid out yet).
    pub(crate) on_screen: bool,
}

/// Where focus lands when a thread closes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AfterClose {
    /// The summary under the root, first scrolled to this row if it's off screen.
    Summary { reveal: Option<usize> },
    /// The channel's composer: the root's summary isn't drawn in the channel (it's not
    /// held, has no replies left or is folded, its author blocked), or the channel is
    /// at its newest message, where you type on.
    Composer,
}

pub(crate) struct ThreadPanel {
    pub(crate) channel: ChannelId,
    pub(crate) root: MessageId,
    /// The message it's under, as this device holds it.
    pub(crate) root_row: Option<MessageView>,
    pub(crate) list: MessageList,
    pub(crate) composer: ComposerState,
    /// Why the replies couldn't be fetched or a reply queued, until the next try.
    pub(crate) error: Option<String>,
    /// A reply to show once the replies are caught up (it wasn't held here yet).
    reveal: Option<Reply>,
    /// Held while replies that were said before are still to come: they don't arrive.
    behind: Option<Rc<()>>,
    /// "Also send to #channel", unchecked each time the thread opens.
    pub(crate) also: AlsoSend,
    /// The replies list's, for moving through them by keyboard (#238).
    pub(crate) list_focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ThreadPanel {
    /// The timeline it shows.
    pub(crate) fn timeline(&self) -> Timeline {
        Timeline::Thread {
            channel: self.channel,
            root: self.root,
        }
    }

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
        self.leave_panel(cx);
        self.doc_beside_leaves(cx);
        self.end_picture_alone();
        if self
            .thread
            .as_ref()
            .is_some_and(|t| t.shows(channel, root_id))
        {
            self.focus_composer_of(ComposeTarget::Thread, window, cx);
            return;
        }
        self.leave_thread(cx);
        self.thread_return.opened(root.local_id);
        let view = match self.client.open_thread(channel, root_id) {
            Ok(view) => view,
            Err(e) => {
                self.show_problem(format!("Could not open the thread: {e}"));
                cx.notify();
                return;
            }
        };
        let theme = self.theme;
        let placeholder = self.placeholder_in(ComposeTarget::Thread);
        let short_emoji = crate::shell::wants_short_emoji(&self.client);
        let input = cx.new(|cx| {
            TextInput::new(placeholder, input_colors(&theme), cx)
                .multiline(10)
                .of_kind(crate::message_row::COMPOSER_KIND)
                .takes_tab()
                .formatted(crate::shell::rich_colors(&theme))
                .short_emoji(short_emoji)
        });
        let list_focus = cx.focus_handle();
        let mut subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                this.submit_in(ComposeTarget::Thread, false, window, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &EmptyUp, window, cx| {
                // In a command's form or after its chip, ↑ in an empty field isn't "edit
                // your last".
                let target = ComposeTarget::Thread;
                if !this.has_form(target)
                    && this.composer(target).is_some_and(|c| c.command().is_none())
                {
                    this.edit_last(target, window, cx)
                }
            }),
            cx.subscribe(&input, |this, _, pasted: &PastedFiles, cx| {
                this.add_pasted(ComposeTarget::Thread, pasted.0.clone(), cx)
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
                if let Some(e) = this.editing.as_mut() {
                    e.typing_here = false;
                }
            }),
        ];
        subs.extend(Shell::watch_rows_focus(
            &list_focus,
            ComposeTarget::Thread,
            window,
            cx,
        ));
        // The files and quote left in it when it was last closed come back.
        let mut composer = ComposerState::new(input);
        let timeline = Timeline::Thread {
            channel,
            root: root_id,
        };
        let kept = Composer::resumed(&mut self.parked_drafts, timeline);
        composer.put_model(kept, cx);
        self.thread = Some(ThreadPanel {
            channel,
            root: root_id,
            root_row: Some(root.clone()),
            list: MessageList::new_thread(view),
            composer,
            error: None,
            reveal: None,
            behind: None,
            also: AlsoSend::default(),
            list_focus,
            _subs: subs,
        });
        // Scrolling down to the newest replies of a followed thread with some unread
        // reads them, as a channel's do.
        if let Some(panel) = &self.thread {
            panel
                .list
                .state
                .set_scroll_handler(crate::list_scroll::after_scroll(
                    cx.entity().downgrade(),
                    |s: &mut Self, _, cx| s.replies_moved(cx),
                ));
        }
        self.restore_thread_draft(cx);
        self.return_to_edit(timeline, cx);
        self.client.show_thread(Some((channel, root_id)));
        self.fetch_thread(channel, root_id, cx);
        // Opening it reads what's held; what the fetch brings is read as it arrives.
        self.read_thread_if_watching(cx);
        self.focus_composer_of(ComposeTarget::Thread, window, cx);
        cx.notify();
    }

    /// The open thread was scrolled, by the wheel or by its bar.
    fn replies_moved(&mut self, cx: &mut Context<Self>) {
        let root = self.thread.as_ref().map(|panel| panel.root);
        if root.is_some_and(|root| self.followed.of(root) > 0) {
            self.read_thread_if_watching(cx);
        }
    }

    /// Open the thread under `root` in `channel` (the channel just opened) at its reply
    /// `reply`, as a pinned or saved reply does (`reply` being `root`: at its newest,
    /// as the Threads list does): from the cache if the root is held here, else once
    /// the thread's newest page has arrived.
    pub(crate) fn open_thread_at(
        &mut self,
        channel: ChannelId,
        root: MessageId,
        reply: Reply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Only over its own channel: opening that one may not have happened.
        if self.channel != Some(channel) {
            return;
        }
        if let Ok(Some(row)) = self.client.message(root)
            && row.thread_root.is_none()
        {
            self.open_thread(&row, window, cx);
            self.reveal_reply(reply, cx);
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.refresh_thread(channel, root).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |s, window, cx| {
                // You moved on meanwhile.
                if s.channel != Some(channel) {
                    return;
                }
                match (s.client.message(root), result) {
                    (Ok(Some(row)), _) => {
                        s.open_thread(&row, window, cx);
                        s.reveal_reply(reply, cx);
                    }
                    (_, Ok(Err(e))) => s.show_failure(Some("Couldn't open the thread"), &e, cx),
                    _ => s.show_problem("Couldn't open the thread."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show the open thread's `reply`: now if it's held here, else once it's fetched.
    fn reveal_reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let row = self.held_row(reply);
        // The root is above the replies, not one of them (#230).
        let Some(panel) = self
            .thread
            .as_mut()
            .filter(|t| !matches!(reply, Reply::Server(id) if id == t.root))
        else {
            return;
        };
        let held = row.filter(|&id| matches!(panel.list.view.position_of(id), Ok(Some(_))));
        match held {
            Some(local_id) => self.reveal_row(local_id, cx),
            None => panel.reveal = Some(reply),
        }
    }

    /// The row here holding `reply`, if any.
    fn held_row(&self, reply: Reply) -> Option<i64> {
        match reply {
            Reply::Held(local_id) => Some(local_id),
            Reply::Server(id) => self.client.message(id).ok().flatten().map(|r| r.local_id),
        }
    }

    /// Close the thread; the keys go back to its summary, or at the newest message to the
    /// channel's composer.
    pub(crate) fn close_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_thread(cx);
        self.writing_in = ComposeTarget::Channel;
        let summary_at = |root| {
            let l = self.list.as_mut()?;
            let ix = l.view.position_of(root).ok().flatten()?;
            let row = l.row(ix)?;
            let on_screen = crate::list_scroll::on_screen(&l.state, ix);
            Some((row, SummaryAt { ix, on_screen }))
        };
        let found = self.thread_return.root.and_then(summary_at);
        // Only where its summary is drawn, as the row draws it.
        let found = found
            .filter(|(row, _)| self.summary_drawn(row, ComposeTarget::Channel))
            .map(|(_, at)| at);
        let following = self
            .list
            .as_ref()
            .is_some_and(|l| l.state.is_following_tail());
        match self.thread_return.on_close(|_| found, following) {
            AfterClose::Summary { reveal } => {
                if let (Some(ix), Some(list)) = (reveal, self.list.as_ref()) {
                    crate::list_scroll::reveal(&list.state, ix);
                }
                window.focus(&self.thread_return.focus, cx);
            }
            AfterClose::Composer => self.focus_composer(window, cx),
        }
        cx.notify();
    }

    /// Draws the thread that goes back into its card, as it was.
    pub(crate) fn render_leaving_thread(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.as_it_was(|this| this.render_thread_panel(window, cx))
    }

    /// `draw` with the thread that's open, or else with the one that's leaving.
    fn as_it_was<R>(&mut self, draw: impl FnOnce(&mut Self) -> R) -> R {
        if self.thread.is_some() {
            return draw(self);
        }
        self.thread = self.thread_leaves.take();
        let drawn = draw(self);
        self.thread_leaves = self.thread.take();
        drawn
    }

    /// Close the thread, if one is open: keep its draft (what's typed, its files and
    /// quote) and an edit of one of its replies, and stop keeping it caught up.
    pub(crate) fn leave_thread(&mut self, cx: &mut Context<Self>) {
        if self.thread.is_none() {
            return;
        }
        self.keep_thread_draft(cx);
        if self
            .row_cursor
            .is_some_and(|c| c.pane == ComposeTarget::Thread)
        {
            self.row_cursor = None;
        }
        self.quick_reactions.leave(ComposeTarget::Thread);
        // Its list goes without a blur to say so.
        if self.rows_focused == Some(ComposeTarget::Thread) {
            self.rows_focused = None;
        }
        if let Some(panel) = self.thread.take() {
            let timeline = Timeline::Thread {
                channel: panel.channel,
                root: panel.root,
            };
            let mut panel = panel;
            let draft = panel.composer.take_model();
            draft.park(&mut self.parked_drafts, timeline);
            // Nothing happens to it any more.
            panel._subs.clear();
            self.thread_leaves = Some(panel);
        }
        if self
            .editing
            .as_ref()
            .is_some_and(|e| e.pane == ComposeTarget::Thread)
        {
            self.leave_edit(cx);
        }
        // Its composer's menus and ⇧⌘J palette go with it, or, unseen, they'd still
        // take clicks and Escape.
        if self.tools_for == ComposeTarget::Thread {
            self.add_menu.close();
            self.format_menu.close();
            self.tools_for = ComposeTarget::Channel;
        }
        if (self.actions.as_ref()).is_some_and(|a| a.target == ComposeTarget::Thread) {
            self.actions = None;
        }
        self.writing_in = ComposeTarget::Channel;
        self.client.show_thread(None);
    }

    /// Catch the replies up: those sent while this device was away aren't pushed.
    fn fetch_thread(&mut self, channel: ChannelId, root: MessageId, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        // They were said before: they don't arrive now.
        let catching_up = (self.thread.as_ref()).map(|panel| panel.list.moves.catch_up());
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
                let reveal = panel.reveal.take();
                this.refresh_thread_list();
                if let Some(local_id) = reveal.and_then(|r| this.held_row(r)) {
                    this.reveal_row(local_id, cx);
                }
                cx.notify();
            });
            drop(catching_up);
        })
        .detach();
    }

    /// Re-read the open thread's replies and its root (they changed, or may have).
    pub(crate) fn refresh_thread_list(&mut self) {
        let client = self.client.clone();
        let Some(panel) = self.thread.as_mut() else {
            return;
        };
        // Older replies loaded above move the keyboard's row down with them.
        let prepended = match panel.list.refresh() {
            Ok(Refreshed::Kept { prepended }) => prepended,
            Ok(Refreshed::Reset) => 0,
            Err(e) => {
                panel.error = Some(format!("Could not refresh the replies: {e}"));
                0
            }
        };
        let lacks_some = (client.thread_hole(panel.root)).is_ok_and(|hole| hole.is_some());
        panel.behind = lacks_some.then(|| panel.list.moves.catch_up());
        match client.message(panel.root) {
            Ok(Some(root)) => panel.root_row = Some(root),
            Ok(None) => {}
            Err(e) => log::warn!("reading a thread's root: {e}"),
        }
        self.settle_cursor(ComposeTarget::Thread, prepended);
    }

    pub(crate) fn render_thread_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.begin_drawing_voice_messages(ComposeTarget::Thread);
        self.video_player.begin_drawing(ComposeTarget::Thread);
        let panel = self.thread.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let place = self
            .current_channel()
            .map(crate::voice::prose_name)
            .unwrap_or_default();
        let state = panel.list.state.clone();
        let replies = panel.list.len();
        let root = panel.root_row.clone();
        let told = root.as_ref().and_then(|root| root.thread.as_ref());
        let told = told.map_or(0, |thread| thread.reply_count as usize);
        // They take the place of their shape.
        let waits = replies == 0 && told > 0 && panel.error.is_none();
        let waits = (waits && self.is_hearing()).then(|| {
            let id = SharedString::from(format!("replies-to-{}", panel.root));
            let shape = move |t: &Theme| shapes::replies(told, t);
            let coming = coming(id, "Loading replies…", shape, &t);
            (div().absolute().top_0().left_0().size_full())
                .flex()
                .flex_col()
                .child(coming)
        });
        let collapsed = root.as_ref().is_some_and(|r| self.is_collapsed(r));
        let name = SharedString::from(crate::thread_summary::panel_name(root.as_ref(), collapsed));
        let list_focus = panel.list_focus.clone();
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(4))
            .h(px(t.layout.header_height))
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
            .children(self.render_follow_button(cx))
            .child(
                icon_button("thread-close", Icon::Close, "Close the thread", &t)
                    .on_click(cx.listener(|this, _, window, cx| this.close_thread(window, cx))),
            );
        let root = root.map(|row| self.render_thread_root(&row, cx));
        let hears = self.is_hearing();
        let count = replies_said(replies, told, hears);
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
        // What keeps you from writing in the channel closes the thread's composer too.
        let composer = match self.composer_note(cx) {
            Some(note) => note,
            None => self.render_composer(ComposeTarget::Thread, window, cx),
        };
        Some(
            div()
                .id("thread-panel")
                .role(Role::Region)
                .aria_label(name)
                // Files dropped here go with the next reply.
                .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    this.add_files(ComposeTarget::Thread, paths.paths().iter().cloned(), cx)
                }))
                .flex_none()
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .child(header)
                .children(root)
                .child(divider)
                .child(
                    self.on_row_keys(
                        self.on_message_keys(
                            div()
                                .id("thread-replies")
                                .key_context("MessageList")
                                .track_focus(&list_focus)
                                .on_action(cx.listener(
                                    |this, _: &crate::shell::CopyMessage, _, cx| {
                                        if !this.copy_cursor_row(ComposeTarget::Thread, cx) {
                                            cx.propagate()
                                        }
                                    },
                                )),
                            ComposeTarget::Thread,
                            cx,
                        ),
                        ComposeTarget::Thread,
                        cx,
                    )
                    .role(Role::List)
                    .aria_label("Replies")
                    .aria_description(crate::message_row::keys_hint(ComposeTarget::Thread))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        list(
                            state.clone(),
                            cx.processor(|this, ix, window, cx| {
                                this.as_it_was(|this| {
                                    let pane = ComposeTarget::Thread;
                                    let row = this.render_moving_row(pane, ix, window, cx);
                                    this.with_pictures_under(pane, ix, row, cx)
                                })
                            }),
                        )
                        .flex_1()
                        .pb(Theme::space(4))
                        .scrollbar("replies-bar", &state, &t)
                        .on_moved(cx, Self::replies_moved),
                    )
                    .children(waits)
                    .child(sheet::soft_top(&state, &t)),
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
        if row.deleted {
            return div()
                .id("thread-root")
                .role(Role::Article)
                .aria_label(crate::thread_summary::DELETED)
                .flex_none()
                .px(Theme::space(4))
                .py(Theme::space(3))
                .child(crate::thread_summary::deleted_line(&t))
                .into_any_element();
        }
        let official = self.is_official(&row.author, cx);
        let picture = self.render_avatar(&row.author, t.layout.avatar_size, cx);
        // A right-click on the author's picture or name opens their menu (#144).
        let picture = div()
            .id("thread-root-author-picture")
            .flex_none()
            .on_mouse_down(MouseButton::Right, {
                let author = row.author.clone();
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.author_right_clicked(author.clone(), press, window, cx)
                })
            })
            .child(picture);
        let time = time_label(row.created_at_ms, &self.tz);
        let body = match (row.body.trim().is_empty(), row.gif.is_some()) {
            (false, _) => yapp_client_core::format::rendered(&row.body).text,
            (true, true) => "GIF".to_owned(),
            (true, false) => files_said(&row.attachments).unwrap_or_default(),
        };
        let label = SharedString::from(format!(
            "{}{}, {time}: {}",
            row.author.display_name,
            match row.author.bot {
                true => format!(" {}", crate::ui::pill::spoken(official)),
                false => String::new(),
            },
            body.chars().take(280).collect::<String>()
        ));
        // What the message holds, as in the channel: its text (custom emoji as images),
        // then its files and GIF.
        let text = (!row.body.trim().is_empty()).then(|| {
            let shown = yapp_client_core::format::rendered(&row.body);
            let menu = RowMenu::of_message(row.local_id, ComposeTarget::Thread);
            let numbers = self.numbers_in(row);
            div()
                .debug_selector(|| "thread-root-text".into())
                .text_size(px(t.size.body))
                .line_height(px(MESSAGE_ROW))
                .child(self.render_message_text(shown, c.text, menu, numbers, None, cx))
        });
        // The rows of a file or a link in it alone: the message's are on its row in the channel.
        let mut menu = self.render_row_menu(ComposeTarget::Thread, row, &[], cx);
        let files = (!row.attachments.is_empty()).then(|| {
            let files = self.render_attachments(row, ComposeTarget::Thread, cx);
            div().relative().child(files).children(menu.take())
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
                                    .role(Role::Button)
                                    .aria_label(SharedString::from(format!(
                                        "{}'s profile",
                                        shown_name(&row.author)
                                    )))
                                    .map(reachable)
                                    .focus_visible(|s| s.underline())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .map(|d| opens_card(d, &row.author, cx))
                                    .on_click({
                                        let author = row.author.clone();
                                        cx.listener(move |this, click, window, cx| {
                                            let opener = Opener::Author;
                                            this.toggle_profile_card(
                                                author.clone(),
                                                opener,
                                                click,
                                                window,
                                                cx,
                                            )
                                        })
                                    })
                                    .on_mouse_down(MouseButton::Right, {
                                        let author = row.author.clone();
                                        cx.listener(move |this, press, window, cx| {
                                            cx.stop_propagation();
                                            this.author_right_clicked(
                                                author.clone(),
                                                press,
                                                window,
                                                cx,
                                            )
                                        })
                                    })
                                    .child(row.author.display_name.clone())
                                    .map(|name| {
                                        let place = MenuPlace::ThreadAuthor;
                                        self.author_with_menu(name, &row.author, place, cx)
                                    }),
                            )
                            .when(row.author.bot, |d| {
                                d.child(crate::ui::pill::bot_tag(official, &t))
                            })
                            .child(
                                div()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .child(time),
                            ),
                    )
                    .children(text)
                    .children(files)
                    .children(menu)
                    .children(gif),
            )
            .scrolls(&t)
            .into_any_element()
    }

    /// The line under the thread's composer: what went wrong, or "Also send to
    /// #channel", or (while that isn't offered) that replies stay in the thread.
    pub(crate) fn render_thread_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let panel = self.thread.as_ref()?;
        Some(match &panel.error {
            Some(e) => problem(e.clone(), &t)
                .font_weight(FontWeight::MEDIUM)
                .into_any_element(),
            None => match self.render_also_send(cx) {
                Some(check) => check,
                None => note(HINT, &t).into_any_element(),
            },
        })
    }
}

/// What's said over the replies: how many are `here`, or how many the server `told` of while none
/// of them is.
fn replies_said(here: usize, told: usize, hears: bool) -> String {
    let count = |n: usize| match n {
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    match (here, told) {
        (0, 0) => "No replies yet".to_owned(),
        (0, told) if !hears => format!("{}, here once you're back online", count(told)),
        (0, told) => count(told),
        (here, _) => count(here),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_is_only_called_empty_when_it_is() {
        assert_eq!(replies_said(0, 0, true), "No replies yet");
        assert_eq!(replies_said(0, 3, true), "3 replies");
        assert_eq!(
            replies_said(0, 1, false),
            "1 reply, here once you're back online"
        );
        assert_eq!(replies_said(2, 3, true), "2 replies");
    }

    /// Slice 8: closing a thread takes focus back to the summary under its root when
    /// the channel shows that row, else to the channel's composer.
    #[gpui::test]
    fn closing_a_thread_returns_to_its_summary(cx: &mut gpui::TestAppContext) {
        let at = |ix, on_screen| Some(SummaryAt { ix, on_screen });
        let mut back = cx.update(|cx| ThreadReturn::new(cx.focus_handle()));
        assert_eq!(
            back.on_close(|_| at(3, true), false),
            AfterClose::Composer,
            "none opened"
        );
        back.opened(42);
        assert!(back.is(42) && !back.is(7));
        assert_eq!(
            back.on_close(
                |id| (id == 42).then_some(SummaryAt {
                    ix: 5,
                    on_screen: false
                }),
                false
            ),
            AfterClose::Summary { reveal: Some(5) },
            "scrolled to"
        );
        assert_eq!(
            back.on_close(|_| None, false),
            AfterClose::Composer,
            "not drawn"
        );
        assert_eq!(
            back.on_close(|_| at(5, true), false),
            AfterClose::Summary { reveal: None },
            "on screen, nothing scrolls"
        );
        for on_screen in [true, false] {
            assert_eq!(
                back.on_close(|_| at(5, on_screen), true),
                AfterClose::Composer,
                "at the newest message you type on"
            );
        }
    }
}
