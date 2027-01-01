//! Reading on from where you stopped. A channel still opens at its newest message, but
//! what's unread above the screen is no longer marked read just because the bottom is in
//! view: a bar over the messages says how much is new and since when, and takes you to
//! the first of them or marks them read. Reading on from there marks as far as you got,
//! and a pill at the bottom says how much is left. A message is read only once it has been
//! on the screen: a jump, by the pill, a search hit or a link, leaves what it skips unread.
//!
//! Someone at the bottom of an up-to-date channel notices nothing: new messages that fit
//! on the screen are read as they're drawn, and no rows are watched while nothing is
//! unread.

mod model;
#[cfg(test)]
mod shell_tests;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, FollowMode, InteractiveElement as _, IntoElement as _,
    ListOffset, ParentElement as _, Pixels, Role, StatefulInteractiveElement as _, Styled as _,
    Window, actions, canvas, div, px,
};
use yapp_domain::{ChannelId, Seq};

pub(crate) use model::CatchingUp;
use model::{News, View, in_view};

use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::message_list::{now_ms, past_label};
use crate::popover::pressed_at;
use crate::sections::Part;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::ghost_button;
use crate::ui::focus::reachable;
use crate::ui::tooltip::Tips as _;
use crate::unread::badge;

actions!(
    yapp_reading,
    [
        /// Mark the open channel read, wherever you are in it.
        MarkOpenRead
    ]
);

/// Where this draw put the open channel's rows, while something in it is unread.
pub(crate) type DrawnRows = Rc<RefCell<Vec<(Seq, Bounds<Pixels>)>>>;

impl Shell {
    /// Whether the open channel's rows are being watched as they're read: something is
    /// unread, and you didn't mark it unread yourself.
    fn catching_up_in(&self) -> Option<ChannelId> {
        self.channel
            .filter(|&ch| self.kept_unread != Some(ch) && self.unread_of(ch) > 0)
    }

    /// Call before drawing the open channel's messages: forget the last draw's rows, and
    /// once nothing is unread, how far you'd got.
    pub(crate) fn begin_catching_up(&mut self) {
        self.drawn_rows.borrow_mut().clear();
        if self.channel.is_none_or(|ch| self.unread_of(ch) == 0) {
            self.catching_up = CatchingUp::default();
        }
    }

