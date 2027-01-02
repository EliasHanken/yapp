//! What comes to the open channel, said by a screen reader: a message as its row names it, a
//! reply in the open thread too, and a post of a forum by its title and author.
//!
//! The first is said politely as it comes. What comes in the next moment waits, and is then
//! said in one go: how many they are and the newest. While it goes on, each wait is longer
//! than the last. So nobody hears a hundred in a row, and each is said once, or never: what
//! isn't said as it comes is no news later.
//!
//! What's quiet is up to the rules of notifications (`notifications/rules.rs`): Do not
//! disturb, a muted channel, people you blocked, what was sent silently, call records. A
//! choice of its own is when they're said at all: not in a call, until you say otherwise.
//! And only what is on the screen: nothing while the window is behind another or something
//! covers the messages, only how many while you read further up, and not what a connection
//! catches up on.
//!
//! The channel and its open thread take turns with one line. A reply that was sent to the
//! channel too is the thread's to say, while that is on the screen.
//!
//! Without a screen reader nothing here asks the store or draws.

#[cfg(test)]
mod shell_tests;

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::accesskit::Live;
use gpui::{Context, IntoElement, SharedString, Task, Window};
use yapp_client_core::ConnectionState;
use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_domain::{ChannelId, MessageId, Seq};

use crate::composer::ComposeTarget;
use crate::message_list::MessageList;
use crate::notifications::hooks::arrival;
use crate::notifications::rules;
use crate::shell::Shell;
use crate::ui::say;
use crate::unread::badge;

/// How long what was said stays for the system to read, and how long what comes after news
/// waits at first.
pub(crate) const PAUSE: Duration = Duration::from_secs(3);
/// The longest it waits, while messages keep coming.
const LONGEST: Duration = Duration::from_secs(24);
/// The most looked at in one go: the count says no more than "99+".
const LOOK_BACK: usize = 100;
/// The lists there is news in.
const PANES: [ComposeTarget; 2] = [ComposeTarget::Channel, ComposeTarget::Thread];

/// How far what was said got in a list.
#[derive(Default)]
pub(crate) struct Told {
    /// The newest from the server that was there or was looked at; `None` while nothing of it
    /// is on this device.
    up_to: Option<Seq>,
    /// Your newest that wasn't sent, as of the last look.
    unsent: Option<i64>,
}

impl Told {
    /// What `list` has from the server is no news.
    pub(crate) fn all_of(&mut self, list: &MessageList) {
        self.up_to = self.up_to.max(newest_seq(list));
    }
}

/// What is said.
#[derive(Default)]
pub(crate) struct News {
    /// A screen reader is on, as of the last draw.
    heard: bool,
    /// Per channel, what the server had when this connection came online: up to there it's
    /// catching up, not news. `None` while offline.
    caught_up: Option<BTreeMap<ChannelId, Seq>>,
    channel: Option<ChannelId>,
    /// In the open channel. The open thread has its own.
    told: Told,
    /// How many times something was said.
    times: usize,
    line: Option<(SharedString, Live)>,
    /// Takes the line away again. No news is said over it.
    fades: Option<Task<()>>,
    flow: Option<Flow>,
}

/// News was said a moment ago, and more may be coming.
struct Flow {
    /// How long what comes after it waits.
    wait: Duration,
    /// It's still waiting. After that, news is said as it comes, and waits longer yet.
    holds: bool,
    _over: Task<()>,
}

impl News {
    /// The connection is `state`; `caught_up` is what it catches up on, if it's online.
    pub(crate) fn connection(
        &mut self,
        state: &ConnectionState,
        caught_up: impl FnOnce() -> BTreeMap<ChannelId, Seq>,
    ) {
        self.caught_up = (*state == ConnectionState::Online).then(caught_up);
    }

    /// Whether the message with this number in `channel` is new since this connection came
    /// online. One without a number is yours and on its way, or in a thread.
    pub(crate) fn is_news(&self, channel: ChannelId, number: Option<Seq>) -> bool {
        number.is_none()
            || (self.caught_up.as_ref()).is_some_and(|had| number > had.get(&channel).copied())
    }

    /// The line, for a screen reader alone.
    pub(crate) fn render(&self) -> Option<impl IntoElement + use<>> {
        let (words, live) = self.line.clone()?;
        Some(say::line(self.times, words, live))
    }
}

impl Shell {
    /// `channel` was opened: what's in it already is no news.
    pub(crate) fn news_starts_here(&mut self, channel: ChannelId) {
        if self.news.channel == Some(channel) {
            return;
        }
        self.news.channel = Some(channel);
        self.nothing_is_news();
    }

