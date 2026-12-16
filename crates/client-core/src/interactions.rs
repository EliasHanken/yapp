//! Using apps (M3 slice 5): slash commands, and the buttons and selects on bots'
//! messages. Each use is an interaction the bot answers within seconds; until it does,
//! the place it started shows it's waiting, and if no answer comes in time, that it
//! failed. A bot's answer only for you (ephemeral) is kept here, in memory, per channel:
//! never stored, gone when the app quits.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_domain::{ChannelId, InstallationId, InteractionId, MessageId};
use yapp_protocol::http::MessageDto;
use yapp_protocol::interactions::{CommandDto, EphemeralMessage, InteractRequest};
use yapp_protocol::widgets::WidgetDto;

use crate::client::{ClientEvent, ClientHandle};
use crate::error::Result;

/// How long to wait for a bot's answer: the server gives it 3 s, and the answer a moment
/// to travel.
pub const WAIT_FOR_ANSWER: Duration = Duration::from_secs(4);
/// How long a failed interaction shows as failed.
pub const FAILED_SHOWN: Duration = Duration::from_secs(5);
/// Answers only for you kept per channel; the oldest go first.
pub const EPHEMERAL_KEPT: usize = 20;

/// Where an interaction started, so the app shows its state there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InteractionTarget {
    /// A command used in a channel.
    Command { channel: ChannelId },
    /// A button, or a select, on a bot's message.
    Component {
        message: MessageId,
        custom_id: String,
    },
    /// A button in an app's widget in a channel (M3 slice 6).
    WidgetButton {
        channel: ChannelId,
        installation: InstallationId,
        widget: String,
        custom_id: String,
    },
}

/// How an interaction is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionState {
    /// Sent; the bot hasn't answered yet.
    Waiting,
    /// The bot didn't answer in time (or couldn't be reached).
    Failed,
}

/// An interaction still shown: what it is for, by whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingView {
    /// The bot's name, for "Waiting for Poll…".
    pub bot: String,
    pub state: InteractionState,
}

/// A bot's answer only you see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralView {
    pub interaction_id: InteractionId,
    pub message: MessageDto,
}

struct Pending {
    target: InteractionTarget,
    channel: ChannelId,
    bot: String,
    /// When it counts as failed.
    deadline: Instant,
}

#[derive(Default)]
struct Inner {
    pending: HashMap<InteractionId, Pending>,
    /// Failed before an id came back (the request itself failed): by target, since.
    refused: HashMap<InteractionTarget, (ChannelId, String, Instant)>,
    ephemeral: HashMap<ChannelId, VecDeque<EphemeralView>>,
}

#[derive(Default)]
pub(crate) struct Interactions(Mutex<Inner>);

impl Interactions {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Interaction `id`, for `target` in `channel` with `bot`, was accepted at `now`.
    fn started(
        &self,
        id: InteractionId,
        target: InteractionTarget,
        channel: ChannelId,
        bot: String,
        now: Instant,
    ) {
        let mut inner = self.lock();
        inner.refused.remove(&target);
        // A new use replaces an older one still shown for the same thing.
        inner.pending.retain(|_, p| p.target != target);
        inner.pending.insert(
            id,
            Pending {
                target,
                channel,
                bot,
                deadline: now + WAIT_FOR_ANSWER,
            },
        );
    }

    /// The request for `target` failed outright: show it failed from `now`.
    fn refused(&self, target: InteractionTarget, channel: ChannelId, bot: String, now: Instant) {
        let mut inner = self.lock();
        inner.pending.retain(|_, p| p.target != target);
        inner.refused.insert(target, (channel, bot, now));
    }

    /// The bot answered `id`: the channel it was in, if it was still shown.
    pub(crate) fn answered(&self, id: InteractionId) -> Option<ChannelId> {
        self.lock().pending.remove(&id).map(|p| p.channel)
    }

    /// How the latest interaction for `target` is going at `now`, if it's still shown.
    fn state_of(&self, target: &InteractionTarget, now: Instant) -> Option<PendingView> {
        let mut inner = self.lock();
        prune(&mut inner, now);
        if let Some((_, bot, _)) = inner.refused.get(target) {
            return Some(PendingView {
                bot: bot.clone(),
                state: InteractionState::Failed,
            });
        }
        inner
            .pending
            .values()
            .find(|p| p.target == *target)
            .map(|p| PendingView {
                bot: p.bot.clone(),
                state: if now < p.deadline {
                    InteractionState::Waiting
                } else {
                    InteractionState::Failed
                },
            })
    }

    /// An answer only for you came: the channel it's in.
    pub(crate) fn ephemeral(&self, e: EphemeralMessage) -> ChannelId {
        let channel = e.message.channel_id;
        let mut inner = self.lock();
        let kept = inner.ephemeral.entry(channel).or_default();
        if kept.len() == EPHEMERAL_KEPT {
            kept.pop_front();
        }
        kept.push_back(EphemeralView {
            interaction_id: e.interaction_id,
            message: e.message,
        });
        channel
    }

