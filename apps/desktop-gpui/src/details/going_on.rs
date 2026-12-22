//! What the details panel holds of the open channel: what's pinned there, and the files
//! and links that came lately. Asked for when the panel is first shown for a channel, and
//! kept still from then on, so nothing moves in the corner of your eye while you write.
//! What comes meanwhile waits for a press, or for you to look at another window.

use gpui::Context;
use yapp_client_core::cache::MessageView;
use yapp_client_core::files_and_links::{Find, links};
use yapp_domain::{ChannelId, MessageId, Seq};
use yapp_protocol::http::MessageDto;

use crate::remote::Remote;
use crate::shell::Shell;

/// See the [module's words](self).
pub(crate) struct GoingOn {
    channel: Option<ChannelId>,
    pub(super) pinned: Remote<Vec<MessageDto>>,
    pub(super) found: Remote<Vec<Find>>,
    /// Every find is shown, not only the first few.
    pub(super) all: bool,
    /// A file or link came since they were asked for.
    pub(super) newer: bool,
    /// The newest message already looked at for one.
    looked_to: Seq,
    /// Counts the asks: only the last one's answer is taken.
    asked: u64,
}

impl Default for GoingOn {
    fn default() -> Self {
        GoingOn {
            channel: None,
            pinned: Remote::Loading,
            found: Remote::Loading,
            all: false,
            newer: false,
            looked_to: Seq::ZERO,
            asked: 0,
        }
    }
}

impl GoingOn {
    /// So the next time the panel is drawn asks again.
    pub(crate) fn forget(&mut self) {
        self.channel = None;
    }

    /// `message` is gone: so is what it brought, at once.
    fn take_away(&mut self, gone: impl Fn(MessageId) -> bool) {
        if let Remote::Loaded(pinned) = &mut self.pinned {
            pinned.retain(|m| !gone(m.id));
        }
        if let Remote::Loaded(found) = &mut self.found {
            found.retain(|f| !gone(f.message));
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
            self.going_on = GoingOn {
                channel: Some(channel),
                asked: self.going_on.asked,
                ..GoingOn::default()
            };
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
        let client = self.client.clone();
        let gone = |id| matches!(client.message(id), Ok(Some(m)) if m.deleted);
        self.going_on.take_away(gone);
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

    /// With the window not in front, what's new can take its place.
    pub(crate) fn look_when_away(&mut self, cx: &mut Context<Self>) {
        if self.going_on.newer && !self.window_active {
            self.look_again(cx);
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
}
