//! Following threads in the desktop app (ADR-0015, threads slice 6b): Follow and
//! Unfollow in the thread's header, a dot on a followed thread's summary line while it
//! has unread replies, the Threads list (a `message_panel.rs` kind) with its count, and
//! reading a thread by having it open. Unfollowed threads never badge or sound. All of
//! it only on a server that keeps follows (`threads.follow.v1`).

use std::collections::HashMap;

use gpui::{AnyElement, Context, IntoElement as _, StatefulInteractiveElement as _, Window};
use jiff::tz::TimeZone;
use yapp_client_core::ClientHandle;
use yapp_client_core::cache::{FollowedThread, MessageView};
use yapp_domain::{ChannelId, MessageId};

use crate::icons::Icon;
use crate::message_list::moment_label;
use crate::message_panel::{PanelKind, PanelRow};
use crate::replies::preview;
use crate::search::{ChannelEntry, Target};
use crate::shell::{ModalKind, Shell};
use crate::ui::icon_button::icon_button;
use crate::unread::CountAgain;

pub const THREADS: PanelKind = PanelKind {
    title: "Threads",
    empty: "You follow no threads yet",
    hint: "Reply to a message in a thread, or Follow one from its header.",
    once_connected: Some("The threads you follow show here once you are."),
    from_a_message: true,
    removable: true,
    remove_label: "Unfollow",
    still_there: |client, row| row.message.is_some_and(|m| client.follows_thread(m)),
};

/// The followed threads' unread replies, as last read from the cache.
#[derive(Default)]
pub(crate) struct ThreadUnread {
    by_root: HashMap<MessageId, FollowedThread>,
}

impl ThreadUnread {
    /// As the cache holds them.
    pub fn held(client: &ClientHandle) -> Self {
        let mut held = Self::default();
        match client.followed_threads() {
            Ok(list) => {
                held.set(&list);
            }
            Err(e) => log::warn!("reading followed threads: {e}"),
        }
        held
    }

    /// Take the followed threads as listed now. Returns those whose unread rose (a new
    /// reply, or a thread just followed with replies waiting), with what they had. One that's
    /// back, as the server refused Unfollow, is no news.
    pub fn set(&mut self, followed: &[FollowedThread]) -> Vec<(ChannelId, MessageId, u32)> {
        let had = |t: &FollowedThread| self.by_root.get(&t.root_id).map_or(0, |b| b.unread);
        let rose = (followed.iter())
            .filter(|t| !t.leaving && t.unread > had(t))
            .map(|t| (t.channel_id, t.root_id, had(t)))
            .collect();
        self.by_root = (followed.iter()).map(|t| (t.root_id, t.clone())).collect();
        rose
    }

    fn shown(&self, root: MessageId) -> Option<&FollowedThread> {
        self.by_root.get(&root).filter(|t| !t.leaving)
    }

    /// Whether the thread under `root` is followed.
    pub fn follows(&self, root: MessageId) -> bool {
        self.shown(root).is_some()
    }

    /// Unread replies in the thread under `root`: 0 unless followed.
    pub fn of(&self, root: MessageId) -> u32 {
        self.shown(root).map_or(0, |t| t.unread)
    }

    /// How many followed threads have unread replies: the Threads list's count.
    pub fn threads_with_unread(&self) -> usize {
        let unread = |t: &&FollowedThread| !t.leaving && t.unread > 0;
        self.by_root.values().filter(unread).count()
    }
}

/// The Threads list's row for `thread`, whose root is `root` (`None`: not held here),
/// `place` being its channel as the sidebar names it. It opens the thread.
pub fn thread_row(
    thread: &FollowedThread,
    root: Option<&MessageView>,
    place: Option<&ChannelEntry>,
    tz: &TimeZone,
) -> PanelRow {
    let who = root.map_or("A thread", |r| r.author.display_name.as_str());
    let title = match place {
        Some(p) => format!("{who} in {}", p.label),
        None => who.to_owned(),
    };
    let when = match (thread.unread, root.and_then(|r| r.thread.as_ref())) {
        (1, _) => "1 new reply".to_owned(),
        (n, _) if n > 1 => format!("{n} new replies"),
        (_, Some(summary)) => moment_label(summary.last_reply_at_ms, tz),
        (_, None) => String::new(),
    };
    PanelRow {
        channel: thread.channel_id,
        // Opened at its top: the root isn't one of the replies to show.
        target: Target::InThread {
            root: thread.root_id,
            reply: crate::search::Reply::Server(thread.root_id),
        },
        message: Some(thread.root_id),
        title,
        text: root.map_or_else(String::new, |r| {
            preview(&r.body, &r.attachments, r.gif.is_some())
        }),
        when,
    }
}

