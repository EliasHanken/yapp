//! What the details panel holds of the open channel: what's pinned there, and the files
//! and links that came lately. Asked for when the panel is first shown for a channel, and
//! kept still from then on, so nothing moves in the corner of your eye while you write.
//! What comes meanwhile waits for a press, or for you to look at another window; there it's
//! asked for now and then, not for every link.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use yapp_client_core::cache::MessageView;
use yapp_client_core::files_and_links::{Find, links};
use yapp_domain::{ChannelId, MessageId, Seq};
use yapp_protocol::http::MessageDto;

use crate::remote::Remote;
use crate::shell::Shell;

/// How long at least from one ask to the next that nobody pressed for: each reads a good
/// part of the channel on the server.
const RESTS: Duration = Duration::from_secs(30);

/// A channel's pinned messages and its finds.
type Shown = (Remote<Vec<MessageDto>>, Remote<Vec<Find>>);

/// See the [module's words](self).
pub(crate) struct GoingOn {
    channel: Option<ChannelId>,
    /// Whose `pinned` and `found` are, also once they're to be asked for again.
    left: Option<ChannelId>,
    pub(super) pinned: Remote<Vec<MessageDto>>,
    pub(super) found: Remote<Vec<Find>>,
    /// The same of the channels looked at before, to show until the newest is here.
    before: HashMap<ChannelId, Shown>,
    /// Every find is shown, not only the first few.
    pub(super) all: bool,
    /// A file or link came since they were asked for.
    pub(super) newer: bool,
    /// The newest message already looked at for one.
    looked_to: Seq,
    /// Counts the asks: only the last one's answer is taken.
    asked: u64,
    asked_at: Option<Instant>,
    /// Asks for what's newer once that has rested.
    resting: Option<Task<()>>,
}

impl Default for GoingOn {
    fn default() -> Self {
        GoingOn {
            channel: None,
            left: None,
            pinned: Remote::Loading,
            found: Remote::Loading,
            before: HashMap::new(),
            all: false,
            newer: false,
            looked_to: Seq::ZERO,
            asked: 0,
            asked_at: None,
            resting: None,
        }
    }
}

impl GoingOn {
    /// So the next time the panel is drawn asks again.
    pub(crate) fn forget(&mut self) {
        self.channel = None;
    }

    /// The messages it lists something of.
    fn messages(&self) -> Vec<MessageId> {
        let pinned = self.pinned.loaded().into_iter().flatten().map(|m| m.id);
        let found = self.found.loaded().into_iter().flatten().map(|f| f.message);
        pinned.chain(found).collect()
    }

    /// These messages are `gone`: so is what they brought, at once.
    fn take_away(&mut self, gone: &HashSet<MessageId>) {
        if let Remote::Loaded(pinned) = &mut self.pinned {
            pinned.retain(|m| !gone.contains(&m.id));
        }
        if let Remote::Loaded(found) = &mut self.found {
            found.retain(|f| !gone.contains(&f.message));
        }
    }
}

/// Whether `message` has something the panel lists.
fn brings_something(message: &MessageView) -> bool {
    !message.deleted
        && (message.attachments.iter().any(|a| !a.sticker) || !links(&message.body).is_empty())
}

impl Shell {
    /// Before drawing the panel for `channel`: ask for what it shows, once.
    pub(super) fn look_at(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.going_on.channel != Some(channel) {
            let mut last = std::mem::take(&mut self.going_on);
            if let Some(left) = last.left {
                last.before.insert(left, (last.pinned, last.found));
            }
            let seen = last.before.remove(&channel);
            let (mut pinned, mut found) = seen.unwrap_or((Remote::Loading, Remote::Loading));
            // What failed the last time is tried again.
            pinned.retry();
            found.retry();
            self.going_on = GoingOn {
                channel: Some(channel),
                left: Some(channel),
                pinned,
                found,
                before: last.before,
                asked: last.asked,
                ..GoingOn::default()
            };
            self.what_went_is_gone();
            self.look_again(cx);
        }
    }

