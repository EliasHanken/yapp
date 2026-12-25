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
use yapp_protocol::interactions::{
    CommandDto, EphemeralMessage, InteractRequest, LATER_SECONDS, OptionInputDto,
};
use yapp_protocol::widgets::WidgetDto;

use crate::client::{ClientEvent, ClientHandle};
use crate::error::{ClientError, Result};
use crate::panels::PanelKey;

/// How long to wait for a bot's answer: the server gives it 3 s, and the answer a moment
/// to travel.
pub const WAIT_FOR_ANSWER: Duration = Duration::from_secs(4);
/// What an answer may take from the server to here.
const TO_TRAVEL: Duration = Duration::from_secs(1);
/// How long a failed interaction shows as failed.
pub const FAILED_SHOWN: Duration = Duration::from_secs(5);
/// Bots' words about uses this app doesn't know yet; the oldest go first.
const EARLY_KEPT: usize = 16;
/// Answers only for you kept per channel; the oldest go first.
pub const EPHEMERAL_KEPT: usize = 20;
/// Answers only for you shown at once: the newest.
pub const CARDS_SHOWN: usize = 3;
/// How long an answer only for you stays shown, while not held (the pointer on it).
pub const CARD_LIFETIME: Duration = Duration::from_secs(60);
/// How long it stays once the message it sits under changed: what it says may no longer
/// be so ("It's not your turn yet"). Not at once: a bot often answers and changes its
/// message in the same moment.
pub const OUTDATED_SHOWN: Duration = Duration::from_secs(5);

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
    /// A button in an app's widget (M3 slice 6) or panel in a channel.
    WidgetButton(WidgetButton),
}

/// A button in an app's widget or panel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WidgetButton {
    pub channel: ChannelId,
    pub installation: InstallationId,
    /// The widget's id in the app's manifest, or the panel's.
    pub widget: String,
    pub custom_id: String,
    /// The row it's on, by the bot's name for it.
    pub row: Option<String>,
}

impl WidgetButton {
    /// The widget or panel it's in.
    pub fn place(&self) -> PanelKey {
        PanelKey {
            installation: self.installation,
            panel: self.widget.clone(),
        }
    }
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
    /// While waiting: the bot said that it's at work on it and needs longer.
    pub at_work: bool,
}

/// A bot's answer only you see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralView {
    pub interaction_id: InteractionId,
    pub message: MessageDto,
    /// What you did that it answers ("You used /poll Dinner?"), if this app still knew.
    pub cause: Option<String>,
    /// The message whose button or select it answers: it shows under that message.
    /// `None` for a command's answer, or if this app no longer knew.
    pub under: Option<MessageId>,
    /// The widget or panel whose button it answers, likewise.
    pub place: Option<PanelKey>,
    /// When it goes by itself: [`CARD_LIFETIME`] after it came or was last held, sooner
    /// once the message it sits under changed ([`OUTDATED_SHOWN`]).
    until: Instant,
}

/// What an interaction is, for showing it: where it started, which bot it went to, and
/// what you did ("You used /poll Dinner?", "You pressed Pizza").
struct Use {
    target: InteractionTarget,
    bot: String,
    cause: String,
}

struct Pending {
    target: InteractionTarget,
    channel: ChannelId,
    bot: String,
    cause: String,
    /// When it counts as failed.
    deadline: Instant,
    /// The bot said that it needs longer.
    at_work: bool,
    /// It doesn't show any more: the same was used again, or the connection was lost. An
    /// answer to it still says what it answers.
    hidden: bool,
}

#[derive(Default)]
struct Inner {
    pending: HashMap<InteractionId, Pending>,
    /// Failed before an id came back (the request itself failed): by target, since.
    refused: HashMap<InteractionTarget, (ChannelId, String, Instant)>,
    ephemeral: HashMap<ChannelId, VecDeque<EphemeralView>>,
    /// What came about uses not known here: from another device, or quicker than the
    /// server's answer to the use itself.
    early: VecDeque<(InteractionId, Early)>,
}

#[derive(Clone, Copy)]
enum Early {
    /// The bot is at work on it, and has until then.
    AtWork(Instant),
    Answered,
}

impl Inner {
    /// What's going on where `target` is stops showing.
    fn hide(&mut self, target: &InteractionTarget) {
        for pending in self.pending.values_mut().filter(|p| p.target == *target) {
            pending.hidden = true;
        }
    }