impl Shell {
    /// Whether follows are offered: the server keeps them, and this isn't the fixture.
    pub(crate) fn offers_follows(&self) -> bool {
        !self.fixture && self.client.server_has_thread_follows()
    }

    /// Re-read the followed threads and their unread replies: a thread's replies or
    /// your follows changed. Sounds for a followed thread with a new reply for you,
    /// whichever came first, the reply or the follow (a mention's). `within` is the only
    /// channel it can be about, if that's known.
    pub(crate) fn follows_changed(&mut self, within: Option<ChannelId>, cx: &mut Context<Self>) {
        let rose = match self.client.followed_threads() {
            Ok(list) => self.followed.set(&list),
            Err(e) => {
                log::warn!("reading followed threads: {e}");
                Vec::new()
            }
        };
        // A reply that's in the channel too may have been read in its thread.
        self.count_again(CountAgain::ForYou(within));
        self.read_thread_if_watching(cx);
        for (channel, root, before) in rose {
            self.thread_sound(channel, root, before);
        }
    }

    /// Whether a thread is open where you see it: it has room beside or in place of the chat,
    /// unless a page, a dialog or a picture alone covers it.
    pub(crate) fn thread_in_sight(&self) -> bool {
        let covered = self.page_open() || self.window_covered() || self.chat_unseen();
        self.thread.is_some() && !covered
    }

    /// Read the open thread up to its newest reply while you're looking at it: the
    /// window in front, nothing over it and its replies scrolled to the bottom.
    pub(crate) fn read_thread_if_watching(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.thread.as_ref() else {
            return;
        };
        if !self.thread_in_sight()
            || !self.window_active
            || self.fixture
            || !panel.list.state.is_following_tail()
        {
            return;
        }
        let (client, channel, root) = (self.client.clone(), panel.channel, panel.root);
        let job = self
            .rt
            .spawn(async move { client.read_thread(channel, root).await });
        cx.background_executor()
            .spawn(async move {
                match job.await {
                    Ok(Err(e)) => log::warn!("reading a thread: {e}"),
                    Err(e) => log::warn!("reading a thread: {e}"),
                    Ok(Ok(())) => {}
                }
            })
            .detach();
    }

    /// Follow the open thread, or unfollow it.
    fn toggle_following(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.thread.as_ref() else {
            return;
        };
        let (channel, root) = (panel.channel, panel.root);
        let on = !self.followed.follows(root);
        self.set_following(channel, root, on, cx);
    }