    /// Before each draw: whether a screen reader is on. What came while none was is no news.
    pub(crate) fn settle_news(&mut self, window: &Window) {
        let heard = window.is_a11y_active();
        if std::mem::replace(&mut self.news.heard, heard) != heard {
            self.nothing_is_news();
        }
    }

    /// What's in the open channel now is no news, and what was said is over: it belongs to
    /// the channel you left.
    fn nothing_is_news(&mut self) {
        self.news.line = None;
        self.news.fades = None;
        self.news.flow = None;
        for pane in PANES {
            self.news_starts_in(pane);
        }
    }

    /// What `pane` shows now is no news.
    pub(crate) fn news_starts_in(&mut self, pane: ComposeTarget) {
        if !self.news.heard {
            return;
        }
        let now = Told {
            up_to: self.list_of(pane).and_then(|list| newest_seq(list)),
            unsent: self.newest_unsent(pane).map(|unsent| unsent.row),
        };
        if let Some(told) = self.told_in(pane) {
            *told = now;
        }
    }

    fn told_in(&mut self, pane: ComposeTarget) -> Option<&mut Told> {
        match pane {
            ComposeTarget::Channel => Some(&mut self.news.told),
            ComposeTarget::Thread => self.thread.as_mut().map(|thread| &mut thread.told),
        }
    }

    /// Something in the open channel or its thread changed: say what's new there, unless
    /// something was said just now.
    pub(crate) fn say_whats_new(&mut self, cx: &mut Context<Self>) {
        if !self.news.heard {
            return;
        }
        if let Some(why) = self.why_unsent() {
            return self.say(format!("Not sent: {why}"), Live::Assertive, cx);
        }
        let (said, quiet): (Vec<_>, Vec<_>) =
            (PANES.into_iter()).partition(|pane| !self.is_quiet_in(*pane));
        for pane in quiet {
            let newest = self.list_of(pane).and_then(|list| newest_seq(list));
            if let Some(told) = self.told_in(pane) {
                told.up_to = told.up_to.max(newest);
            }
        }
        let waits = self.news.flow.as_ref().is_some_and(|flow| flow.holds);
        if waits || self.news.line.is_some() {
            return;
        }
        let words: Vec<_> = (said.into_iter())
            .filter_map(|pane| self.news_in_words(pane, cx))
            .collect();
        if !words.is_empty() {
            self.say(words.join("\n"), Live::Polite, cx);
            self.wait_for_more(cx);
        }
    }

    /// Whether nothing that comes to `pane` now is said.
    fn is_quiet_in(&self, pane: ComposeTarget) -> bool {
        let in_call = self.client.my_voice_channel().is_some();
        !rules::says_news(&self.notice_situation(), in_call)
            || self.news.caught_up.is_none()
            || match (pane, &self.thread) {
                (ComposeTarget::Channel, _) => self.channel_covered(),
                (ComposeTarget::Thread, Some(thread)) => {
                    !self.thread_in_sight() || thread.list.moves.catches_up()
                }
                (ComposeTarget::Thread, None) => true,
            }
    }

