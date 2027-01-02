//! The line under a message that has a thread ("3 replies · Bob, Carol · 2 min ago"),
//! which opens it; "Replied in a thread" under a reply also sent to the channel; and when
//! a message may start a thread (ADR-0015).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::cache::{DeliveryState, MessageView, ThreadSummary};
use yapp_domain::{MessageId, UserId};

use crate::beside_chat::{Card, Face, Left, Line};
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::message_list::moment_label;
use crate::search::Reply;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// What's left of a deleted message that still has a thread.
pub const DELETED: &str = "Message deleted";

/// "Message deleted", quiet, as a deleted root shows in the channel and atop its thread.
pub fn deleted_line(t: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .text_size(px(t.size.small))
        .text_color(t.colors.muted)
        .italic()
        .child(icon(Icon::Delete, 14.0, t.colors.muted))
        .child(DELETED)
}

/// How much is seen of a line whose thread is open.
const QUIET: f32 = 0.6;

/// The dot of a line with replies you haven't read.
const DOT: f32 = 8.0;

/// So many things `wide`, each with the line's gap after it.
fn room_for(things: usize, wide: f32) -> gpui::Pixels {
    (px(wide) + Theme::space(2)) * things as f32
}

/// How many repliers the line names.
const NAMED: usize = 2;
/// The pictures shown before the line.
const FACE: f32 = 18.0;