    /// Ask again, showing what's here until the answer comes.
    pub(crate) fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.going_on.channel else {
            return;
        };
        let newest = self.newest_here();
        let here = &mut self.going_on;
        (here.newer, here.looked_to) = (false, newest);
        here.asked += 1;
        (here.asked_at, here.resting) = (Some(cx.background_executor().now()), None);
        if self.fixture {
            (here.pinned, here.found) = (Remote::Loaded(vec![]), Remote::Loaded(vec![]));
            return;
        }
        let asked = here.asked;
        let client = self.client.clone();
        let lists = client.server_lists_files_and_links();
        let job = self.rt.spawn(async move {
            let found = async {
                match lists {
                    true => client.files_and_links(channel).await,
                    false => Ok(Vec::new()),
                }
            };
            tokio::join!(client.pins(channel), found)
        });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                let here = &mut this.going_on;
                if here.asked != asked {
                    return;
                }
                let (pinned, found) = match answer {
                    Ok(answers) => answers,
                    Err(e) => {
                        log::warn!("asking what's in a channel: {e}");
                        return;
                    }
                };
                keep(&mut here.pinned, pinned);
                keep(&mut here.found, found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Which messages changed isn't said: all it lists are looked up, in one read.
    fn what_went_is_gone(&mut self) {
        match self.client.deleted_among(&self.going_on.messages()) {
            Ok(gone) => self.going_on.take_away(&gone),
            Err(e) => log::warn!("reading what was deleted: {e}"),
        }
    }

    /// The seq of the newest message held of the open channel.
    fn newest_here(&self) -> Seq {
        let rows = self.list.as_ref().map_or(0, |list| list.len());
        (0..rows)
            .rev()
            .find_map(|ix| self.list.as_ref()?.view.seq_at(ix))
            .unwrap_or(Seq::ZERO)
    }

    /// Messages of the open channel changed: what a deleted one brought goes, and what a
    /// new one brings is offered.
    pub(crate) fn going_on_changed(&mut self, cx: &mut Context<Self>) {
        if self.going_on.channel.is_none() || self.going_on.channel != self.channel {
            return;
        }
        self.what_went_is_gone();
        let (from, to) = (self.going_on.looked_to, self.newest_here());
        if to <= from {
            return;
        }
        self.going_on.looked_to = to;
        if from == Seq::ZERO {
            // Its first messages here: they were there when the panel asked.
            return;
        }
        let Some(list) = self.list.as_mut() else {
            return;
        };
        let new = (0..list.len())
            .rev()
            .take_while(|&ix| list.view.seq_at(ix).is_none_or(|seq| seq > from))
            .collect::<Vec<_>>();
        let brought = new
            .into_iter()
            .any(|ix| list.row(ix).is_some_and(|m| brings_something(&m)));
        if brought && self.client.server_lists_files_and_links() {
            self.going_on.newer = true;
            self.look_when_away(cx);
        }
    }

    /// With the window not in front, what's new can take its place, once the last ask has
    /// [rested](RESTS).
    pub(crate) fn look_when_away(&mut self, cx: &mut Context<Self>) {
        if !self.going_on.newer || self.window_active {
            return;
        }
        let now = cx.background_executor().now();
        let rests = (self.going_on.asked_at).map_or(Duration::ZERO, |at| {
            RESTS.saturating_sub(now.saturating_duration_since(at))
        });
        if rests.is_zero() {
            return self.look_again(cx);
        }
        if self.going_on.resting.is_none() {
            let rested = cx.background_executor().timer(rests);
            self.going_on.resting = Some(cx.spawn(async move |this, cx| {
                rested.await;
                let _ = this.update(cx, |this, cx| {
                    this.going_on.resting = None;
                    this.look_when_away(cx);
                });
            }));
        }
    }
}

/// Take `answer`, unless it's a failure and there's something to go on showing.
fn keep<T>(held: &mut Remote<Vec<T>>, answer: Result<Vec<T>, yapp_client_core::ClientError>) {
    match (answer, &held) {
        (Err(e), Remote::Loaded(_)) => log::warn!("asking what's in a channel: {e}"),
        (answer, _) => *held = Remote::from_result(Ok(answer)),
    }
}

#[cfg(test)]
impl GoingOn {
    /// As if the server had answered this for the channel it was asked for.
    pub(super) fn pretend(&mut self, pinned: Vec<MessageDto>, found: Vec<Find>) {
        self.asked += 1;
        (self.pinned, self.found) = (Remote::Loaded(pinned), Remote::Loaded(found));
    }

    pub(super) fn asks(&self) -> u64 {
        self.asked
    }
}