    pub(crate) fn set_following(
        &mut self,
        channel: ChannelId,
        root: MessageId,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let job = (self.rt).spawn(self.client.set_thread_following(channel, root, on));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let what = if on {
                    "Couldn't follow the thread"
                } else {
                    "Couldn't unfollow the thread"
                };
                match result {
                    Ok(Ok(())) => this.follows_changed(None, cx),
                    Ok(Err(e)) => this.show_failure(Some(what), &e, cx),
                    Err(e) => this.show_problem(format!("{what}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Follow or Unfollow, in the open thread's header.
    pub(crate) fn render_follow_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.thread.as_ref().filter(|_| self.offers_follows())?;
        let following = self.followed.follows(panel.root);
        let (glyph, label) = if following {
            (Icon::BellOff, "Unfollow the thread")
        } else {
            (Icon::Bell, "Follow the thread")
        };
        Some(
            icon_button("thread-follow", glyph, label, &self.theme)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_following(cx)))
                .into_any_element(),
        )
    }

    /// The threads you follow, the one replied to last first, each opening its thread.
    pub(crate) fn open_threads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Threads) {
            return self.close_modal(window, cx);
        }
        let (client, entries, tz) = (self.client.clone(), self.entries_across(), self.tz.clone());
        let job = self.rt.spawn_blocking(move || {
            client.followed_threads().map(|list| {
                (list.iter().filter(|t| !t.leaving))
                    .map(|t| {
                        let root = client.message(t.root_id).ok().flatten();
                        let place = entries.iter().find(|e| e.id == t.channel_id);
                        thread_row(t, root.as_ref(), place, &tz)
                    })
                    .collect()
            })
        });
        let load = async move {
            match job.await {
                Ok(Ok(rows)) => Ok(rows),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            }
        };
        let unfollow = |this: &mut Shell, channel, root, cx: &mut Context<Shell>| {
            this.set_following(channel, root, false, cx)
        };
        self.open_message_panel(ModalKind::Threads, THREADS, load, unfollow, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use yapp_client_core::cache::{DeliveryState, ThreadSummary};
    use yapp_protocol::http::UserDto;

    use super::*;

    fn followed(unread: u32) -> FollowedThread {
        FollowedThread {
            channel_id: ChannelId::new(),
            root_id: MessageId::new(),
            unread,
            leaving: false,
        }
    }

    fn root(last_reply_at_ms: i64) -> MessageView {
        MessageView {
            local_id: 1,
            id: Some(MessageId::new()),
            seq: None,
            author: UserDto {
                id: yapp_domain::UserId::new(),
                username: "alice".into(),
                display_name: "Alice".into(),
                avatar: None,
                bot: false,
            },
            body: "lunch?".into(),
            created_at_ms: 0,
            state: DeliveryState::Sent,
            held_until_ms: None,
            edited: false,
            attachments: Vec::new(),
            reactions: Vec::new(),
            reactions_wait: Vec::new(),
            reply_to: None,
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: Some(ThreadSummary {
                reply_count: 2,
                last_reply_at_ms,
                repliers: Vec::new(),
            }),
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

    /// The plan's `an_unfollowed_thread_never_badges_or_sounds`, the badge half (the
    /// sound half is in `sounds/cues.rs`): only followed threads count.
    #[test]
    fn an_unfollowed_thread_never_badges() {
        let (read, unread) = (followed(0), followed(3));
        let mut held = ThreadUnread::default();
        held.set(&[read.clone(), unread.clone()]);
        assert_eq!(held.of(unread.root_id), 3);
        assert_eq!(held.threads_with_unread(), 1, "the list's count");
        let other = MessageId::new();
        assert!(!held.follows(other));
        assert_eq!(held.of(other), 0, "not followed: never unread");
        held.set(&[read]);
        assert_eq!(held.of(unread.root_id), 0, "unfollowed since");
        assert_eq!(held.threads_with_unread(), 0);
    }

    /// Review of #230: a reply that arrives before you follow its thread (a mention's
    /// follow comes after it) is still news once the follow lands: its unread rose.
    #[test]
    fn the_threads_whose_unread_rose_are_news() {
        let (quiet, busy) = (followed(1), followed(2));
        let mut held = ThreadUnread::default();
        assert_eq!(
            held.set(std::slice::from_ref(&quiet)),
            [(quiet.channel_id, quiet.root_id, 0)]
        );
        let more = FollowedThread {
            unread: 3,
            ..busy.clone()
        };
        let rose = held.set(&[quiet.clone(), more]);
        assert_eq!(
            rose,
            [(busy.channel_id, busy.root_id, 0)],
            "newly followed, unread"
        );
        assert_eq!(
            held.set(std::slice::from_ref(&quiet)),
            [],
            "fewer is no news"
        );
        let read = FollowedThread { unread: 0, ..quiet };
        assert_eq!(held.set(&[read]), []);
    }

    #[test]
    fn one_you_couldnt_unfollow_is_back_without_a_sound() {
        let busy = followed(2);
        let mut held = ThreadUnread::default();
        held.set(std::slice::from_ref(&busy));
        let leaving = FollowedThread {
            leaving: true,
            ..busy.clone()
        };
        assert_eq!(held.set(&[leaving]), []);
        assert!(!held.follows(busy.root_id));
        assert_eq!((held.of(busy.root_id), held.threads_with_unread()), (0, 0));
        assert_eq!(held.set(std::slice::from_ref(&busy)), [], "no news");
        assert_eq!(held.of(busy.root_id), 2);
    }

    #[test]
    fn a_threads_row_names_its_starter_place_and_new_replies_and_opens_it() {
        let place = ChannelEntry {
            id: ChannelId::new(),
            label: "# general".into(),
            context: String::new(),
            kind: crate::search::EntryKind::Conversation(Vec::new()),
        };
        let t = followed(2);
        let row = thread_row(&t, Some(&root(0)), Some(&place), &TimeZone::UTC);
        assert_eq!(row.title, "Alice in # general");
        assert_eq!(row.text, "lunch?");
        assert_eq!(row.when, "2 new replies");
        assert_eq!(
            row.target,
            Target::InThread {
                root: t.root_id,
                reply: crate::search::Reply::Server(t.root_id)
            }
        );
        assert_eq!(row.message, Some(t.root_id), "what Unfollow takes");
        let read = thread_row(&followed(0), Some(&root(0)), None, &TimeZone::UTC);
        assert_eq!(
            read.when,
            moment_label(0, &TimeZone::UTC),
            "when it was last replied to"
        );
        let unknown = thread_row(&followed(1), None, None, &TimeZone::UTC);
        assert_eq!(
            (unknown.title.as_str(), unknown.when.as_str()),
            ("A thread", "1 new reply")
        );
    }
}
