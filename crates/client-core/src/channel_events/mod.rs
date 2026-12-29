//! Events in channels from the client (`events.v1`, docs/plans/2026-12-22-events.md): what's
//! coming in every channel you read, making, changing and cancelling one, answering, and
//! being told before it starts. Not what bots are told of.
//!
//! An event shows on its message, and in the list of what's coming ([`held`]), which is
//! read on connecting and again when the server says that what's yours changed. Between
//! those, frames keep it up. Changing and answering need a connection and show once the
//! server took them. Times are moments here; the app says them on your clock.
//!
//! A reminder is told once a device, across restarts, as a message's is
//! ([`crate::reminders`]). What shows of an event whose maker you blocked: [`blocked`].

pub(crate) mod blocked;
mod held;
#[cfg(test)]
pub(crate) mod testing;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Method;
use time::OffsetDateTime;
use tokio::sync::Notify;
use yapp_domain::{
    ChannelId, ClientMessageId, EventMakers, MessageId, Power, RemindBefore, WorkspaceId,
};
use yapp_protocol::channel_events::{
    ChangeEventRequest, EventChange, EventDay, EventDto, EventInput, EventPeopleResponse,
    EventResponse, EventSettingsDto, EventsResponse, GoingRequest, InterestRequest, NewEvent,
    UpdateEventSettingsRequest,
};
use yapp_protocol::http::{ListWorkspacesResponse, MessageDto, UserDto};

pub(crate) use held::Held;
use held::Then;
pub use held::{ends_at, is_over};

use crate::cache::Cache;
use crate::client::{ClientEvent, ClientHandle, ConnectionState};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// The preferences that keep the list, and whether the server has events, for the next
/// start.
const KEPT: &str = "channel_events";
const ON: &str = "channel_events_on";

const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(60);

/// Events as this device has them.
#[derive(Default)]
pub(crate) struct ChannelEvents {
    /// Whether the server has them (`events.v1`), as of the last connection.
    on: AtomicBool,
    held: Held,
    /// Whether the list was read, now or before the app closed.
    ready: AtomicBool,
    /// The list should be read again ([`run`]).
    wanted: Notify,
    known: Mutex<Known>,
}

/// What the workspace list says.
#[derive(Default)]
struct Known {
    may_make: HashSet<WorkspaceId>,
    /// Where everyone may.
    everyone_makes: HashSet<WorkspaceId>,
    channels: HashSet<ChannelId>,
}

/// What a new workspace list means for the events held.
struct Taken {
    /// Those that went, with their channel.
    gone: Vec<Arc<EventDto>>,
    /// The channels are others: the events of a new one aren't known, and one that went may
    /// be the voice channel of an event elsewhere.
    other_channels: bool,
}

impl ChannelEvents {
    pub(crate) fn restored(cache: &Cache) -> ChannelEvents {
        let pref = |key| {
            cache.pref(key).unwrap_or_else(|e| {
                tracing::debug!(error = %e, key, "reading a preference failed");
                None
            })
        };
        let events = ChannelEvents::default();
        events
            .on
            .store(pref(ON).as_deref() == Some("on"), Ordering::Relaxed);
        let kept: Option<Vec<EventDto>> =
            pref(KEPT).and_then(|json| serde_json::from_str(&json).ok());
        if let Some(kept) = kept {
            events.held.replace(0, kept);
            events.ready.store(true, Ordering::Release);
        }
        events
    }

    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        (self.known.lock()).unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Take what the workspace list says: events in channels you no longer read go.
    fn take_directory(&self, dir: &ListWorkspacesResponse) -> Taken {
        let channels: HashSet<ChannelId> = (dir.workspaces.iter())
            .flat_map(|w| w.channels.iter().map(|c| c.id))
            .collect();
        let gone = self.held.only_in(|channel| channels.contains(&channel));
        let may_make = dir.workspaces.iter().filter(|w| w.may_make_events);
        let everyone = (dir.workspaces.iter()).filter(|w| w.everyone_makes_events);
        let mut known = self.known();
        known.may_make = may_make.map(|w| w.id).collect();
        known.everyone_makes = everyone.map(|w| w.id).collect();
        let before = std::mem::replace(&mut known.channels, channels);
        Taken {
            gone,
            other_channels: known.channels != before,
        }
    }