/// "1 reply" or "n replies", the others who replied last (not you), and when the last
/// reply came.
pub fn summary_line(thread: &ThreadSummary, me: UserId, now_ms: i64, tz: &TimeZone) -> String {
    let count = match thread.reply_count {
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    let names: Vec<&str> = others(thread, me)
        .take(NAMED)
        .map(|u| u.display_name.as_str())
        .collect();
    let when = ago(thread.last_reply_at_ms, now_ms, tz);
    match names.is_empty() {
        true => format!("{count} · {when}"),
        false => format!("{count} · {} · {when}", names.join(", ")),
    }
}

/// What a screen reader says of the summary button: "3 replies, last from Carol 2 min
/// ago, open thread".
pub fn summary_label(thread: &ThreadSummary, me: UserId, now_ms: i64, tz: &TimeZone) -> String {
    let count = match thread.reply_count {
        1 => "1 reply".to_owned(),
        n => format!("{n} replies"),
    };
    let last = match thread.repliers.first() {
        Some(u) if u.id == me => "you".to_owned(),
        Some(u) => u.display_name.clone(),
        None => "someone".to_owned(),
    };
    let when = ago_spoken(thread.last_reply_at_ms, now_ms, tz);
    format!("{count}, last from {last} {when}, open thread")
}

/// What a screen reader calls the thread panel: the message it's under, by its author
/// and the start of its text, or that it's deleted.
/// A blocked author's message is folded, so its name and words aren't read out either.
pub fn panel_name(root: Option<&MessageView>, collapsed: bool) -> String {
    match root {
        None => "Thread".to_owned(),
        Some(root) if root.deleted => format!("Thread: {DELETED}"),
        Some(_) if collapsed => "Thread: message from a blocked user".to_owned(),
        Some(root) => {
            let text = crate::replies::preview(&root.body, &root.attachments, root.gif.is_some());
            let who = match root.author.display_name.as_str() {
                "" => root.author.username.as_str(),
                name => name,
            };
            format!("Thread: {who}, {text}")
        }
    }
}

/// Whether a row draws its thread's summary button: in the channel only (the thread's
/// own head doesn't open itself), with replies, and unless its author is blocked and it's
/// folded (a deleted root has nothing to fold).
pub fn summary_shown(in_channel: bool, replies: u32, deleted: bool, collapsed: bool) -> bool {
    in_channel && replies > 0 && (deleted || !collapsed)
}

/// [`ago`] in words, for a screen reader: "just now", "1 minute ago", "3 hours ago",
/// or the date and time after a day.
pub(crate) fn ago_spoken(ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    let minutes = (now_ms - ms).max(0) / 60_000;
    match minutes {
        0 => "just now".to_owned(),
        1 => "1 minute ago".to_owned(),
        m if m < 60 => format!("{m} minutes ago"),
        m if m < 120 => "1 hour ago".to_owned(),
        m if m < 24 * 60 => format!("{} hours ago", m / 60),
        _ => moment_label(ms, tz),
    }
}

/// The people who replied last, newest first, without you.
fn others(
    thread: &ThreadSummary,
    me: UserId,
) -> impl Iterator<Item = &yapp_protocol::http::UserDto> {
    thread.repliers.iter().filter(move |u| u.id != me)
}

/// "just now", "5 min ago", "3 h ago", or the date and time after a day.
pub(crate) fn ago(ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    let minutes = (now_ms - ms).max(0) / 60_000;
    match minutes {
        0 => "just now".to_owned(),
        m if m < 60 => format!("{m} min ago"),
        m if m < 24 * 60 => format!("{} h ago", m / 60),
        _ => moment_label(ms, tz),
    }
}

/// The thread a channel row is a reply in, and the row's id, if it's a sent reply also
/// sent to the channel: what "Replied in a thread" opens.
pub fn replied_in_thread(row: &MessageView) -> Option<(MessageId, MessageId)> {
    match (row.thread_root, row.id, row.seq) {
        (Some(root), Some(id), Some(_)) => Some((root, id)),
        _ => None,
    }
}

/// What ⇧⌘T and "Reply in thread to the last message" start a thread under: the
/// newest of `rows` (oldest first) if it can start one, else nothing. Never an older
/// message past a send of yours still on its way, or a reply also sent to the channel:
/// that would open a thread you didn't mean (review of #221).
pub fn thread_target(rows: &[MessageView], server_has_threads: bool) -> Option<&MessageView> {
    rows.last()
        .filter(|row| can_start_thread(row, server_has_threads))
}

/// Whether ⇧⌘T may start a thread now: only while writing in the channel, with nothing
/// over it (a panel, the actions palette, an edit or a confirmation). Not from another
/// thread's composer, whose reply it would replace (review of #221).
pub fn thread_key_allowed(writing_in_channel: bool, anything_over_it: bool) -> bool {
    writing_in_channel && !anything_over_it
}

/// Whether "Reply in thread" is offered on `row`: a message the server has, in the
/// channel itself (threads don't nest), not a call's record, on a server with threads.
pub fn can_start_thread(row: &MessageView, server_has_threads: bool) -> bool {
    server_has_threads
        && row.id.is_some()
        && row.state == DeliveryState::Sent
        && row.thread_root.is_none()
        && row.call.is_none()
}

impl Shell {
    /// Whether `row` in `pane` draws its summary button ([`summary_shown`]).
    pub(crate) fn summary_drawn(&self, row: &MessageView, pane: ComposeTarget) -> bool {
        let replies = row.thread.as_ref().map_or(0, |t| t.reply_count);
        summary_shown(
            pane == ComposeTarget::Channel,
            replies,
            row.deleted,
            self.is_collapsed(row),
        )
    }

    /// The summary line under `row`, if it draws one in `pane`; clicking it opens the
    /// thread.
    pub(crate) fn render_thread_summary(
        &mut self,
        row: &MessageView,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.summary_drawn(row, pane) {
            return None;
        }
        let thread = row.thread.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let me = self.client.user_id();
        let line = summary_line(thread, me, crate::message_list::now_ms(), &self.tz);
        let repliers: Vec<_> = others(thread, me).take(NAMED).cloned().collect();
        let faces: Vec<AnyElement> = repliers
            .iter()
            .map(|u| self.render_avatar(u, FACE, cx))
            .collect();
        let local_id = row.local_id;
        let opened = row.clone();
        let now = crate::message_list::now_ms();
        // A followed thread with replies you haven't read: a dot, and said first.
        let unread = row.id.is_some_and(|id| self.followed.of(id) > 0);
        let label = summary_label(thread, me, now, &self.tz);
        let label = SharedString::from(match unread {
            true => format!("New replies, {label}"),
            false => label,
        });
        let (count, rest) = line.split_once(" · ").unwrap_or((line.as_str(), ""));
        let card = Card::Thread(local_id);
        let left = self.beside.left_of(&card);
        let face = Face {
            fill: c.panel,
            round: px(t.radius.md),
            picture: None,
            draws: Some(
                Line {
                    glyph: Some(Icon::Thread),
                    words: SharedString::from(line.clone()),
                    left: Theme::space(2),
                    between: room_for(repliers.len(), FACE) + room_for(usize::from(unread), DOT),
                    size: px(t.size.small),
                }
                .draws(&t),
            ),
        };
        let lies = self.beside.cards.lies(pane, card, face);
        // People read it while its thread is open too: it's only quieter.
        let words_show = match left {
            Left::All => 1.0,
            Left::Outline(shows) => QUIET * shows,
        };
        let content = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .opacity(words_show);
        Some(
            div()
                .id(("thread-summary", local_id as u64 as usize))
                .role(Role::Button)
                .aria_label(label)
                .map(reachable)
                .when(self.thread_return.is(local_id), |d| {
                    d.track_focus(&self.thread_return.focus)
                })
                // A chip under the message: the repliers' faces, the count, the rest
                // quiet (#166).
                .mt(px(4.0))
                .self_start()
                .max_w_full()
                .relative()
                .px(Theme::space(2))
                .py(px(3.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .when(left == Left::All, |d| d.bg(c.panel))
                .cursor_pointer()
                .text_size(px(t.size.small))
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_thread(&opened, window, cx)),
                )
                .child(
                    content
                        .child(icon(Icon::Thread, 14.0, c.soft))
                        .when(unread, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .size(px(DOT))
                                    .rounded_full()
                                    .bg(c.accent_strong),
                            )
                        })
                        .children(faces)
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.accent_text)
                                .child(count.to_owned()),
                        )
                        .child(div().min_w_0().truncate().text_color(c.muted).child(
                            if rest.is_empty() {
                                String::new()
                            } else {
                                format!("· {rest}")
                            },
                        )),
                )
                .child(lies)
                .into_any_element(),
        )
    }

    /// A deleted message whose thread has replies, where it was: "Message deleted" and
    /// its summary line, which still opens the thread.
    pub(crate) fn render_deleted_root(
        &mut self,
        row: &MessageView,
        pane: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let summary = self.render_thread_summary(row, pane, cx);
        div()
            .id(("deleted-root", row.local_id as u64 as usize))
            .role(Role::Article)
            .aria_label(DELETED)
            .px(Theme::space(4))
            .py(Theme::space(1))
            .flex()
            .flex_col()
            .child(deleted_line(&t))
            .children(summary)
            .into_any_element()
    }

    /// Under a reply also sent to the channel: "Replied in a thread", which opens the
    /// thread at it.
    pub(crate) fn render_replied_in_thread(
        &mut self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (root, reply) = replied_in_thread(row)?;
        let channel = self.channel?;
        let t = self.theme;
        let c = t.colors;
        Some(
            div()
                .id(("replied-in-thread", row.local_id as u64 as usize))
                .role(Role::Link)
                .aria_label("Replied in a thread: open the thread")
                .map(reachable)
                .mt(px(2.0))
                .self_start()
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .px(px(2.0))
                .rounded(px(t.radius.sm))
                .cursor_pointer()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .hover(|s| s.text_color(c.accent_text))
                .focus_visible(|s| s.bg(c.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_thread_at(channel, root, Reply::Server(reply), window, cx)
                }))
                .child(icon(Icon::Thread, 12.0, c.muted))
                .child("Replied in a thread")
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{MessageId, Seq};
    use yapp_protocol::http::UserDto;

    fn person(name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    // 2025-01-06 09:00:00 UTC
    const NOW: i64 = 1_736_154_000_000;

    fn thread(count: u32, repliers: &[&UserDto], last_ms: i64) -> ThreadSummary {
        ThreadSummary {
            reply_count: count,
            last_reply_at_ms: last_ms,
            repliers: repliers.iter().map(|u| (*u).clone()).collect(),
        }
    }

    #[test]
    fn summary_line_says_count_faces_and_when() {
        let tz = TimeZone::UTC;
        let (me, bob, carol, dan) = (person("Me"), person("Bob"), person("Carol"), person("Dan"));
        let line = |t: &ThreadSummary| summary_line(t, me.id, NOW, &tz);
        assert_eq!(
            line(&thread(1, &[&bob], NOW - 20_000)),
            "1 reply · Bob · just now"
        );
        assert_eq!(
            line(&thread(3, &[&bob, &carol, &dan], NOW - 2 * 60_000)),
            "3 replies · Bob, Carol · 2 min ago",
            "the two who replied last"
        );
        assert_eq!(
            line(&thread(2, &[&me], NOW - 3 * 3_600_000)),
            "2 replies · 3 h ago",
            "no faces for your own"
        );
        assert_eq!(
            line(&thread(4, &[&me, &bob], NOW - 26 * 3_600_000)),
            "4 replies · Bob · 5 Jan 2025, 07:00",
            "you're left out, and an older reply shows its date"
        );
    }

    /// Threads by keyboard: the summary line is a button that says what it opens.
    #[test]
    fn the_summary_button_names_the_count_the_last_replier_and_when() {
        let tz = TimeZone::UTC;
        let (me, bob, carol) = (person("Me"), person("Bob"), person("Carol"));
        let label = |t: &ThreadSummary| summary_label(t, me.id, NOW, &tz);
        assert_eq!(
            label(&thread(3, &[&carol, &bob], NOW - 2 * 60_000)),
            "3 replies, last from Carol 2 minutes ago, open thread"
        );
        assert_eq!(
            label(&thread(1, &[&me], NOW - 20_000)),
            "1 reply, last from you just now, open thread"
        );
        // Slice 8: spoken in words, not the line's abbreviations.
        assert_eq!(
            label(&thread(2, &[&bob], NOW - 60_000)),
            "2 replies, last from Bob 1 minute ago, open thread"
        );
        assert_eq!(
            label(&thread(2, &[&bob], NOW - 3 * 3_600_000)),
            "2 replies, last from Bob 3 hours ago, open thread"
        );
    }

    /// Slice 8: the thread panel is a region named for the message it's under.
    #[test]
    fn the_thread_panel_is_named_for_its_root() {
        let mut root = row(DeliveryState::Sent);
        root.body = "lunch?\nat noon".into();
        assert_eq!(
            panel_name(Some(&root), false),
            "Thread: Bob, lunch?",
            "its first line"
        );
        // #243 review: folded, so neither its author nor its words are read out.
        assert_eq!(
            panel_name(Some(&root), true),
            "Thread: message from a blocked user"
        );
        root.deleted = true;
        assert_eq!(panel_name(Some(&root), false), "Thread: Message deleted");
        assert_eq!(panel_name(None, false), "Thread");
    }

    /// #243 review: focus only returns to a summary that's drawn.
    #[test]
    fn the_summary_shows_in_the_channel_with_replies_unless_folded() {
        assert!(summary_shown(true, 2, false, false));
        assert!(
            !summary_shown(false, 2, false, false),
            "not atop its own thread"
        );
        assert!(!summary_shown(true, 0, false, false), "no replies");
        assert!(
            !summary_shown(true, 2, false, true),
            "its author is blocked"
        );
        assert!(
            summary_shown(true, 2, true, true),
            "a deleted root has nothing to fold"
        );
    }

    fn row(state: DeliveryState) -> MessageView {
        MessageView {
            local_id: 1,
            id: matches!(state, DeliveryState::Sent).then(MessageId::new),
            seq: matches!(state, DeliveryState::Sent).then(|| Seq::try_from(1).unwrap()),
            author: person("Bob"),
            body: "b".into(),
            created_at_ms: 0,
            state,
            held_until_ms: None,
            edited: false,
            attachments: Vec::new(),
            reply_to: None,
            reactions: Vec::new(),
            reactions_wait: Vec::new(),
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            components: Vec::new(),
            poll: None,
            event: None,
            play: None,
            silent: false,
            deleted: false,
            forwarded: None,
            link_cards: Vec::new(),
        }
    }

    /// Review of #221: only the newest row, never one further back.
    #[test]
    fn the_last_message_is_the_newest_row_or_nothing() {
        let older = MessageView {
            local_id: 1,
            ..row(DeliveryState::Sent)
        };
        let newest = MessageView {
            local_id: 2,
            ..row(DeliveryState::Sent)
        };
        let rows = [older.clone(), newest.clone()];
        assert_eq!(thread_target(&rows, true).map(|r| r.local_id), Some(2));
        let pending = MessageView {
            local_id: 3,
            ..row(DeliveryState::Pending)
        };
        assert_eq!(
            thread_target(&[older.clone(), pending], true),
            None,
            "not past your send on its way"
        );
        let also_sent = MessageView {
            local_id: 4,
            thread_root: Some(MessageId::new()),
            ..row(DeliveryState::Sent)
        };
        assert_eq!(
            thread_target(&[older, also_sent], true),
            None,
            "a reply's channel copy"
        );
        assert_eq!(thread_target(&[], true), None);
    }

    #[test]
    fn the_thread_key_works_only_from_the_channel_with_nothing_open() {
        assert!(thread_key_allowed(true, false));
        assert!(!thread_key_allowed(false, false), "writing in a thread");
        assert!(
            !thread_key_allowed(true, true),
            "a panel or palette is open"
        );
    }

    #[test]
    fn start_thread_only_on_sent_messages() {
        let sent = row(DeliveryState::Sent);
        assert!(can_start_thread(&sent, true));
        assert!(
            !can_start_thread(&sent, false),
            "not on a server without threads"
        );
        assert!(!can_start_thread(&row(DeliveryState::Pending), true));
        assert!(!can_start_thread(
            &row(DeliveryState::Failed { reason: "x".into() }),
            true
        ));
        let reply = MessageView {
            thread_root: Some(MessageId::new()),
            ..row(DeliveryState::Sent)
        };
        assert!(!can_start_thread(&reply, true), "threads don't nest");
        let record = MessageView {
            call: Some(yapp_protocol::http::CallRecordDto {
                started_at: time::OffsetDateTime::UNIX_EPOCH,
                ended_at: time::OffsetDateTime::UNIX_EPOCH,
                missed: false,
            }),
            ..row(DeliveryState::Sent)
        };
        assert!(!can_start_thread(&record, true), "a call's record");
    }

    #[test]
    fn only_a_sent_reply_also_in_the_channel_links_to_its_thread() {
        let root = MessageId::new();
        let sent = row(DeliveryState::Sent);
        assert_eq!(replied_in_thread(&sent), None, "a channel message");
        let also = MessageView {
            thread_root: Some(root),
            ..sent.clone()
        };
        assert_eq!(replied_in_thread(&also), Some((root, also.id.unwrap())));
        let only_in_thread = MessageView {
            seq: None,
            ..also.clone()
        };
        assert_eq!(replied_in_thread(&only_in_thread), None);
        let pending = MessageView { id: None, ..also };
        assert_eq!(replied_in_thread(&pending), None, "not sent yet");
    }
}