    /// What shows.
    fn shown(&self) -> impl Iterator<Item = &Pending> {
        self.pending.values().filter(|p| !p.hidden)
    }

    /// What's kept about a use this app doesn't know.
    fn early(&self, id: InteractionId) -> Option<Early> {
        let early = self.early.iter().find(|(of, _)| *of == id);
        early.map(|(_, what)| *what)
    }

    fn keep_early(&mut self, id: InteractionId, what: Early) {
        self.early.push_front((id, what));
        self.early.truncate(EARLY_KEPT);
    }
}

#[derive(Default)]
pub(crate) struct Interactions(Mutex<Inner>);

impl Interactions {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Interaction `id`, `what` in `channel`, was accepted at `now`.
    fn started(&self, id: InteractionId, what: Use, channel: ChannelId, now: Instant) {
        let Use { target, bot, cause } = what;
        let mut inner = self.lock();
        inner.refused.remove(&target);
        // A new use replaces an older one still shown for the same thing.
        inner.hide(&target);
        let (deadline, at_work) = match inner.early(id) {
            None => (now + WAIT_FOR_ANSWER, false),
            Some(Early::AtWork(deadline)) => (deadline, true),
            Some(Early::Answered) => return,
        };
        inner.pending.insert(
            id,
            Pending {
                target,
                channel,
                bot,
                cause,
                deadline,
                at_work,
                hidden: false,
            },
        );
    }

    /// The request for `target` failed outright: show it failed from `now`.
    fn refused(&self, target: InteractionTarget, channel: ChannelId, bot: String, now: Instant) {
        let mut inner = self.lock();
        inner.hide(&target);
        inner.refused.insert(target, (channel, bot, now));
    }

    /// The bot answered `id`: the channel it was in and where it started, if it was still
    /// shown.
    pub(crate) fn answered(&self, id: InteractionId) -> Option<(ChannelId, InteractionTarget)> {
        let mut inner = self.lock();
        let answered = inner.pending.remove(&id);
        if answered.is_none() {
            inner.keep_early(id, Early::Answered);
        }
        let shown = answered.filter(|p| !p.hidden);
        shown.map(|p| (p.channel, p.target))
    }

    /// How the latest interaction for `target` is going at `now`, if it's still shown.
    fn state_of(&self, target: &InteractionTarget, now: Instant) -> Option<PendingView> {
        let mut inner = self.lock();
        prune(&mut inner, now);
        if let Some((_, bot, _)) = inner.refused.get(target) {
            return Some(PendingView {
                bot: bot.clone(),
                state: InteractionState::Failed,
                at_work: false,
            });
        }
        inner.shown().find(|p| p.target == *target).map(|p| {
            let waiting = now < p.deadline;
            PendingView {
                bot: p.bot.clone(),
                state: match waiting {
                    true => InteractionState::Waiting,
                    false => InteractionState::Failed,
                },
                at_work: waiting && p.at_work,
            }
        })
    }

    /// The bot said at `now` that `id` takes longer, `seconds` at most: the channel it's in,
    /// if it's still shown.
    pub(crate) fn at_work(
        &self,
        id: InteractionId,
        seconds: u32,
        now: Instant,
    ) -> Option<ChannelId> {
        // Whatever the server says, nothing waits for an hour.
        let seconds = Duration::from_secs(seconds.min(LATER_SECONDS).into());
        let deadline = now + seconds + TO_TRAVEL;
        let mut inner = self.lock();
        let Some(pending) = inner.pending.get_mut(&id) else {
            // It may have answered already.
            if !matches!(inner.early(id), Some(Early::Answered)) {
                inner.keep_early(id, Early::AtWork(deadline));
            }
            return None;
        };
        (pending.at_work, pending.deadline) = (true, deadline);
        (!pending.hidden).then_some(pending.channel)
    }

    /// The bot at work at `now` on a press on `place`, a widget or panel, if one is.
    fn working_on(&self, place: &PanelKey, now: Instant) -> Option<String> {
        let inner = self.lock();
        let here = inner.shown().filter(|p| {
            let on_it = matches!(&p.target,
                InteractionTarget::WidgetButton(button) if button.place() == *place);
            on_it && p.at_work && now < p.deadline
        });
        here.max_by_key(|p| p.deadline).map(|p| p.bot.clone())
    }

