//! Unread state in the desktop app (M1 slice 6): sidebar badges, the "New messages"
//! line, and marking a channel read while you're looking at it (what counts as read is
//! `catching_up.rs`'s), or unread from a message on (right-click menus, slice 2).

use gpui::Context;
use yapp_client_core::cache::{ChannelSummary, MessageView};
use yapp_domain::{ChannelId, Seq, UserId};

use crate::shell::Shell;

/// The sidebar badge for `n` unread messages; none when everything is read.
pub fn badge(n: u32) -> Option<String> {
    match n {
        0 => None,
        1..=99 => Some(n.to_string()),
        _ => Some("99+".into()),
    }
}

/// The sidebar badge for `n` unread messages that mention you, shown instead of the
/// plain count; none without any.
pub fn mention_badge(n: u32) -> Option<String> {
    badge(n).map(|n| format!("@{n}"))
}

/// What a sidebar row's badge shows.
#[derive(Debug, PartialEq, Eq)]
pub enum RowBadge {
    /// Unread messages that mention you, in the warning colour.
    Mentions(String),
    Unread(String),
}

/// A row's badge: mentions of you first; the plain count only if it isn't muted.
pub fn row_badge(unread: u32, mentions: u32, muted: bool) -> Option<RowBadge> {
    match (mention_badge(mentions), muted) {
        (Some(m), _) => Some(RowBadge::Mentions(m)),
        (None, true) => None,
        (None, false) => badge(unread).map(RowBadge::Unread),
    }
}

/// What a workspace's tile in the rail shows about its channels.
#[derive(Debug, PartialEq, Eq)]
pub enum Attention {
    None,
    /// Something unread in a channel you haven't muted.
    Unread,
    /// How many of the unread messages are for you, in any of its channels (muted too). The
    /// same ones count on Home, which has them of every workspace.
    ForYou(String),
}

pub fn workspace_attention(channels: &[ChannelSummary]) -> Attention {
    let for_you = channels.iter().map(|c| c.mentions).sum();
    if let Some(number) = badge(for_you) {
        return Attention::ForYou(number);
    }
    match channels.iter().any(|c| c.unread > 0 && !c.muted) {
        true => Attention::Unread,
        false => Attention::None,
    }
}

/// From `current`, the next (or, not `forward`, previous) of the sidebar's `rows` that
/// wants attention, wrapping around; never `current` itself.
pub fn next_unread(
    rows: &[(ChannelId, bool)],
    current: Option<ChannelId>,
    forward: bool,
) -> Option<ChannelId> {
    let n = rows.len() as isize;
    let step = if forward { 1 } else { -1 };
    // Without an open row, start just outside the list so the first step lands on an end.
    let start = current
        .and_then(|id| rows.iter().position(|(r, _)| *r == id))
        .map_or(if forward { -1 } else { n }, |i| i as isize);
    (1..=n)
        .map(|k| &rows[(start + k * step).rem_euclid(n) as usize])
        .find(|(id, wants)| *wants && Some(*id) != current)
        .map(|(id, _)| *id)
}

/// Does the "New messages" line go above `row`? Above the first message from someone
/// else after `new_after`, where you had read up to when you opened the channel.
pub fn starts_new(
    prev: Option<&MessageView>,
    row: &MessageView,
    new_after: Seq,
    me: UserId,
) -> bool {
    let is_new = |r: &MessageView| r.seq.is_some_and(|s| s > new_after);
    row.author.id != me && is_new(row) && !prev.is_some_and(is_new)
}

/// What a Mark unread left, by the channel's unread count after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkedUnread {
    /// Unread from the message on.
    From,
    /// Nothing: you wrote after it, which read what came before.
    Nothing,
}

impl MarkedUnread {
    pub(crate) fn of(unread: u32) -> Self {
        match unread {
            0 => MarkedUnread::Nothing,
            _ => MarkedUnread::From,
        }
    }

    /// Whether the open channel stays unread while you stay in it.
    pub(crate) fn keeps_unread(self) -> bool {
        self == MarkedUnread::From
    }

    pub(crate) fn toast(self) -> &'static str {
        match self {
            MarkedUnread::From => "Marked unread from here",
            MarkedUnread::Nothing => "Nothing to mark unread: you wrote after it",
        }
    }
}