    /// Your reminders that came, for Activity: the events they're about.
    pub(crate) fn reminded(&self) -> Vec<Arc<EventDto>> {
        let mut coming = self.held.coming(OffsetDateTime::now_utc());
        coming.retain(|e| reminder_key(e).is_some());
        coming
    }

    /// Those you said you're coming to and weren't reminded of yet, for the same.
    pub(crate) fn going(&self) -> Vec<Arc<EventDto>> {
        let mut coming = self.held.coming(OffsetDateTime::now_utc());
        coming.retain(|e| {
            let going = e.mine.as_ref().is_some_and(|mine| !mine.going.is_empty());
            going && reminder_key(e).is_none()
        });
        coming
    }
}

/// Which reminder came: its message and when, in milliseconds.
fn reminder_key(event: &EventDto) -> Option<(MessageId, i64)> {
    let reminder = event.mine.as_ref()?.reminder?;
    let ms = reminder.since.unix_timestamp_nanos() / 1_000_000;
    Some((event.message_id, i64::try_from(ms).ok()?))
}

/// The messages of the events among `before` you were reminded of and aren't in `now`.
fn no_longer_due(before: &[Arc<EventDto>], now: &[Arc<EventDto>]) -> Vec<MessageId> {
    let mut over = reminded_of(before);
    let now = reminded_of(now);
    over.retain(|m| !now.contains(m));
    over
}

/// The messages of those of `gone` you were reminded of: their notifications go too.
fn reminded_of(gone: &[Arc<EventDto>]) -> Vec<MessageId> {
    let keys = gone.iter().filter_map(|e| reminder_key(e));
    keys.map(|(message, _)| message).collect()
}

/// Connected to a server that has events, or (not `has`) that has none.
pub(crate) fn connected(sh: &Shared, has: bool) {
    let had = sh.channel_events.on.swap(has, Ordering::Relaxed);
    if had != has
        && let Err(e) = sh.cache.queue_pref(ON, if has { "on" } else { "off" })
    {
        tracing::debug!(error = %e, "noting whether the server has events failed");
    }
    if has {
        return read_again(sh);
    }
    let before = sh.channel_events.held.forget();
    if !before.is_empty() {
        sh.events_changed(Vec::new(), no_longer_due(&before, &[]));
    }
}

/// What's yours changed, or came: have the list read again.
pub(crate) fn read_again(sh: &Shared) {
    sh.channel_events.wanted.notify_one();
}

/// Read the list whenever that's wanted, once for all that asked meanwhile, and again
/// after a while each time it fails, until the connection is lost: the next one asks anew.
pub(crate) async fn run(sh: Arc<Shared>) {
    let mut state = sh.state.subscribe();
    loop {
        tokio::select! {
            () = sh.channel_events.wanted.notified() => {}
            () = sh.cancel.cancelled() => return,
        }
        let mut wait = FIRST_RETRY;
        while let Err(e) = sh.refresh_events().await {
            tracing::debug!(error = %e, "reading the events failed; will retry");
            let lost = async {
                let connected =
                    |s: &_| matches!(s, ConnectionState::Connecting | ConnectionState::Online);
                let _ = state.wait_for(|s| !connected(s)).await;
            };
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = lost => break,
                () = sh.cancel.cancelled() => return,
            }
            wait = (wait * 2).min(LAST_RETRY);
        }
    }
}

/// `message` came, or changed: its event is made, changed or gone with it.
pub(crate) fn message_came(sh: &Shared, message: &MessageDto) {
    match &message.event {
        _ if message.deleted => {
            let gone = sh.channel_events.held.message_gone(message.id);
            if !gone.is_empty() {
                sh.events_changed(Vec::new(), reminded_of(&gone));
            }
        }
        Some(event) => took(sh, event, message.rev),
        None => {}
    }
}

/// Someone's answer came.
pub(crate) async fn changed(sh: &Shared, change: EventChange) -> Result<()> {
    took(sh, &change.event, change.rev);
    let (message, rev) = (change.message_id, change.rev);
    if sh.cache.apply_event(message, rev, change.event).await? {
        sh.messages_changed(change.channel_id);
    }
    Ok(())
}

fn took(sh: &Shared, event: &EventDto, rev: u64) {
    let now = OffsetDateTime::now_utc();
    show(sh, sh.channel_events.held.take(event, rev, now));
}