    fn ephemeral_in(&self, channel: ChannelId) -> Vec<EphemeralView> {
        self.lock()
            .ephemeral
            .get(&channel)
            .map(|k| k.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Stop showing the answer to `id`: the channel it was in.
    fn dismiss(&self, id: InteractionId) -> Option<ChannelId> {
        let mut inner = self.lock();
        let channel = inner
            .ephemeral
            .iter()
            .find(|(_, k)| k.iter().any(|e| e.interaction_id == id))
            .map(|(c, _)| *c)?;
        if let Some(kept) = inner.ephemeral.get_mut(&channel) {
            kept.retain(|e| e.interaction_id != id);
        }
        Some(channel)
    }
}

/// Forget failures shown long enough.
fn prune(inner: &mut Inner, now: Instant) {
    inner.pending.retain(|_, p| now < p.deadline + FAILED_SHOWN);
    inner
        .refused
        .retain(|_, (_, _, since)| now < *since + FAILED_SHOWN);
}

impl ClientHandle {
    /// The slash commands you may use in `channel`, by bot.
    pub async fn commands(&self, channel: ChannelId) -> Result<Vec<CommandDto>> {
        Ok(self.shared.api.commands(channel).await?)
    }

    /// Use `command` in `channel` with `text` after its name. Its state shows under
    /// [`InteractionTarget::Command`]; the bot's answer comes as a message (or only to
    /// you, see [`Self::ephemeral_in`]).
    pub async fn use_command(
        &self,
        channel: ChannelId,
        command: &CommandDto,
        text: &str,
    ) -> Result<()> {
        let req = InteractRequest::Command {
            installation_id: command.installation_id,
            name: command.name.clone(),
            text: text.to_owned(),
        };
        let target = InteractionTarget::Command { channel };
        self.interact(channel, target, command.bot.display_name.clone(), req)
            .await
    }

    /// Click button `custom_id` on `message`, a bot's (`bot` names it) in `channel`.
    pub async fn click(
        &self,
        channel: ChannelId,
        message: MessageId,
        bot: &str,
        custom_id: &str,
    ) -> Result<()> {
        let req = InteractRequest::Button {
            message_id: message,
            custom_id: custom_id.to_owned(),
        };
        let target = InteractionTarget::Component {
            message,
            custom_id: custom_id.to_owned(),
        };
        self.interact(channel, target, bot.to_owned(), req).await
    }

    /// Choose `value` in select `custom_id` on `message`, as [`Self::click`].
    pub async fn select_option(
        &self,
        channel: ChannelId,
        message: MessageId,
        bot: &str,
        custom_id: &str,
        value: &str,
    ) -> Result<()> {
        let req = InteractRequest::Select {
            message_id: message,
            custom_id: custom_id.to_owned(),
            value: value.to_owned(),
        };
        let target = InteractionTarget::Component {
            message,
            custom_id: custom_id.to_owned(),
        };
        self.interact(channel, target, bot.to_owned(), req).await
    }

    /// What apps' widgets show in `channel`, by bot.
    pub async fn widgets(&self, channel: ChannelId) -> Result<Vec<WidgetDto>> {
        Ok(self.shared.api.widgets(channel).await?)
    }

    /// Press button `custom_id` in `widget`, shown in `channel`. Its state shows under
    /// [`InteractionTarget::WidgetButton`].
    pub async fn press_widget(
        &self,
        channel: ChannelId,
        widget: &WidgetDto,
        custom_id: &str,
    ) -> Result<()> {
        let req = InteractRequest::WidgetButton {
            installation_id: widget.installation_id,
            widget_id: widget.widget_id.clone(),
            custom_id: custom_id.to_owned(),
        };
        let target = InteractionTarget::WidgetButton {
            channel,
            installation: widget.installation_id,
            widget: widget.widget_id.clone(),
            custom_id: custom_id.to_owned(),
        };
        self.interact(channel, target, widget.bot.display_name.clone(), req)
            .await
    }

    async fn interact(
        &self,
        channel: ChannelId,
        target: InteractionTarget,
        bot: String,
        req: InteractRequest,
    ) -> Result<()> {
        let sh = &self.shared;
        let result = sh.api.interact(channel, &req).await;
        match result {
            Ok(started) => sh.interactions.started(
                started.interaction_id,
                target,
                channel,
                bot,
                Instant::now(),
            ),
            Err(e) => {
                sh.interactions
                    .refused(target, channel, bot, Instant::now());
                changed(&sh.events, channel);
                return Err(e.into());
            }
        }
        changed(&sh.events, channel);
        Ok(())
    }

    /// How the latest interaction started at `target` is going, while it's shown: ask
    /// again after [`ClientEvent::InteractionsChanged`], after [`WAIT_FOR_ANSWER`] (it
    /// may have failed) and after [`FAILED_SHOWN`] more (it's gone).
    pub fn interaction(&self, target: &InteractionTarget) -> Option<PendingView> {
        self.shared.interactions.state_of(target, Instant::now())
    }

    /// Bots' answers only you see in `channel`, oldest first.
    pub fn ephemeral_in(&self, channel: ChannelId) -> Vec<EphemeralView> {
        self.shared.interactions.ephemeral_in(channel)
    }

    /// Stop showing the answer only you saw for interaction `id`.
    pub fn dismiss_ephemeral(&self, id: InteractionId) {
        if let Some(channel) = self.shared.interactions.dismiss(id) {
            changed(&self.shared.events, channel);
        }
    }
}

/// Tell the app an interaction in `channel` changed.
pub(crate) fn changed(events: &tokio::sync::broadcast::Sender<ClientEvent>, channel: ChannelId) {
    let _ = events.send(ClientEvent::InteractionsChanged {
        channel_id: channel,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::OffsetDateTime;
    use yapp_domain::{ClientMessageId, UserId};
    use yapp_protocol::http::UserDto;

    fn button(message: MessageId) -> InteractionTarget {
        InteractionTarget::Component {
            message,
            custom_id: "vote".into(),
        }
    }

    fn state(i: &Interactions, t: &InteractionTarget, at: Instant) -> Option<InteractionState> {
        i.state_of(t, at).map(|p| p.state)
    }

    #[test]
    fn waiting_until_answered_or_failed_after_the_wait() {
        let i = Interactions::default();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let t0 = Instant::now();
        let id = InteractionId::new();
        i.started(id, button(m), ch, "Poll".into(), t0);
        assert_eq!(state(&i, &button(m), t0), Some(InteractionState::Waiting));
        assert_eq!(i.state_of(&button(m), t0).unwrap().bot, "Poll");
        let late = t0 + WAIT_FOR_ANSWER;
        assert_eq!(state(&i, &button(m), late), Some(InteractionState::Failed));
        assert_eq!(
            state(&i, &button(m), late + FAILED_SHOWN),
            None,
            "then gone"
        );

        let answered = InteractionId::new();
        i.started(answered, button(m), ch, "Poll".into(), t0);
        assert_eq!(i.answered(answered), Some(ch));
        assert_eq!(state(&i, &button(m), t0), None);
        assert_eq!(i.answered(answered), None, "once");
    }

    #[test]
    fn a_new_use_replaces_the_one_shown_and_a_refusal_shows_failed() {
        let i = Interactions::default();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let t0 = Instant::now();
        let first = InteractionId::new();
        i.started(first, button(m), ch, "Poll".into(), t0);
        let late = t0 + WAIT_FOR_ANSWER;
        i.started(InteractionId::new(), button(m), ch, "Poll".into(), late);
        assert_eq!(state(&i, &button(m), late), Some(InteractionState::Waiting));
        assert_eq!(i.answered(first), None, "the first is forgotten");

        let other = InteractionTarget::Command { channel: ch };
        i.refused(other.clone(), ch, "Poll".into(), t0);
        assert_eq!(state(&i, &other, t0), Some(InteractionState::Failed));
        assert_eq!(state(&i, &other, t0 + FAILED_SHOWN), None);
    }

    fn ephemeral(ch: ChannelId, body: &str) -> EphemeralMessage {
        EphemeralMessage {
            interaction_id: InteractionId::new(),
            message: MessageDto {
                id: MessageId::new(),
                channel_id: ch,
                seq: None,
                author: UserDto {
                    id: UserId::new(),
                    username: "poll-bot".into(),
                    display_name: "Poll".into(),
                    avatar: None,
                },
                client_message_id: ClientMessageId::new(),
                body: body.into(),
                created_at: OffsetDateTime::UNIX_EPOCH,
                edited_at: None,
                deleted: false,
                rev: 0,
                attachments: Vec::new(),
                reply_to: None,
                reactions: None,
                gif: None,
                call: None,
                thread_root: None,
                thread_seq: None,
                thread: None,
                components: Vec::new(),
            },
        }
    }

    #[test]
    fn answers_only_for_you_are_kept_per_channel_bounded_and_dismissable() {
        let i = Interactions::default();
        let (ch, other) = (ChannelId::new(), ChannelId::new());
        let first = ephemeral(ch, "first");
        let id = first.interaction_id;
        assert_eq!(i.ephemeral(first), ch);
        i.ephemeral(ephemeral(other, "elsewhere"));
        let bodies = |c| -> Vec<String> {
            i.ephemeral_in(c)
                .into_iter()
                .map(|e| e.message.body)
                .collect()
        };
        assert_eq!(bodies(ch), ["first"]);
        assert_eq!(i.dismiss(id), Some(ch));
        assert!(bodies(ch).is_empty());
        assert_eq!(i.dismiss(id), None);
        for n in 0..(EPHEMERAL_KEPT + 3) {
            i.ephemeral(ephemeral(ch, &n.to_string()));
        }
        let kept = bodies(ch);
        assert_eq!(kept.len(), EPHEMERAL_KEPT);
        assert_eq!(kept[0], "3", "the oldest went first");
        assert_eq!(bodies(other), ["elsewhere"]);
    }
}