    /// Connected anew: whether what bots were at work on is answered isn't known any more, so
    /// it stops showing. The channels it was in. An answer that still comes shows as always.
    pub(crate) fn reconnected(&self) -> Vec<ChannelId> {
        let mut inner = self.lock();
        let working = inner
            .pending
            .values_mut()
            .filter(|p| p.at_work && !p.hidden);
        working
            .map(|p| {
                p.hidden = true;
                p.channel
            })
            .collect()
    }

    /// How long after `now` something shown here changes by itself: it counts as failed, or
    /// has shown that for long enough.
    fn next_change(&self, now: Instant) -> Option<Duration> {
        let mut inner = self.lock();
        prune(&mut inner, now);
        let pending = inner.shown().map(|p| match now < p.deadline {
            true => p.deadline,
            false => p.deadline + FAILED_SHOWN,
        });
        let refused = inner
            .refused
            .values()
            .map(|(.., since)| *since + FAILED_SHOWN);
        let next = pending.chain(refused).min()?;
        Some(next.saturating_duration_since(now))
    }

    /// An answer only for you came at `now`: the channel it's in.
    pub(crate) fn ephemeral(&self, e: EphemeralMessage, now: Instant) -> ChannelId {
        let channel = e.message.channel_id;
        let mut inner = self.lock();
        // It comes before `interaction.answered`, so what it answers is still known.
        let pending = inner.pending.get(&e.interaction_id);
        let cause = pending.map(|p| p.cause.clone());
        let under = pending.and_then(|p| match p.target {
            InteractionTarget::Component { message, .. } => Some(message),
            _ => None,
        });
        let place = pending.and_then(|p| match &p.target {
            InteractionTarget::WidgetButton(button) => Some(button.place()),
            _ => None,
        });
        let kept = inner.ephemeral.entry(channel).or_default();
        if kept.len() == EPHEMERAL_KEPT {
            kept.pop_front();
        }
        kept.push_back(EphemeralView {
            interaction_id: e.interaction_id,
            message: e.message,
            cause,
            under,
            place,
            until: now + CARD_LIFETIME,
        });
        channel
    }

    /// The answers only for you to show in `channel` at `now`: the newest
    /// [`CARDS_SHOWN`], oldest first. Those shown [`CARD_LIFETIME`] go; while `held`
    /// (the pointer is on them), the time of the rest starts again.
    fn cards(&self, channel: ChannelId, now: Instant, held: bool) -> Vec<EphemeralView> {
        let mut inner = self.lock();
        let Some(kept) = inner.ephemeral.get_mut(&channel) else {
            return Vec::new();
        };
        kept.retain(|card| now < card.until);
        if held {
            for card in kept.iter_mut() {
                card.until = now + CARD_LIFETIME;
            }
        }
        let skip = kept.len().saturating_sub(CARDS_SHOWN);
        kept.iter().skip(skip).cloned().collect()
    }

    /// How long after `now` the next answer in `channel` goes by itself, if any.
    fn next_card_change(&self, channel: ChannelId, now: Instant) -> Option<Duration> {
        let inner = self.lock();
        let kept = inner.ephemeral.get(&channel)?;
        kept.iter()
            .map(|card| card.until.saturating_duration_since(now))
            .min()
    }