fn show(sh: &Shared, then: Then) {
    match then {
        Then::Nothing => {}
        Then::Show => sh.events_changed(Vec::new(), Vec::new()),
        Then::Read => {
            sh.events_changed(Vec::new(), Vec::new());
            read_again(sh);
        }
    }
}

impl Shared {
    /// Take what the workspace list says of events. If it has other channels than before, the
    /// events are read again.
    pub(crate) fn take_events_directory(&self, dir: &ListWorkspacesResponse) {
        let taken = self.channel_events.take_directory(dir);
        if !taken.gone.is_empty() {
            self.events_changed(Vec::new(), reminded_of(&taken.gone));
        }
        if taken.other_channels && self.channel_events.on.load(Ordering::Relaxed) {
            read_again(self);
        }
    }

    fn events_changed(&self, newly_due: Vec<Arc<EventDto>>, cleared: Vec<MessageId>) {
        let kept = self.channel_events.held.all();
        let json = serde_json::to_string(&kept.iter().map(|e| &**e).collect::<Vec<_>>());
        let stored = json.map(|json| self.cache.queue_pref(KEPT, &json));
        if !matches!(stored, Ok(Ok(()))) {
            tracing::debug!("keeping the events for the next start failed");
        }
        let _ = (self.events).send(ClientEvent::EventsChanged { newly_due, cleared });
    }

    /// Read the list from the server and say what changed.
    async fn refresh_events(&self) -> Result<()> {
        let events = &self.channel_events;
        let before = loop {
            let changes = events.held.changes();
            let read: EventsResponse = self.api.get_json("/v1/events").await?;
            if let Some(before) = events.held.replace(changes, read.events) {
                break before;
            }
        };
        events.ready.store(true, Ordering::Release);
        let now = events.held.all();
        let due = now.iter().filter_map(|e| reminder_key(e)).collect();
        // Told ones are forgotten by the messages' reminders, which come by here as often.
        let fresh = self.cache.claim_reminder_notices(due, i64::MIN).await?;
        let newly_due = (now.iter())
            .filter(|e| reminder_key(e).is_some_and(|key| fresh.contains(&key)))
            // The server reminds only of events you answered, so none of these is hidden.
            .map(|e| blocked::told(e, self.blocks.contains(e.made_by.id)))
            .collect();
        self.events_changed(newly_due, no_longer_due(&before, &now));
        Ok(())
    }
}

fn path_of(event: &EventDto) -> String {
    format!("/v1/channels/{}/events/{}", event.channel_id, event.id)
}

impl ClientHandle {
    /// Whether the server has events (`events.v1`), as of the last connection, kept while
    /// the app is closed: offer them only then.
    pub fn server_has_events(&self) -> bool {
        self.shared.channel_events.on.load(Ordering::Relaxed)
    }