    /// News was said: what comes next waits, twice as long each time while it goes on. It's
    /// over once nothing came for that long again.
    fn wait_for_more(&mut self, cx: &mut Context<Self>) {
        let before = self.news.flow.as_ref();
        let wait = before.map_or(PAUSE, |flow| (flow.wait * 2).min(LONGEST));
        let over = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            // Saying more puts another flow in this one's place, and ends this here.
            let _ = this.update(cx, |this, cx| {
                if let Some(flow) = &mut this.news.flow {
                    flow.holds = false;
                }
                this.say_whats_new(cx);
            });
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, _| this.news.flow = None);
        });
        self.news.flow = Some(Flow {
            wait,
            holds: true,
            _over: over,
        });
    }

    /// Have a screen reader say `words`, which are on the screen in another shape.
    pub(crate) fn say(
        &mut self,
        words: impl Into<SharedString>,
        live: Live,
        cx: &mut Context<Self>,
    ) {
        if !self.news.heard {
            return;
        }
        self.news.times += 1;
        self.news.line = Some((words.into(), live));
        self.news.fades = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.news.line = None;
                this.say_whats_new(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Take `words` away before they fade, if they're what was said last: they aren't so any more.
    pub(crate) fn unsay(&mut self, words: &str, cx: &mut Context<Self>) {
        if (self.news.line.as_ref()).is_some_and(|(line, _)| line.as_ref() == words) {
            self.news.line = None;
            cx.notify();
        }
    }

    /// What came to `pane` since the last look, in words.
    fn news_in_words(&mut self, pane: ComposeTarget, cx: &mut Context<Self>) -> Option<String> {
        let channel = self.channel?;
        let thread = self.thread.as_ref().map(|thread| thread.root);
        let in_thread = pane == ComposeTarget::Thread;
        let told = self.told_in(pane)?.up_to;
        let up_to = match told {
            Some(up_to) => up_to,
            None if in_thread || self.has_nothing_yet(channel) => Seq::ZERO,
            // Its history is only just coming.
            None => {
                self.news.told.up_to = self.list.as_ref().and_then(newest_seq);
                return None;
            }
        };
        let came = match in_thread {
            true => (self.client).others_replies_after(thread?, up_to, LOOK_BACK),
            false => (self.client).others_messages_after(channel, up_to, LOOK_BACK),
        };
        let mut news = match came {
            Ok(came) => came,
            Err(e) => {
                log::warn!("reading what's new to say it: {e}");
                return None;
            }
        };
        let newest = (news.first()).and_then(|m| if in_thread { m.thread_seq } else { m.seq });
        let told = self.told_in(pane)?;
        told.up_to = newest.or(told.up_to);
        let place = self.notice_place(channel)?;
        let (me, username) = (self.client.user_id(), self.client.username());
        // What the thread says isn't the channel's to say.
        let elsewhere = thread.filter(|_| !in_thread && !self.is_quiet_in(ComposeTarget::Thread));
        news.retain(|m| {
            let arrival = arrival(m, username, self.is_collapsed(m));
            self.news.is_news(channel, m.seq)
                && rules::is_said(&place, &arrival, me)
                && (elsewhere.is_none() || m.thread_root != elsewhere)
        });
        let forum = self.forum.as_ref().filter(|_| !in_thread);
        let (one, more) = match forum {
            Some(_) => ("post", "posts"),
            None if in_thread => ("reply", "replies"),
            None => ("message", "messages"),
        };
        let (in_view, side) = match forum {
            // The newest is at the top of a forum.
            Some(forum) => (forum.is_at_top(), "above"),
            None => (self.list_of(pane)?.state.is_following_tail(), "below"),
        };
        let newest = news.first()?;
        let many = match news.len() {
            1 => format!("1 new {one}"),
            n => format!("{} new {more}", badge(n as u32).unwrap_or_default()),
        };
        if !in_view {
            return Some(format!("{many} {side}"));
        }
        let row = match self.post_said(newest) {
            Some(post) if !in_thread => post,
            _ => self.row_says(newest, cx),
        };
        Some(match news.len() {
            1 if one == "message" => row,
            1 => format!("New {one}: {row}"),
            _ => format!("{many}. The newest: {row}"),
        })
    }

    /// Whether the open `channel` is known to have been empty, as the server was asked.
    fn has_nothing_yet(&self, channel: ChannelId) -> bool {
        match &self.forum {
            Some(forum) => !forum.is_loading(),
            None => self.history_complete.contains(&channel),
        }
    }

    /// A post of the open forum, by its title and author.
    fn post_said(&self, post: &MessageView) -> Option<String> {
        let mut posts = self.forum.as_ref()?.posts.iter();
        let listed = posts.find(|p| p.root.local_id == post.local_id)?;
        let title = listed.title.as_deref()?;
        Some(format!("{title}, by {}", post.author.display_name))
    }

    /// Why a message or a reply of yours here wasn't sent, if that's new since the last look.
    fn why_unsent(&mut self) -> Option<String> {
        let open = self.thread.as_ref().map(|thread| thread.root);
        let mut said = None;
        for pane in PANES {
            let newest = self.newest_unsent(pane);
            let Some(told) = self.told_in(pane) else {
                continue;
            };
            let before = std::mem::replace(&mut told.unsent, newest.as_ref().map(|u| u.row));
            let new = newest.filter(|u| before.is_none_or(|before| u.row > before));
            // One that was to go to the channel too is in both lists.
            let twice = |u: &Unsent| {
                pane == ComposeTarget::Channel && u.thread.is_some() && u.thread == open
            };
            said = new.filter(|u| !twice(u)).map(|u| u.why).or(said);
        }
        said
    }

    /// Your newest in `pane` that wasn't sent. Those are the last in the list.
    fn newest_unsent(&mut self, pane: ComposeTarget) -> Option<Unsent> {
        let list = self.list_of(pane)?;
        (0..list.len())
            .rev()
            .map_while(|ix| list.row(ix).filter(|row| row.id.is_none()))
            .find_map(|row| match row.state {
                DeliveryState::Failed { reason } => Some(Unsent {
                    row: row.local_id,
                    thread: row.thread_root,
                    why: reason,
                }),
                _ => None,
            })
    }
}

/// Something of yours that wasn't sent.
struct Unsent {
    row: i64,
    /// The thread it's a reply in.
    thread: Option<MessageId>,
    why: String,
}

/// The newest `list` has from the server.
fn newest_seq(list: &MessageList) -> Option<Seq> {
    (0..list.len()).rev().find_map(|ix| list.view.seq_at(ix))
}