    /// `message` changed at `now`: the answers under it go within [`OUTDATED_SHOWN`]. The
    /// channel they're in, if any now goes sooner.
    pub(crate) fn outdated(&self, message: MessageId, now: Instant) -> Option<ChannelId> {
        let soon = now + OUTDATED_SHOWN;
        let mut channel = None;
        for (id, kept) in &mut self.lock().ephemeral {
            for card in kept.iter_mut() {
                if card.under == Some(message) && soon < card.until {
                    card.until = soon;
                    channel = Some(*id);
                }
            }
        }
        channel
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

    /// Use `command` in `channel` with `text` after its name and, for one with options,
    /// their values (`utc_offset_minutes`: the person's zone, for times in words). Its
    /// state shows under [`InteractionTarget::Command`]; the bot's answer comes as a
    /// message (or only to you, see [`Self::answer_cards`]).
    pub async fn use_command(
        &self,
        channel: ChannelId,
        command: &CommandDto,
        text: &str,
        options: Vec<OptionInputDto>,
        utc_offset_minutes: i16,
    ) -> Result<()> {
        let req = command_request(command, text, options, utc_offset_minutes);
        let shown = format!("/{} {text}", command.name);
        let what = Use {
            target: InteractionTarget::Command { channel },
            bot: command.bot.display_name.clone(),
            cause: format!("You used {}", shown.trim_end()),
        };
        self.interact(channel, what, req).await
    }

    /// Click button `custom_id` (it says `label`) on `message`, a bot's (`bot` names it)
    /// in `channel`.
    pub async fn click(
        &self,
        channel: ChannelId,
        message: MessageId,
        bot: &str,
        custom_id: &str,
        label: &str,
    ) -> Result<()> {
        let req = InteractRequest::Button {
            message_id: message,
            custom_id: custom_id.to_owned(),
        };
        let what = Use {
            target: InteractionTarget::Component {
                message,
                custom_id: custom_id.to_owned(),
            },
            bot: bot.to_owned(),
            cause: format!("You pressed {label}"),
        };
        self.interact(channel, what, req).await
    }

    /// Choose `value` (it says `label`) in select `custom_id` on `message`, as
    /// [`Self::click`].
    pub async fn select_option(
        &self,
        channel: ChannelId,
        message: MessageId,
        bot: &str,
        custom_id: &str,
        value: &str,
        label: &str,
    ) -> Result<()> {
        let req = InteractRequest::Select {
            message_id: message,
            custom_id: custom_id.to_owned(),
            value: value.to_owned(),
        };
        let what = Use {
            target: InteractionTarget::Component {
                message,
                custom_id: custom_id.to_owned(),
            },
            bot: bot.to_owned(),
            cause: format!("You chose {label}"),
        };
        self.interact(channel, what, req).await
    }

    /// What apps' widgets show in `channel`, by bot.
    pub async fn widgets(&self, channel: ChannelId) -> Result<Vec<WidgetDto>> {
        Ok(self.shared.api.widgets(channel).await?)
    }

    /// Press `button` (shown as `label`), which `bot` answers. Its state shows under
    /// [`InteractionTarget::WidgetButton`].
    pub async fn press_widget(&self, button: WidgetButton, bot: &str, label: &str) -> Result<()> {
        let req = InteractRequest::WidgetButton {
            installation_id: button.installation,
            widget_id: button.widget.clone(),
            custom_id: button.custom_id.clone(),
            row: button.row.clone(),
        };
        let channel = button.channel;
        let what = Use {
            target: InteractionTarget::WidgetButton(button),
            bot: bot.to_owned(),
            cause: format!("You pressed {label}"),
        };
        self.interact(channel, what, req).await
    }

    async fn interact(&self, channel: ChannelId, what: Use, req: InteractRequest) -> Result<()> {
        let sh = &self.shared;
        let result = sh.api.interact(channel, &req).await;
        match result {
            Ok(started) => {
                sh.interactions
                    .started(started.interaction_id, what, channel, Instant::now())
            }
            Err(e) => {
                let e = ClientError::from(e);
                // Something with buttons changed under the click: the bot wasn't asked, so
                // it isn't one that didn't answer.
                let not_there = matches!(e, ClientError::NotFound);
                if not_there && matches!(what.target, InteractionTarget::WidgetButton(_)) {
                    return Err(e);
                }
                sh.interactions
                    .refused(what.target, channel, what.bot, Instant::now());
                changed(&sh.events, channel);
                return Err(e);
            }
        }
        changed(&sh.events, channel);
        Ok(())
    }

    /// As if you had pressed `button` of `bot` just now, and with `answer` it answered only
    /// you, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_pressed(&self, button: WidgetButton, bot: &str, answer: Option<MessageDto>) {
        let (id, now, channel) = (InteractionId::new(), Instant::now(), button.channel);
        let what = Use {
            cause: format!("You pressed {}", button.custom_id),
            target: InteractionTarget::WidgetButton(button),
            bot: bot.to_owned(),
        };
        let interactions = &self.shared.interactions;
        interactions.started(id, what, channel, now);
        if let Some(message) = answer {
            let answer = EphemeralMessage {
                interaction_id: id,
                message,
            };
            interactions.ephemeral(answer, now);
            interactions.answered(id);
        }
    }

