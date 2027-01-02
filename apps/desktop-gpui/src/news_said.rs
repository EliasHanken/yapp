//! A message that comes to the open channel, said by a screen reader as its row names it.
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
//! catches up on. Posts of a forum and replies in a thread aren't said yet.
//!
//! Without a screen reader nothing here asks the store or draws.

#[cfg(test)]
mod shell_tests;

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::accesskit::Live;
use gpui::{Context, IntoElement, SharedString, Task, Window};
use yapp_client_core::ConnectionState;
use yapp_client_core::cache::DeliveryState;
use yapp_domain::{ChannelId, Seq};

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

/// What is said, and how far it got in the open channel.
#[derive(Default)]
pub(crate) struct News {
    /// A screen reader is on, as of the last draw.
    heard: bool,
    /// Per channel, what the server had when this connection came online: up to there it's
    /// catching up, not news. `None` while offline.
    caught_up: Option<BTreeMap<ChannelId, Seq>>,
    channel: Option<ChannelId>,
    /// The newest message that was there or was looked at; `None` while nothing of the
    /// channel is on this device.
    up_to: Option<Seq>,
    /// Your newest message that wasn't sent, as of the last look.
    unsent: Option<i64>,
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
        if self.news.heard {
            self.news.up_to = self.newest_seq();
            self.news.unsent = self.newest_unsent().map(|(id, _)| id);
        }
    }

    /// Something in the open channel changed: say what's new in it, unless something was
    /// said just now.
    pub(crate) fn say_whats_new(&mut self, cx: &mut Context<Self>) {
        if !self.news.heard {
            return;
        }
        let unsent = self.newest_unsent();
        let before = std::mem::replace(&mut self.news.unsent, unsent.as_ref().map(|(id, _)| *id));
        if let Some((_, why)) = unsent.filter(|(id, _)| before.is_none_or(|before| *id > before)) {
            return self.say(format!("Not sent: {why}"), Live::Assertive, cx);
        }
        if self.is_quiet_here() {
            self.news.up_to = self.news.up_to.max(self.newest_seq());
            return;
        }
        let waits = self.news.flow.as_ref().is_some_and(|flow| flow.holds);
        if waits || self.news.line.is_some() {
            return;
        }
        if let Some(words) = self.news_in_words(cx) {
            self.say(words, Live::Polite, cx);
            self.wait_for_more(cx);
        }
    }

    /// Whether nothing that comes to the open channel now is said.
    fn is_quiet_here(&self) -> bool {
        let in_call = self.client.my_voice_channel().is_some();
        !rules::says_news(&self.notice_situation(), in_call)
            || self.news.caught_up.is_none()
            || self.channel_covered()
            || self.forum.is_some()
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

    /// What came to the open channel since the last look, in words.
    fn news_in_words(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let channel = self.channel?;
        let up_to = match self.news.up_to {
            Some(up_to) => up_to,
            None if self.history_complete.contains(&channel) => Seq::ZERO,
            // Its history is only just coming.
            None => {
                self.news.up_to = self.newest_seq();
                return None;
            }
        };
        let came = match (self.client).others_messages_after(channel, up_to, LOOK_BACK) {
            Ok(came) => came,
            Err(e) => {
                log::warn!("reading new messages to say them: {e}");
                return None;
            }
        };
        self.news.up_to = came.first().and_then(|m| m.seq).or(self.news.up_to);
        let place = self.notice_place(channel)?;
        let (me, username) = (self.client.user_id(), self.client.username());
        let mut news = came;
        news.retain(|m| {
            let arrival = arrival(m, username, self.is_collapsed(m));
            self.news.is_news(channel, m.seq) && rules::is_said(&place, &arrival, me)
        });
        let newest = news.first()?;
        let many = badge(news.len() as u32).unwrap_or_default();
        if !self.list.as_ref()?.state.is_following_tail() {
            return Some(match news.len() {
                1 => "1 new message below".to_owned(),
                _ => format!("{many} new messages below"),
            });
        }
        let row = self.row_says(newest, cx);
        Some(match news.len() {
            1 => row,
            _ => format!("{many} new messages. The newest: {row}"),
        })
    }

    /// The newest message the open channel's list has from the server.
    fn newest_seq(&self) -> Option<Seq> {
        let list = self.list.as_ref()?;
        (0..list.len()).rev().find_map(|ix| list.view.seq_at(ix))
    }

    /// Your newest message here that wasn't sent, and why. Those are the last in the list.
    fn newest_unsent(&mut self) -> Option<(i64, String)> {
        let list = self.list.as_mut()?;
        (0..list.len())
            .rev()
            .map_while(|ix| list.row(ix).filter(|row| row.seq.is_none()))
            .find_map(|row| match row.state {
                DeliveryState::Failed { reason } => Some((row.local_id, reason)),
                _ => None,
            })
    }
}