/// Where to count again.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CountAgain {
    /// Every channel with something unread.
    Unread,
    /// Where something is for you: in every channel, or only in this one.
    ForYou(Option<ChannelId>),
}

impl Shell {
    /// Mark every channel of the workspace at `ix` read (here and on your other devices).
    pub(crate) fn mark_workspace_read(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(ws) = self.workspaces.get(ix) else {
            return;
        };
        let unread: Vec<ChannelId> = ws
            .channels
            .iter()
            .filter(|c| c.unread > 0)
            .map(|c| c.id)
            .collect();
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            for channel in unread {
                client.mark_read(channel).await?;
            }
            Ok::<_, yapp_client_core::ClientError>(())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                const WHAT: &str = "Not marked read";
                match result {
                    Ok(Ok(())) => return,
                    Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                    Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Mark the open channel unread from `row` on (right-click menus, slice 2): it
    /// stays unread while you stay, the "New messages" line moves to it, and a toast says
    /// so; your own later message still reads what came before it, which the toast says.
    pub(crate) fn mark_unread_from(&mut self, row: &MessageView, cx: &mut Context<Self>) {
        let (Some(channel), Some(from)) = (self.channel, row.seq) else {
            return;
        };
        // Held before the server answers, so watching the newest messages meanwhile
        // doesn't read it again.
        self.kept_unread = Some(channel);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.mark_unread(channel, from).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                const WHAT: &str = "Not marked unread";
                match result {
                    Ok(Ok(())) => {
                        this.refresh_unread(channel);
                        let marked = MarkedUnread::of(this.unread_of(channel));
                        if !marked.keeps_unread() {
                            this.release_kept_unread(channel);
                        } else if this.channel == Some(channel) {
                            this.keep_unread(channel);
                        }
                        this.show_toast(marked.toast(), None, cx);
                    }
                    Ok(Err(e)) => {
                        this.release_kept_unread(channel);
                        this.show_failure(Some(WHAT), &e, cx)
                    }
                    Err(e) => {
                        this.release_kept_unread(channel);
                        this.show_problem(format!("{WHAT}: {e}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where you've read `channel` up to moved, here or on another device. Marked unread
    /// while it's open here, it stays so as if you had marked it on this one.
    pub(crate) fn read_changed(
        &mut self,
        channel: ChannelId,
        marked_unread: bool,
        cx: &mut Context<Self>,
    ) {
        self.refresh_unread(channel);
        let unread = MarkedUnread::of(self.unread_of(channel));
        if !unread.keeps_unread() {
            self.release_kept_unread(channel);
        } else if marked_unread && self.channel == Some(channel) {
            self.keep_unread(channel);
        }
        self.notification_read(channel, cx);
    }

    /// The open `channel` stays unread while you stay in it, the "New messages" line
    /// above what is.
    fn keep_unread(&mut self, channel: ChannelId) {
        self.kept_unread = Some(channel);
        self.new_after = self.client.read_up_to(channel).ok();
    }

    /// `channel` is marked read again while you look at its newest messages, unless you
    /// have since marked another one unread.
    fn release_kept_unread(&mut self, channel: ChannelId) {
        if self.kept_unread == Some(channel) {
            self.kept_unread = None;
        }
    }

    pub(crate) fn unread_of(&self, channel: ChannelId) -> u32 {
        let in_workspaces = self.workspaces.iter().flat_map(|w| &w.channels);
        in_workspaces
            .filter(|c| c.id == channel)
            .map(|c| c.unread)
            .chain(
                self.directs
                    .iter()
                    .filter(|d| d.id == channel)
                    .map(|d| d.unread),
            )
            .next()
            .unwrap_or(0)
    }

    /// The channels were read from the cache, which counts the mentions of you but not the
    /// replies to you.
    pub(crate) fn count_replies(&mut self) {
        let channels = self.workspaces.iter_mut().flat_map(|w| &mut w.channels);
        for c in channels {
            c.mentions = c.mentions.max(self.activity.for_you_in(c.id));
        }
    }

    /// Re-read one channel's unread count, and how many of those are for you (they mention
    /// you, or reply to you), into the sidebar lists.
    pub(crate) fn refresh_unread(&mut self, channel: ChannelId) {
        let counts = (self.client.unread(channel))
            .and_then(|unread| Ok((unread, self.client.unread_mentions(channel)?)));
        let (unread, mentions) = match counts {
            Ok(counts) => counts,
            Err(e) => {
                log::warn!("reading unread count: {e}");
                return;
            }
        };
        let mentions = mentions.max(self.activity.for_you_in(channel));
        let in_workspaces = self
            .workspaces
            .iter_mut()
            .flat_map(|w| w.channels.iter_mut());
        for c in in_workspaces.filter(|c| c.id == channel) {
            (c.unread, c.mentions) = (unread, mentions);
        }
        if let Some(d) = self.directs.iter_mut().find(|d| d.id == channel) {
            d.unread = unread;
            match self.client.waiting(channel) {
                Ok(waiting) => d.waiting = waiting,
                Err(e) => log::warn!("reading what waits: {e}"),
            }
        }
    }

    /// What's for you may have changed in those channels: count it again.
    pub(crate) fn count_again(&mut self, which: CountAgain) {
        let channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let channels = channels.map(|c| (c.id, c.unread, c.mentions));
        let directs = self.directs.iter().map(|d| (d.id, d.unread, d.waiting));
        let any: Vec<ChannelId> = (channels.chain(directs))
            .filter(|(id, unread, for_you)| match which {
                CountAgain::Unread => *unread > 0 || *for_you > 0,
                CountAgain::ForYou(within) => *for_you > 0 && within.is_none_or(|c| c == *id),
            })
            .map(|(id, ..)| id)
            .collect();
        for channel in any {
            self.refresh_unread(channel);
        }
    }

    /// On opening a channel: remember where you had read up to, for the "New messages"
    /// line. No line when nothing was unread, so messages arriving while you watch
    /// don't get one.
    pub(crate) fn note_new_after(&mut self, channel: ChannelId) {
        self.catching_up = Default::default();
        self.new_after = None;
        if self.unread_of(channel) > 0 {
            self.new_after = self.client.read_up_to(channel).ok();
        }
    }

    /// Read what you're looking at in the active window: the open channel's messages on
    /// the screen (a forum's posts), and the open thread if any.
    pub(crate) fn mark_seen_if_watching(&mut self, cx: &mut Context<Self>) {
        // Under a page, a dialog or the image viewer nothing is on screen to read.
        if self.page_open() || self.window_covered() {
            return;
        }
        self.read_thread_if_watching(cx);
        let Some(channel) = self.channel.filter(|_| !self.channel_covered()) else {
            return;
        };
        if self.kept_unread == Some(channel) {
            // You marked it unread: it stays so until you leave it.
            return;
        }
        if !self.window_active || self.unread_of(channel) == 0 {
            return;
        }
        // They're read as they're drawn (`catching_up.rs`).
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_marked_unread_lets_the_channel_be_read_again() {
        use super::MarkedUnread;
        assert_eq!(MarkedUnread::of(2), MarkedUnread::From);
        assert!(MarkedUnread::of(2).keeps_unread());
        assert_eq!(MarkedUnread::of(0), MarkedUnread::Nothing);
        assert!(
            !MarkedUnread::of(0).keeps_unread(),
            "else it stays unmarked while you read on"
        );
    }

    use super::*;
    use yapp_client_core::cache::DeliveryState;
    use yapp_protocol::http::UserDto;

    fn row(author: UserId, seq: Option<i64>) -> MessageView {
        MessageView {
            components: Vec::new(),
            local_id: seq.unwrap_or(-1),
            id: None,
            seq: seq.map(|s| Seq::try_from(s).unwrap()),
            author: UserDto {
                id: author,
                username: "u".into(),
                display_name: "U".into(),
                avatar: None,
                bot: false,
            },
            body: "b".into(),
            created_at_ms: 0,
            state: DeliveryState::Sent,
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
            poll: None,
            event: None,
            play: None,
            silent: false,
            deleted: false,
            forwarded: None,
            link_cards: Vec::new(),
        }
    }

    /// #237 review: a deleted root holds its place, so it carries the "New messages"
    /// line when it's the first new one, and the message after it doesn't repeat it.
    #[test]
    fn a_deleted_root_carries_the_new_line() {
        let (me, them) = (UserId::new(), UserId::new());
        let after = Seq::try_from(1).unwrap();
        let gone = MessageView {
            deleted: true,
            ..row(them, Some(2))
        };
        assert!(starts_new(Some(&row(them, Some(1))), &gone, after, me));
        assert!(!starts_new(Some(&gone), &row(them, Some(3)), after, me));
    }

    #[test]
    fn mentions_of_you_take_over_the_badge() {
        assert_eq!(mention_badge(0).as_deref(), None);
        assert_eq!(mention_badge(2).as_deref(), Some("@2"));
        assert_eq!(mention_badge(120).as_deref(), Some("@99+"));
    }

    fn channel(unread: u32, mentions: u32, muted: bool) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: yapp_domain::WorkspaceId::new(),
            name: "c".into(),
            kind: yapp_domain::ChannelKind::Public,
            medium: yapp_domain::ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            contiguous_seq: Seq::ZERO,
            unread,
            mentions,
            topic: String::new(),
            muted,
            muted_until: None,
        }
    }

    #[test]
    fn a_workspace_shows_mentions_then_unread_and_ignores_muted_chatter() {
        assert_eq!(workspace_attention(&[]), Attention::None);
        assert_eq!(
            workspace_attention(&[channel(0, 0, false)]),
            Attention::None
        );
        assert_eq!(
            workspace_attention(&[channel(0, 0, false), channel(4, 0, false)]),
            Attention::Unread
        );
        assert_eq!(
            workspace_attention(&[channel(9, 0, true)]),
            Attention::None,
            "muted"
        );
        assert_eq!(
            workspace_attention(&[channel(3, 1, false), channel(9, 2, true)]),
            Attention::ForYou("3".into()),
            "mentions count everywhere"
        );
        assert_eq!(
            workspace_attention(&[channel(150, 120, false)]),
            Attention::ForYou("99+".into())
        );
    }

    #[test]
    fn the_next_unread_row_wraps_around_and_skips_the_open_one() {
        let ids: Vec<ChannelId> = (0..4).map(|_| ChannelId::new()).collect();
        let rows = |unread: [bool; 4]| -> Vec<(ChannelId, bool)> {
            ids.iter().copied().zip(unread).collect()
        };
        let r = rows([false, true, false, true]);
        assert_eq!(next_unread(&r, Some(ids[0]), true), Some(ids[1]));
        assert_eq!(next_unread(&r, Some(ids[1]), true), Some(ids[3]));
        assert_eq!(next_unread(&r, Some(ids[3]), true), Some(ids[1]), "wraps");
        assert_eq!(
            next_unread(&r, Some(ids[0]), false),
            Some(ids[3]),
            "backwards"
        );
        assert_eq!(next_unread(&r, None, true), Some(ids[1]), "from the top");
        let only_open = rows([false, true, false, false]);
        assert_eq!(next_unread(&only_open, Some(ids[1]), true), None);
        assert_eq!(next_unread(&rows([false; 4]), Some(ids[0]), true), None);
    }

    #[test]
    fn muted_rows_show_only_mentions() {
        assert_eq!(row_badge(3, 0, false), Some(RowBadge::Unread("3".into())));
        assert_eq!(
            row_badge(3, 1, false),
            Some(RowBadge::Mentions("@1".into()))
        );
        assert_eq!(row_badge(3, 0, true), None, "muted");
        assert_eq!(
            row_badge(3, 2, true),
            Some(RowBadge::Mentions("@2".into())),
            "still"
        );
        assert_eq!(row_badge(0, 0, false), None);
    }

    #[test]
    fn badges_show_counts_up_to_99() {
        assert_eq!(badge(0), None);
        assert_eq!(badge(7).as_deref(), Some("7"));
        assert_eq!(badge(99).as_deref(), Some("99"));
        assert_eq!(badge(100).as_deref(), Some("99+"));
    }

    #[test]
    fn the_line_goes_above_the_first_new_message_from_others() {
        let (me, other) = (UserId::new(), UserId::new());
        let read = Seq::try_from(10).unwrap();
        let (r10, r11, r12) = (
            row(other, Some(10)),
            row(other, Some(11)),
            row(other, Some(12)),
        );
        assert!(!starts_new(None, &r10, read, me), "already read");
        assert!(starts_new(Some(&r10), &r11, read, me));
        assert!(!starts_new(Some(&r11), &r12, read, me), "only once");
        assert!(starts_new(None, &r11, read, me), "first row of the list");
        assert!(
            !starts_new(Some(&r10), &row(me, Some(11)), read, me),
            "not your own"
        );
        assert!(
            !starts_new(Some(&r10), &row(me, None), read, me),
            "not unsent ones"
        );
    }
}