    /// Asked of a server without them, nothing is sent.
    fn need_events(&self) -> Result<()> {
        match self.server_has_events() {
            true => Ok(()),
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// What's coming, or on now, in every channel you read, the soonest first; `None` until
    /// it was read once. A [`ClientEvent::EventsChanged`] says when it changes, and
    /// [`ClientEvent::BlocksChanged`] when some may be [hidden](Self::event_is_hidden).
    pub fn coming_events(&self) -> Option<Vec<Arc<EventDto>>> {
        let events = &self.shared.channel_events;
        (events.ready.load(Ordering::Acquire)).then(|| {
            let mut coming = events.held.coming(OffsetDateTime::now_utc());
            coming.retain(|e| !blocked::hidden(e, self.is_blocked(e.made_by.id)));
            coming
        })
    }

    /// Whether `held` (a message's event as the cache or the server has it) is hidden from
    /// you: you blocked whoever made it, and never answered.
    pub fn event_is_hidden(&self, held: &EventDto) -> bool {
        self.is_blocked(held.made_by.id) && blocked::hidden(&self.event_shown(held), true)
    }

    /// `held` (a message's event as the cache has it) as it should show: what's coming is
    /// known better than any one message says.
    pub fn event_shown(&self, held: &EventDto) -> Arc<EventDto> {
        let coming = self.shared.channel_events.held.of_message(held.message_id);
        coming.unwrap_or_else(|| Arc::new(held.clone()))
    }

    /// The voice channel `event` is in, while you see it.
    pub fn event_room(&self, event: &EventDto) -> Option<ChannelId> {
        let room = event.mine.as_ref()?.voice_channel?;
        let seen = || self.shared.channel_events.known().channels.contains(&room);
        (event.in_voice && seen()).then_some(room)
    }

    /// Whether you may make an event in `workspace`'s channels, where you may write.
    pub fn may_make_events(&self, workspace: WorkspaceId) -> bool {
        let trying = self.shared.api.trying_out().standing_in(workspace);
        let known = self.shared.channel_events.known();
        // Trying out a role, those who manage events may where you may, and anyone where
        // everyone may.
        let holds = trying.is_none_or(|standing| standing.may(Power::ManageEvents));
        self.server_has_events()
            && (holds && known.may_make.contains(&workspace)
                || trying.is_some() && known.everyone_makes.contains(&workspace))
    }

    /// Make `event` in `channel`: the message that shows it, once the server has it. Asked
    /// again with the same `key`, as after an answer that got lost, it's made once.
    pub async fn make_event(
        &self,
        channel: ChannelId,
        key: ClientMessageId,
        event: EventInput,
    ) -> Result<MessageId> {
        self.need_events()?;
        let path = format!("/v1/channels/{channel}/events");
        let body = NewEvent {
            client_message_id: key,
            event,
        };
        let made: MessageDto = self.shared.api.ask_json(Method::POST, &path, &body).await?;
        let id = made.id;
        self.apply_change(made).await?;
        Ok(id)
    }

    /// Make `event` what `new` says. Refused if it changed since `event` was read; what it
    /// is now is then known ([`Self::changed_since`]).
    pub async fn change_event(&self, event: &EventDto, new: EventInput) -> Result<()> {
        self.need_events()?;
        let body = ChangeEventRequest {
            version: event.version,
            event: new,
        };
        let path = path_of(event);
        let asked = self.shared.api.ask_json(Method::PUT, &path, &body).await;
        let asked = asked.map_err(ClientError::from);
        let shown = self.event_shown(event);
        let voice = shown.mine.as_ref().and_then(|m| m.voice_channel);
        let unknown = shown.version == event.version || (shown.in_voice && voice.is_none());
        if matches!(asked, Err(ClientError::Refused(_)))
            && unknown
            && let Err(e) = self.shared.refresh_events().await
        {
            tracing::debug!(error = %e, "reading an event that changed failed");
        }
        self.apply_change(asked?).await
    }

    /// What `event` is now, if it was changed since: a change to it is refused, and has to
    /// go on from there. `None` also if there's nothing to change any more.
    pub fn changed_since(&self, event: &EventDto) -> Option<Arc<EventDto>> {
        let now = self.event_shown(event);
        (now.version > event.version && !now.cancelled).then_some(now)
    }

    /// Cancel `event`: it stays on its card, and whoever answered is told.
    pub async fn cancel_event(&self, event: &EventDto) -> Result<()> {
        self.need_events()?;
        let path = format!("{}/cancel", path_of(event));
        let body = serde_json::json!({});
        let changed = self.shared.api.ask_json(Method::POST, &path, &body).await?;
        self.apply_change(changed).await
    }

    /// Say whether you're interested in `event`, and how long before it to be reminded,
    /// also of a date you said you're going on.
    pub async fn set_event_interest(
        &self,
        event: &EventDto,
        interested: bool,
        remind: RemindBefore,
    ) -> Result<()> {
        let body = InterestRequest { interested, remind };
        self.answer_event(event, "interest", &body).await
    }

    /// Say whether you're going to `event` on `day`. A yes is to the time in `event`:
    /// refused if it moved since, and what it is now is read.
    pub async fn set_event_going(
        &self,
        event: &EventDto,
        day: EventDay,
        going: bool,
    ) -> Result<()> {
        let date = event.dates.iter().find(|d| d.day == day.0);
        let starts_at = date.ok_or(ClientError::NotFound)?.starts_at;
        let body = GoingRequest { going, starts_at };
        let what = format!("going/{day}");
        let said = self.answer_event(event, &what, &body).await;
        if matches!(said, Err(ClientError::Refused(_))) {
            read_again(&self.shared);
        }
        said
    }

    async fn answer_event<B: serde::Serialize>(
        &self,
        event: &EventDto,
        what: &str,
        body: &B,
    ) -> Result<()> {
        self.need_events()?;
        let path = format!("{}/{what}", path_of(event));
        let answer: EventResponse = self.shared.api.ask_json(Method::PUT, &path, body).await?;
        let (now, held) = (OffsetDateTime::now_utc(), &self.shared.channel_events.held);
        show(&self.shared, held.answered(&answer.event, answer.rev, now));
        let (message, channel) = (answer.event.message_id, answer.event.channel_id);
        let cache = &self.shared.cache;
        if (cache.apply_event_answer(message, answer.rev, answer.event)).await? {
            self.shared.messages_changed(channel);
        }
        Ok(())
    }

    /// Everyone going to `event` on `day`, in the order they said so.
    pub async fn event_people(&self, event: &EventDto, day: EventDay) -> Result<Vec<UserDto>> {
        self.need_events()?;
        let path = format!("{}/going/{day}", path_of(event));
        let all: EventPeopleResponse = self.shared.api.get_json(&path).await?;
        Ok(all.people)
    }

    /// Put your reminder of `event` away, on all your devices.
    pub async fn put_event_reminder_away(&self, event: &EventDto) -> Result<()> {
        self.need_events()?;
        let path = format!("{}/reminder", path_of(event));
        self.shared.api.send(Method::DELETE, &path).await?;
        let message = event.message_id;
        self.shared.channel_events.held.reminder_put_away(message);
        self.shared.events_changed(Vec::new(), vec![message]);
        Ok(())
    }

    /// Who may make events in `workspace` (owners and admins).
    pub async fn event_makers(&self, workspace: WorkspaceId) -> Result<EventMakers> {
        self.need_events()?;
        let path = format!("/v1/workspaces/{workspace}/event-settings");
        let kept: EventSettingsDto = self.shared.api.get_json(&path).await?;
        Ok(kept.who)
    }

    /// Set who may make events in `workspace` (owners and admins). Returns what the server
    /// holds now.
    pub async fn set_event_makers(
        &self,
        workspace: WorkspaceId,
        who: EventMakers,
    ) -> Result<EventMakers> {
        self.need_events()?;
        let path = format!("/v1/workspaces/{workspace}/event-settings");
        let body = UpdateEventSettingsRequest { who };
        let kept: EventSettingsDto = self.shared.api.ask_json(Method::PUT, &path, &body).await?;
        self.refresh_workspaces().await?;
        Ok(kept.who)
    }

    /// Pretend the server has events and these are coming, or (`None`) that it has none,
    /// for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_events(&self, coming: Option<Vec<EventDto>>, may_make: &[WorkspaceId]) {
        let events = &self.shared.channel_events;
        events.on.store(coming.is_some(), Ordering::Relaxed);
        let workspaces = self.workspaces().unwrap_or_default();
        let channels = workspaces.iter().flat_map(|w| &w.channels);
        let mut known = events.known();
        known.may_make = may_make.iter().copied().collect();
        known.channels = channels.map(|c| c.id).collect();
        drop(known);
        let before = events.held.forget();
        events
            .held
            .replace(events.held.changes(), coming.unwrap_or_default());
        events.ready.store(true, Ordering::Release);
        let now = events.held.all();
        self.shared
            .events_changed(Vec::new(), no_longer_due(&before, &now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace list with a workspace that has `channels`.
    fn directory(channels: &[ChannelId]) -> ListWorkspacesResponse {
        let id = WorkspaceId::new();
        let channel = |channel: &ChannelId| {
            serde_json::json!({
                "id": channel, "workspace_id": id, "name": "c", "kind": "public", "latest_seq": 0,
            })
        };
        let channels: Vec<_> = channels.iter().map(channel).collect();
        let workspace = serde_json::json!({
            "id": id, "name": "Acme", "role": "member", "channels": channels,
        });
        serde_json::from_value(serde_json::json!({ "workspaces": [workspace] })).unwrap()
    }

    /// An event stays in its channel when the voice channel it's in goes: what's yours of it
    /// says so only once it's read again.
    #[test]
    fn the_events_are_read_again_when_a_channel_comes_or_goes() {
        let events = ChannelEvents::default();
        let (general, lounge) = (ChannelId::new(), ChannelId::new());
        let others = |channels: &[_]| events.take_directory(&directory(channels)).other_channels;
        assert!(others(&[general, lounge]));
        assert!(!others(&[lounge, general]), "the same");
        assert!(others(&[general]), "one went");
        assert!(others(&[general, lounge]), "and came back");
    }
}