    /// As if you had pressed `button` of `bot`, and it had said just now that it needs longer.
    #[cfg(feature = "testing")]
    pub fn pretend_at_work(&self, button: WidgetButton, bot: &str) {
        self.pretend_pressed(button.clone(), bot, None);
        let mut inner = self.shared.interactions.lock();
        let target = InteractionTarget::WidgetButton(button);
        for pending in inner.pending.values_mut().filter(|p| p.target == target) {
            pending.at_work = true;
            pending.deadline = Instant::now() + Duration::from_secs(LATER_SECONDS.into());
        }
    }

    /// As if a bot had answered only you just now, not to a press: to a command, say.
    #[cfg(feature = "testing")]
    pub fn pretend_answered(&self, message: MessageDto) {
        let answer = EphemeralMessage {
            interaction_id: InteractionId::new(),
            message,
        };
        self.shared.interactions.ephemeral(answer, Instant::now());
    }

    /// How the latest interaction started at `target` is going, while it's shown: ask
    /// again after [`ClientEvent::InteractionsChanged`], and after
    /// [`Self::next_interaction_change`] (it may have failed, or be gone).
    pub fn interaction(&self, target: &InteractionTarget) -> Option<PendingView> {
        self.shared.interactions.state_of(target, Instant::now())
    }

    /// The bot that needs longer for your press on `place`, a widget or panel, while it does.
    pub fn working_on(&self, place: &PanelKey) -> Option<String> {
        self.shared.interactions.working_on(place, Instant::now())
    }

    /// How long until an interaction shown somewhere changes by itself, if any is.
    pub fn next_interaction_change(&self) -> Option<Duration> {
        self.shared.interactions.next_change(Instant::now())
    }

    /// Bots' answers only you see in `channel`, to show now: the newest
    /// [`CARDS_SHOWN`], oldest first. Each goes [`CARD_LIFETIME`] after it came, unless
    /// `held` (the pointer is on them), which starts their time again. Ask again after
    /// [`Self::next_card_change`].
    pub fn answer_cards(&self, channel: ChannelId, held: bool) -> Vec<EphemeralView> {
        self.shared
            .interactions
            .cards(channel, Instant::now(), held)
    }