    /// `row` (at `ix` in the open channel's list), noting where it's drawn while
    /// something is unread.
    pub(crate) fn watch_row(&self, ix: usize, row: AnyElement) -> AnyElement {
        let list = self
            .list
            .as_ref()
            .filter(|_| self.catching_up_in().is_some());
        let Some(seq) = list.and_then(|l| l.view.seq_at(ix)) else {
            return row;
        };
        let drawn = self.drawn_rows.clone();
        div()
            .relative()
            .w_full()
            .child(row)
            .child(
                canvas(
                    move |bounds, _, _| drawn.borrow_mut().push((seq, bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }

    /// Over the open channel's messages (whose element must be `relative`): the bar and
    /// the pill, and what looks at the rows once they're placed. Draw it after the list.
    pub(crate) fn render_catching_up(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(channel) = self.catching_up_in() else {
            return Vec::new();
        };
        let shell = cx.entity().downgrade();
        // Not during the draw: looking may mark messages read and draw again.
        let look = canvas(
            move |_, _, cx| {
                let shell = shell.clone();
                cx.defer(move |cx| {
                    let _ = shell.update(cx, |this, cx| this.look_at_rows(cx));
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
        .into_any_element();
        let shown = match self.catching_up.news() {
            Some(News::Above) => Some(self.render_bar(channel, cx)),
            Some(News::Below) => Some(self.render_pill(channel, cx)),
            None => None,
        };
        [look].into_iter().chain(shown).collect()
    }

    /// Mark read what the last draw showed you, and see where the rest is.
    fn look_at_rows(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.catching_up_in() else {
            return;
        };
        if !self.window_active || self.channel_covered() {
            return;
        }
        let Some(list) = self.list.as_ref() else {
            return;
        };
        let window = list.state.viewport_bounds();
        let at_newest = list.state.is_following_tail();
        let seen = in_view(&self.drawn_rows.borrow(), window);
        let Some((first, last)) = seen else {
            return;
        };
        let (read, held) = match (
            self.client.read_up_to(channel),
            self.client.holds_unread(channel),
        ) {
            (Ok(read), Ok(held)) => (read, held),
            (Err(e), _) | (_, Err(e)) => {
                log::warn!("reading how far you've read: {e}");
                return;
            }
        };
        let next = |seq| (list.view.first_after(seq)).and_then(|ix| list.view.seq_at(ix));
        let before = self.catching_up.news();
        let view = View {
            first,
            last,
            read,
            held,
            at_newest,
        };
        let seen_to = self.catching_up.look(view, next);
        let now = self.catching_up.news();
        if now != before {
            if now == Some(News::Above) {
                // The line goes above the first of them, also when they came while the
                // window was in the background.
                self.new_after = Some(read);
            }
            cx.notify();
        }
        if let Some(seq) = seen_to {
            self.mark_seen(channel, Some(seq), cx);
        }
    }

    /// The open forum is drawn. It shows its posts and not the messages, so seeing those reads
    /// it all; but only once it's known what else this draw has: what it was opened for may be
    /// one thread, in the posts' place.
    pub(crate) fn watch_forum(&self, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = shell.update(cx, |this, cx| this.read_forum(cx));
        });
    }

    fn read_forum(&mut self, cx: &mut Context<Self>) {
        let forum = self.current_channel().map(|ch| (ch.id, ch.latest_seq));
        let Some((channel, newest)) = forum.filter(|&(ch, _)| self.is_forum(ch)) else {
            return;
        };
        if !self.window_active || self.channel_covered() || self.kept_unread == Some(channel) {
            return;
        }
        if self.unread_of(channel) > 0 && self.catching_up.reads_forum(newest) {
            self.mark_seen(channel, None, cx);
        }
    }

    /// Tell your other devices you just read `channel`, up to `seq` or all of it.
    pub(crate) fn mark_seen(&self, channel: ChannelId, seq: Option<Seq>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match seq {
                Some(seq) => client.mark_read_to(channel, seq).await,
                None => client.mark_read(channel).await,
            }
        });
        cx.background_executor()
            .spawn(async move {
                match job.await {
                    Ok(Err(e)) => log::warn!("marking read: {e}"),
                    Err(e) => log::warn!("marking read: {e}"),
                    Ok(Ok(())) => {}
                }
            })
            .detach();
    }

    /// Whether that bar lies along the top of the open channel's messages.
    pub(crate) fn new_bar_shows(&self) -> bool {
        let shown = self.catching_up_in().is_some();
        shown && matches!(self.catching_up.news(), Some(News::Above))
    }

    /// "42 new since yesterday 18:02 · Go to the first · Mark as read", along the top.
    fn render_bar(&mut self, channel: ChannelId, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let says = self.news_since(channel);
        let go = match self.catching_up.fetching {
            true => "Loading…",
            false => "Go to the first",
        };
        div()
            .absolute()
            .top(Theme::space(2))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("new-messages-bar")
                    .debug_selector(|| "new-messages-bar".into())
                    .role(Role::Status)
                    .aria_label(says.clone())
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .pl(Theme::space(3))
                    .pr(Theme::space(1))
                    .py(px(4.0))
                    .rounded(px(t.radius.md))
                    .bg(c.panel)
                    .border_1()
                    .border_color(c.line)
                    .shadow_md()
                    .text_size(px(t.size.small))
                    .text_color(c.soft)
                    .child(div().min_w_0().truncate().child(says))
                    .child(
                        ghost_button("go-to-first-new", go, &t).on_click(cx.listener(
                            move |this, click: &ClickEvent, window, cx| {
                                this.go_to_first_new(pressed_at(click).is_none(), window, cx)
                            },
                        )),
                    )
                    .child(
                        ghost_button("mark-new-read", "Mark as read", &t)
                            .tip(crate::ui::tooltip::Tooltip::with_keys(
                                "Mark as read",
                                Some(crate::keys::MARK_READ.shown()),
                                t,
                            ))
                            .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                                this.mark_open_channel_read(cx);
                                if pressed_at(click).is_none() {
                                    // The bar goes, and the keys with it.
                                    this.focus_composer(window, cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    /// "12 new ↓" in the bottom corner, back to the newest.
    fn render_pill(&self, channel: ChannelId, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let n = badge(self.unread_of(channel)).unwrap_or_default();
        div()
            .absolute()
            .bottom(Theme::space(2))
            .right(Theme::space(4))
            .child(
                div()
                    .id("go-to-newest")
                    .role(Role::Button)
                    .aria_label(format!("{n} new below. Go to the newest"))
                    .occlude()
                    .map(reachable)
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .px(Theme::space(3))
                    .py(px(4.0))
                    .rounded_full()
                    .bg(c.accent_strong)
                    .text_color(c.on_strong)
                    .text_size(px(t.size.small))
                    .shadow_md()
                    .border_2()
                    .border_color(c.accent_strong)
                    .focus_visible(|s| s.border_color(c.text))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                        if let Some(list) = &this.list {
                            list.state.set_follow_mode(FollowMode::Tail);
                        }
                        if pressed_at(click).is_none() {
                            this.focus_composer(window, cx);
                        }
                        cx.notify();
                    }))
                    .child(format!("{n} new"))
                    .child(icon(Icon::Unfold, 14.0, c.on_strong))
                    .child(self.toast_room.keeps_off(Part::Messages)),
            )
            .into_any_element()
    }

    /// How many are new, and since when if the first of them is here to say.
    pub(crate) fn news_since(&mut self, channel: ChannelId) -> String {
        let n = badge(self.unread_of(channel)).unwrap_or_default();
        match self.first_new_at(channel) {
            Some(ms) => format!("{n} new since {}", past_label(ms, now_ms(), &self.tz)),
            None => format!("{n} new"),
        }
    }

    /// When the first unread message was sent, if it's here.
    fn first_new_at(&mut self, channel: ChannelId) -> Option<i64> {
        if !self.client.holds_unread(channel).ok()? {
            return None;
        }
        let read = self.client.read_up_to(channel).ok()?;
        let list = self.list.as_mut()?;
        let ix = list.view.first_after(read)?;
        Some(list.row(ix)?.created_at_ms)
    }

    /// ⇧Esc, or the bar's "Mark as read".
    pub(crate) fn mark_open_channel_read(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.filter(|&ch| self.unread_of(ch) > 0) else {
            return;
        };
        if self.channel_covered() {
            return;
        }
        self.kept_unread = None;
        self.mark_channel_read(channel, cx);
    }

    /// Scroll to the first message you haven't read, loading back to it if it isn't here
    /// yet. `keys`: from the keyboard, which then stays on that message.
    pub(crate) fn go_to_first_new(
        &mut self,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel.filter(|_| !self.catching_up.fetching) else {
            return;
        };
        if self.client.holds_unread(channel).unwrap_or(true) {
            self.show_first_new(channel, keys, window, cx);
            return;
        }
        self.catching_up.fetching = true;
        cx.notify();
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.load_unread(channel).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.channel != Some(channel) {
                    return;
                }
                this.catching_up.fetching = false;
                const WHAT: &str = "Couldn't load the first new message";
                match result {
                    Ok(Ok(reached)) => {
                        this.refresh_list();
                        this.show_first_new(channel, keys, window, cx);
                        if !reached {
                            this.show_problem(
                                "There's more before this. Press “Go to the first” again to \
                                 go further back.",
                            );
                        }
                    }
                    Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                    Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Put the first unread message held here at the top of the view.
    fn show_first_new(
        &mut self,
        channel: ChannelId,
        keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(read) = self.client.read_up_to(channel) else {
            return;
        };
        let Some(list) = self.list.as_ref() else {
            return;
        };
        let Some(ix) = list.view.first_after(read) else {
            return;
        };
        let before = match self.is_dealt(channel) {
            true => crate::catch_up::BEFORE,
            false => 0,
        };
        list.state.scroll_to(ListOffset {
            item_ix: ix.saturating_sub(before),
            offset_in_item: px(0.0),
        });
        self.new_after = Some(read);
        if keys {
            self.put_cursor(ComposeTarget::Channel, Some(ix));
            window.focus(&self.list_focus, cx);
        }
        cx.notify();
    }
}
