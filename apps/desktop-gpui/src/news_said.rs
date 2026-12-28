//! A message that comes to the open channel, said by a screen reader as its row names it.
//!
//! The first is said politely as it comes. What comes in the next moment waits, and is then
//! said in one go: a few by their rows' names, more as how many they are and the newest. So
//! nobody hears a hundred in a row, and each is said once, or never: what isn't said as it
//! comes is no news later.
//!
//! Only others' messages, and only what is on the screen: nothing while the window is
//! behind another or something covers the messages, and only how many while you read
//! further up. Nothing from someone you blocked, no call records (the call rang), and not
//! what a connection catches up on. Posts of a forum and replies in a thread aren't said yet.

#[cfg(test)]
mod shell_tests;

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::accesskit::Live;
use gpui::{Context, IntoElement, SharedString, Task};
use yapp_client_core::ConnectionState;
use yapp_client_core::cache::DeliveryState;
use yapp_domain::{ChannelId, Seq};

use crate::shell::Shell;
use crate::ui::say;
use crate::unread::badge;

/// How long what was said stays for the system to read, and what comes meanwhile waits.
pub(crate) const PAUSE: Duration = Duration::from_secs(3);
/// The most that are said by name in one go.
const BY_NAME: usize = 3;
/// The most looked at in one go: the count says no more than "99+".
const LOOK_BACK: usize = 100;

/// What is said, and how far it got in the open channel.
#[derive(Default)]
pub(crate) struct News {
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
    /// Until it's over nothing more is said.
    pause: Option<Task<()>>,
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
        self.news.up_to = self.newest_seq();
        self.news.unsent = self.newest_unsent().map(|(id, _)| id);
        // What was said belongs to the channel you left.
        self.news.line = None;
        self.news.pause = None;
    }

    /// Something in the open channel changed: say what's new in it, unless something was
    /// said just now.
    pub(crate) fn say_whats_new(&mut self, cx: &mut Context<Self>) {
        let unsent = self.newest_unsent();
        let before = std::mem::replace(&mut self.news.unsent, unsent.as_ref().map(|(id, _)| *id));
        if let Some((_, why)) = unsent.filter(|(id, _)| before.is_none_or(|before| *id > before)) {
            return self.say(format!("Not sent: {why}"), Live::Assertive, cx);
        }
        if self.news.pause.is_some() {
            return;
        }
        if let Some(words) = self.news_in_words(cx) {
            self.say(words, Live::Polite, cx);
        }
    }

    /// Have a screen reader say `words`, which are on the screen in another shape.
    pub(crate) fn say(
        &mut self,
        words: impl Into<SharedString>,
        live: Live,
        cx: &mut Context<Self>,
    ) {
        self.news.times += 1;
        self.news.line = Some((words.into(), live));
        self.news.pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.news.line = None;
                this.news.pause = None;
                this.say_whats_new(cx);
                cx.notify();
            });
        }));
        cx.notify();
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
        let caught_up = self.news.caught_up.as_ref()?;
        let caught_up = caught_up.get(&channel).copied().unwrap_or(Seq::ZERO);
        if !self.window_active || self.channel_covered() || self.forum.is_some() {
            return None;
        }
        let news: Vec<_> = (came.into_iter().rev())
            .filter(|m| m.seq > Some(caught_up) && m.call.is_none() && !self.is_collapsed(m))
            .collect();
        let newest = news.last()?;
        let many = badge(news.len() as u32).unwrap_or_default();
        if !self.list.as_ref()?.state.is_following_tail() {
            return Some(match news.len() {
                1 => "1 new message below".to_owned(),
                _ => format!("{many} new messages below"),
            });
        }
        Some(match news.len() {
            ..=BY_NAME => {
                let names: Vec<_> = news.iter().map(|m| self.row_says(m, cx)).collect();
                names.join("\n")
            }
            _ => format!(
                "{many} new messages. The newest: {}",
                self.row_says(newest, cx)
            ),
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