    /// How long until an answer only you see in `channel` goes by itself, if any.
    pub fn next_card_change(&self, channel: ChannelId) -> Option<Duration> {
        self.shared
            .interactions
            .next_card_change(channel, Instant::now())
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

/// Using `command` with `text`. Its options and the person's UTC offset go only with a
/// command that has options: a server from before options (M3 slice 11) refuses fields
/// it doesn't know, and it can still run every command without them.
fn command_request(
    command: &CommandDto,
    text: &str,
    options: Vec<OptionInputDto>,
    utc_offset_minutes: i16,
) -> InteractRequest {
    let typed = !command.options.is_empty();
    InteractRequest::Command {
        installation_id: command.installation_id,
        name: command.name.clone(),
        text: text.to_owned(),
        options: if typed { options } else { Vec::new() },
        utc_offset_minutes: if typed { utc_offset_minutes } else { 0 },
    }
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

    fn used(target: InteractionTarget) -> Use {
        Use {
            target,
            bot: "Poll".into(),
            cause: "You pressed Vote".into(),
        }
    }

    fn state(i: &Interactions, t: &InteractionTarget, at: Instant) -> Option<InteractionState> {
        i.state_of(t, at).map(|p| p.state)
    }

    #[test]
    fn a_command_without_options_is_sent_as_an_older_server_reads_it() {
        use yapp_protocol::interactions::{CommandOptionDto, OptionKindDto};
        let mut command = CommandDto {
            installation_id: InstallationId::new(),
            name: "roll".into(),
            description: String::new(),
            usage: None,
            options: vec![],
            bot: UserDto {
                id: UserId::new(),
                username: "demo".into(),
                display_name: "Demo".into(),
                avatar: None,
                bot: true,
            },
        };
        let input = || {
            vec![OptionInputDto {
                name: "dice".into(),
                value: "2d6".into(),
            }]
        };
        let json = serde_json::to_value(command_request(&command, "2d6", input(), 60)).unwrap();
        let fields: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(!fields.contains(&"utc_offset_minutes"), "{json}");
        assert!(!fields.contains(&"options"), "{json}");

        command.options = vec![CommandOptionDto {
            name: "dice".into(),
            kind: OptionKindDto::Text,
            required: false,
            hint: None,
            choices: vec![],
        }];
        let json = serde_json::to_value(command_request(&command, "", input(), 60)).unwrap();
        assert_eq!(json["utc_offset_minutes"], 60);
        assert_eq!(json["options"][0]["value"], "2d6");
    }

    #[test]
    fn waiting_until_answered_or_failed_after_the_wait() {
        let i = Interactions::default();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let t0 = Instant::now();
        let id = InteractionId::new();
        i.started(id, used(button(m)), ch, t0);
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
        i.started(answered, used(button(m)), ch, t0);
        assert_eq!(i.answered(answered), Some((ch, button(m))));
        assert_eq!(state(&i, &button(m), t0), None);
        assert_eq!(i.answered(answered), None, "once");
    }

    #[test]
    fn a_bot_at_work_has_longer_and_fails_after_that() {
        let i = Interactions::default();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let t0 = Instant::now();
        let second = Duration::from_secs(1);
        let id = InteractionId::new();
        assert_eq!(i.next_change(t0), None);
        i.started(id, used(button(m)), ch, t0);
        assert_eq!(i.next_change(t0), Some(WAIT_FOR_ANSWER));
        assert!(!i.state_of(&button(m), t0).unwrap().at_work);

        assert_eq!(i.at_work(InteractionId::new(), 118, t0), None, "not ours");
        let said = t0 + 2 * second;
        assert_eq!(i.at_work(id, 118, said), Some(ch));
        let view = |at| i.state_of(&button(m), at).map(|p| (p.state, p.at_work));
        let long = t0 + 119 * second;
        assert_eq!(view(long), Some((InteractionState::Waiting, true)));
        assert_eq!(i.next_change(long), Some(2 * second));
        let late = said + 119 * second;
        assert_eq!(view(late), Some((InteractionState::Failed, false)));
        assert_eq!(i.next_change(late), Some(FAILED_SHOWN));
        assert_eq!(view(late + FAILED_SHOWN), None);
        assert_eq!(i.next_change(late + FAILED_SHOWN), None);

        // Whatever a server says, it isn't for ever.
        let id = InteractionId::new();
        i.started(id, used(button(m)), ch, t0);
        i.at_work(id, u32::MAX, t0);
        assert!(i.next_change(t0).unwrap() <= 121 * second);
    }

    /// The gateway may be quicker than the answer to the press itself.
    #[test]
    fn what_a_bot_said_before_the_press_was_confirmed_counts() {
        let i = Interactions::default();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let t0 = Instant::now();
        let id = InteractionId::new();
        assert_eq!(i.at_work(id, 118, t0), None);
        i.started(id, used(button(m)), ch, t0);
        let view = i.state_of(&button(m), t0 + 2 * WAIT_FOR_ANSWER).unwrap();
        assert_eq!(
            (view.state, view.at_work),
            (InteractionState::Waiting, true)
        );

        let id = InteractionId::new();
        assert_eq!(i.at_work(id, 118, t0), None);
        assert_eq!(i.answered(id), None);
        i.started(id, used(button(m)), ch, t0);
        assert_eq!(state(&i, &button(m), t0), None, "it's answered already");

        let id = InteractionId::new();
        assert_eq!(i.answered(id), None);
        assert_eq!(i.at_work(id, 118, t0), None, "its frame was slower");
        i.started(id, used(button(m)), ch, t0);
        assert_eq!(state(&i, &button(m), t0), None);

        // Mostly it's about something used on another device: not kept for long.
        for _ in 0..100 {
            i.answered(InteractionId::new());
        }
        assert!(i.lock().early.len() <= EARLY_KEPT);
    }

    /// Used again, or after a reconnect, the first doesn't show any more. Its answer still
    /// says what it answers.
    #[test]
    fn a_late_answer_says_what_it_answers_whatever_came_between() {
        let t0 = Instant::now();
        for used_again in [true, false] {
            let i = Interactions::default();
            let (ch, m) = (ChannelId::new(), MessageId::new());
            let answer = ephemeral(ch, "Here it is.");
            let slow = answer.interaction_id;
            i.started(slow, used(button(m)), ch, t0);
            i.at_work(slow, 118, t0);
            if used_again {
                let quick = InteractionId::new();
                i.started(quick, used(button(m)), ch, t0);
                assert!(!i.state_of(&button(m), t0).unwrap().at_work);
                assert!(i.answered(quick).is_some());
            } else {
                assert_eq!(i.reconnected(), [ch]);
            }
            assert_eq!(state(&i, &button(m), t0), None);
            assert_eq!(i.next_change(t0), None);
            let late = t0 + 60 * Duration::from_secs(1);
            i.ephemeral(answer, late);
            let cards = i.cards(ch, late, false);
            assert_eq!(cards[0].under, Some(m), "used again: {used_again}");
            assert!(cards[0].cause.is_some());
            assert_eq!(i.answered(slow), None, "it takes nobody anywhere");
        }
    }

    #[test]
    fn after_a_reconnect_only_what_a_bot_was_at_work_on_stops_showing() {
        let i = Interactions::default();
        let (ch, slow, quick) = (ChannelId::new(), MessageId::new(), MessageId::new());
        let t0 = Instant::now();
        let id = InteractionId::new();
        i.started(id, used(button(slow)), ch, t0);
        i.started(InteractionId::new(), used(button(quick)), ch, t0);
        i.at_work(id, 118, t0);
        assert_eq!(i.reconnected(), [ch]);
        assert_eq!(state(&i, &button(slow), t0), None);
        assert_eq!(
            state(&i, &button(quick), t0),
            Some(InteractionState::Waiting)
        );
    }

    /// As in an app from before `later`, where "didn't answer" shows after four seconds.
    #[test]
    fn an_answer_after_it_counted_as_failed_still_shows() {
        let i = Interactions::default();
        let t0 = Instant::now();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let answer = ephemeral(ch, "Here it is.");
        let id = answer.interaction_id;
        i.started(id, used(button(m)), ch, t0);
        let late = t0 + Duration::from_secs(60);
        assert_eq!(state(&i, &button(m), late), None);
        i.ephemeral(answer, late);
        i.answered(id);
        assert_eq!(bodies(i.cards(ch, late, false)), ["Here it is."]);
    }

    #[test]
    fn a_new_use_replaces_the_one_shown_and_a_refusal_shows_failed() {
        let i = Interactions::default();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let t0 = Instant::now();
        let first = InteractionId::new();
        i.started(first, used(button(m)), ch, t0);
        let late = t0 + WAIT_FOR_ANSWER;
        i.started(InteractionId::new(), used(button(m)), ch, late);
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
                forum_post: None,
                forwarded: None,
                id: MessageId::new(),
                channel_id: ch,
                seq: None,
                author: UserDto {
                    id: UserId::new(),
                    username: "poll-bot".into(),
                    display_name: "Poll".into(),
                    avatar: None,
                    bot: true,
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
                poll: None,
                event: None,
                silent: false,
                link_cards: None,
            },
        }
    }

    fn bodies(cards: Vec<EphemeralView>) -> Vec<String> {
        cards.into_iter().map(|e| e.message.body).collect()
    }

    #[test]
    fn answers_only_for_you_are_kept_per_channel_bounded_and_dismissable() {
        let i = Interactions::default();
        let t0 = Instant::now();
        let (ch, other) = (ChannelId::new(), ChannelId::new());
        let first = ephemeral(ch, "first");
        let id = first.interaction_id;
        assert_eq!(i.ephemeral(first, t0), ch);
        i.ephemeral(ephemeral(other, "elsewhere"), t0);
        assert_eq!(bodies(i.cards(ch, t0, false)), ["first"]);
        assert_eq!(i.dismiss(id), Some(ch));
        assert!(i.cards(ch, t0, false).is_empty());
        assert_eq!(i.dismiss(id), None);
        for n in 0..(EPHEMERAL_KEPT + 3) {
            i.ephemeral(ephemeral(ch, &n.to_string()), t0);
        }
        assert_eq!(i.lock().ephemeral[&ch].len(), EPHEMERAL_KEPT, "bounded");
        assert_eq!(bodies(i.cards(other, t0, false)), ["elsewhere"]);
    }

    #[test]
    fn an_answer_goes_soon_after_the_message_it_sits_under_changes() {
        let i = Interactions::default();
        let t0 = Instant::now();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let pressed = ephemeral(ch, "It's not your turn yet.");
        i.started(pressed.interaction_id, used(button(m)), ch, t0);
        i.ephemeral(pressed, t0);
        i.ephemeral(ephemeral(ch, "a command's"), t0);
        assert_eq!(i.outdated(MessageId::new(), t0), None, "another message");
        assert_eq!(i.outdated(m, t0), Some(ch));
        assert_eq!(i.next_card_change(ch, t0), Some(OUTDATED_SHOWN));
        assert_eq!(i.cards(ch, t0, false).len(), 2, "still there to read");
        let gone = t0 + OUTDATED_SHOWN;
        assert_eq!(i.outdated(m, gone - Duration::from_millis(1)), None);
        assert_eq!(
            bodies(i.cards(ch, gone, false)),
            ["a command's"],
            "a second change doesn't keep it longer"
        );
    }

    #[test]
    fn an_answer_to_a_button_knows_the_message_it_sits_under() {
        let i = Interactions::default();
        let t0 = Instant::now();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let pressed = ephemeral(ch, "pressed");
        i.started(pressed.interaction_id, used(button(m)), ch, t0);
        i.ephemeral(pressed, t0);
        let typed = ephemeral(ch, "typed");
        let command = InteractionTarget::Command { channel: ch };
        i.started(typed.interaction_id, used(command), ch, t0);
        i.ephemeral(typed, t0);
        i.ephemeral(ephemeral(ch, "unknown"), t0);
        let under: Vec<_> = i.cards(ch, t0, false).iter().map(|c| c.under).collect();
        assert_eq!(under, [Some(m), None, None], "a command's has no message");
    }

    #[test]
    fn an_answer_to_a_panels_button_knows_the_panel() {
        let i = Interactions::default();
        let (t0, ch) = (Instant::now(), ChannelId::new());
        let press = WidgetButton {
            channel: ch,
            installation: InstallationId::new(),
            widget: "scores".into(),
            custom_id: "rules".into(),
            row: None,
        };
        let answer = ephemeral(ch, "First to 11.");
        let target = InteractionTarget::WidgetButton(press.clone());
        i.started(answer.interaction_id, used(target), ch, t0);
        i.ephemeral(answer, t0);
        let shown = i.cards(ch, t0, false).remove(0);
        assert_eq!((shown.under, shown.place), (None, Some(press.place())));
    }

    #[test]
    fn the_newest_three_show_and_each_goes_after_a_minute_unless_held() {
        let i = Interactions::default();
        let t0 = Instant::now();
        let ch = ChannelId::new();
        for n in 0..5 {
            let at = t0 + Duration::from_secs(n * 10);
            i.ephemeral(ephemeral(ch, &n.to_string()), at);
        }
        let now = t0 + Duration::from_secs(40);
        assert_eq!(
            bodies(i.cards(ch, now, false)),
            ["2", "3", "4"],
            "the newest, oldest first"
        );
        assert_eq!(i.next_card_change(ch, now), Some(Duration::from_secs(20)));
        // A minute after each came, it goes: "0" and "1" first.
        let later = t0 + CARD_LIFETIME + Duration::from_secs(15);
        assert_eq!(bodies(i.cards(ch, later, false)), ["2", "3", "4"]);
        let later = t0 + CARD_LIFETIME + Duration::from_secs(25);
        assert_eq!(bodies(i.cards(ch, later, false)), ["3", "4"]);
        // Held (the pointer on them): none goes, and their minute starts again.
        let held = t0 + CARD_LIFETIME + Duration::from_secs(29);
        assert_eq!(bodies(i.cards(ch, held, true)), ["3", "4"]);
        let after = held + CARD_LIFETIME - Duration::from_secs(1);
        assert_eq!(bodies(i.cards(ch, after, false)), ["3", "4"]);
        assert!(i.cards(ch, held + CARD_LIFETIME, false).is_empty());
        assert_eq!(i.next_card_change(ch, held + CARD_LIFETIME), None);
    }

    #[test]
    fn an_answer_says_what_you_did() {
        let i = Interactions::default();
        let t0 = Instant::now();
        let (ch, m) = (ChannelId::new(), MessageId::new());
        let answer = ephemeral(ch, "Counted");
        i.started(answer.interaction_id, used(button(m)), ch, t0);
        i.ephemeral(answer, t0);
        let unknown = ephemeral(ch, "From before");
        i.ephemeral(unknown, t0);
        let causes: Vec<Option<String>> = i
            .cards(ch, t0, false)
            .into_iter()
            .map(|c| c.cause)
            .collect();
        assert_eq!(causes, [Some("You pressed Vote".into()), None]);
    }
}
