//! Where the shell meets its notifications: what arrived and what it sees now, handed
//! to the rules, and what a click on a notification opens.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, Context, Global, SystemNotificationResponse, WeakEntity};
use yapp_client_core::cache::MessageView;
use yapp_client_core::{AccountKey, ConnectionState, IncomingCall, VoiceHeard};
use yapp_domain::{ChannelId, ChannelUse, MessageId, Seq, Status};
use yapp_protocol::channel_events::EventDto;
use yapp_protocol::reminders::ReminderDto;

use super::room_bells::{Person, Room};
use super::rules::{
    Arrival, Click, DueEvent, DueReminder, Place, Post, Ring, RingId, Situation, Tag,
};
use super::text::{Content, Where};
use super::{pressed, rules};
use crate::calls::person_name;
use crate::channel_events::joining::way_in;
use crate::files_said::files_said;
use crate::people::conversation_name;
use crate::room_row::join_word;
use crate::shell::Shell;

/// The most new messages looked at in one go: a notification shows one of them.
const LOOK_BACK: usize = 20;

/// Where clicks on notifications lead: the chat of each account that's open. The system has one
/// listener for the whole app ([`answered`]).
#[derive(Default)]
struct Listening(HashMap<AccountKey, WeakEntity<Shell>>);

impl Global for Listening {}

/// A notification was pressed: the chat of the account it's for hears of it, and no other.
fn answered(response: &SystemNotificationResponse, cx: &mut App) {
    let Some((whose, click)) = pressed(&response.tag, response.action_id.as_deref()) else {
        return;
    };
    let all = cx.try_global::<Listening>().map(|all| &all.0);
    let of_it = all.and_then(|all| all.iter().find(|(key, _)| key.to_string() == whose));
    let Some(shell) = of_it.and_then(|(_, shell)| shell.upgrade()) else {
        // Of an account that isn't open any more: YAPP comes, and nothing opens in another's.
        if click.brings_back() {
            crate::lifecycle::bring_back(cx);
        }
        return;
    };
    // An old notification may outlive its ring: never answer or decline a call that isn't
    // ringing you now.
    let ringing = ring_ids(&shell.read(cx).client.incoming_calls());
    let Some(click) = rules::still_current(click, &ringing) else {
        return;
    };
    if click.brings_back() {
        crate::lifecycle::bring_back(cx);
    }
    shell.update(cx, |shell, cx| shell.notification_clicked(click, cx));
}

impl Shell {
    /// Carry out what the rules decided, for this account.
    pub(crate) fn deliver(&self, posts: Vec<Post>, cx: &mut Context<Self>) {
        super::deliver(self.client.account_key(), posts, &mut **cx);
    }

    /// Start listening for clicks on notifications, and take the connection as it is.
    pub(crate) fn start_notifications(&mut self, cx: &mut Context<Self>) {
        if self.notifications.is_none() {
            return;
        }
        let state = self.client.connection();
        self.notifications_connection(&state);
        // A later chat of the same account (after signing in again) takes its place.
        let (whose, this) = (self.client.account_key(), cx.weak_entity());
        let all = &mut cx.default_global::<Listening>().0;
        all.retain(|_, shell| shell.upgrade().is_some());
        all.insert(whose, this);
        cx.on_system_notification_response(|response, cx| answered(&response, cx));
        self.notify_rings(cx);
    }

    /// The connection changed: what it catches up on when it comes online is no news.
    pub(crate) fn notifications_connection(&mut self, state: &ConnectionState) {
        (self.news).connection(state, || self.client.caught_up_to());
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        match state {
            ConnectionState::Online => {
                let caught_up = self.client.caught_up_to().into_iter();
                notices.online(caught_up.map(|(ch, seq)| (ch, seq.get())).collect());
            }
            _ => notices.offline(),
        }
    }

    /// Messages arrived in `channel`: a notification if one is for you and you aren't
    /// looking.
    pub(crate) fn notify_messages(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let Some(notices) = self.notifications.as_ref() else {
            return;
        };
        let Some(place) = self.notice_place(channel) else {
            return;
        };
        let Ok(read_to) = self.client.read_up_to(channel) else {
            return;
        };
        let after = Seq::try_from(notices.after(channel, read_to.get())).unwrap_or(read_to);
        let new = match self.client.others_messages_after(channel, after, LOOK_BACK) {
            Ok(new) => new,
            Err(e) => {
                log::warn!("reading new messages for notifications: {e}");
                return;
            }
        };
        if new.is_empty() {
            return;
        }
        let username = self.client.username().to_owned();
        let arrivals: Vec<Arrival> = (new.iter())
            .map(|m| Arrival {
                in_sight: self.reads_in_the_thread(m),
                ..arrival(m, &username, self.client.is_blocked(m.author.id))
            })
            .collect();
        let situation = self.notice_situation();
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        let posts = notices.messages(&place, &arrivals, &situation, Instant::now());
        self.ask_for_attention(&posts, Some(channel), cx);
        self.deliver(posts, cx);
    }

    /// Whether `m` is a reply, sent to the channel too, that you see come in the open thread.
    fn reads_in_the_thread(&self, m: &MessageView) -> bool {
        self.window_active
            && self.thread_in_sight()
            && (self.thread.as_ref()).is_some_and(|open| m.thread_root == Some(open.root))
    }

    /// Calls ringing you changed: notify the new ones, take away those that stopped.
    pub(crate) fn notify_rings(&mut self, cx: &mut Context<Self>) {
        if self.notifications.is_none() {
            return;
        }
        let rings: Vec<Ring> = (self.client.incoming_calls().into_iter())
            .map(|call| {
                let direct = self.directs.iter().find(|d| d.id == call.channel);
                Ring {
                    id: ring_id(&call),
                    caller: person_name(self.client.known_user(call.from).as_ref()),
                    blocked: self.client.is_blocked(call.from),
                    group: (direct.filter(|d| d.others.len() > 1))
                        .map(|d| conversation_name(&d.others)),
                }
            })
            .collect();
        let situation = self.notice_situation();
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        let posts = notices.rings(&rings, &situation);
        self.ask_for_attention(&posts, None, cx);
        self.deliver(posts, cx);
    }

    /// The taskbar button or Dock icon asks for you with `posts`, about `channel`, if the
    /// rules say so.
    fn ask_for_attention(
        &self,
        posts: &[Post],
        channel: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) {
        let workspace = channel.and_then(|channel| self.workspace_of(channel));
        let tone = self.client.tone_in(workspace);
        if rules::asks_for_attention(posts, self.window_active, tone, rules::DOCK) {
            crate::lifecycle::ask_for_attention(cx);
        }
    }

    /// Reminders came due (`newly_due`, each told once on this device) or stopped being
    /// due anywhere (`cleared`): notify the first, take the others' notifications away.
    pub(crate) fn notify_reminders(
        &mut self,
        newly_due: &[ReminderDto],
        cleared: &[MessageId],
        cx: &mut Context<Self>,
    ) {
        if self.notifications.is_none() {
            return;
        }
        let due: Vec<DueReminder> = (newly_due.iter())
            .map(|r| {
                let m = &r.message;
                // A conversation the sidebar doesn't hold yet: the sender's name is enough.
                let at = (self.notice_place(m.channel_id)).map_or(Where::Direct, |p| p.at);
                DueReminder {
                    channel: m.channel_id,
                    message: m.id,
                    sender: person_name(Some(&m.author)),
                    at,
                    content: Content {
                        text: yapp_client_core::format::rendered(&m.body).text,
                        gif: m.gif.is_some(),
                        files: files_said(&m.attachments),
                    },
                }
            })
            .collect();
        let situation = self.notice_situation();
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        let posts = notices.reminders(&due, cleared, &situation);
        self.deliver(posts, cx);
    }

    /// Events you answered start soon (`newly_due`, each told once on this device), or
    /// their reminder is over anywhere (`cleared`).
    pub(crate) fn notify_events(
        &mut self,
        newly_due: &[Arc<EventDto>],
        cleared: &[MessageId],
        cx: &mut Context<Self>,
    ) {
        if self.notifications.is_none() {
            return;
        }
        let now = time::OffsetDateTime::now_utc();
        let due: Vec<DueEvent> = (newly_due.iter())
            .filter_map(|e| {
                let date = e.dates.first()?;
                // A channel the sidebar doesn't hold yet: it's told once, so now, and
                // without where it is.
                let at = (self.notice_place(e.channel_id)).map_or(Where::Direct, |p| p.at);
                Some(DueEvent {
                    channel: e.channel_id,
                    message: e.message_id,
                    name: e.name.clone(),
                    at,
                    when: crate::channel_events::words::when(date, e.minutes, now, &self.tz),
                    started: crate::channel_events::words::has_started(e, now),
                    joins: way_in(e, now, &self.client).map(|way| way.word),
                })
            })
            .collect();
        let situation = self.notice_situation();
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        let posts = notices.events(&due, cleared, &situation);
        self.deliver(posts, cx);
    }

    /// Who is in voice, or which rooms you have a bell on, may have changed: tell of those
    /// someone came into.
    pub(crate) fn ring_room_bells(&mut self, cx: &mut Context<Self>) {
        if self.notifications.is_none() {
            return;
        }
        let bells = self.client.room_bells();
        // Nothing is known of anyone while the connection is down.
        let heard = (self.client.voice_heard()).filter(|_| !bells.is_empty());
        let rooms: Vec<(ChannelId, Option<Room>)> = (heard.iter())
            .flat_map(|heard| bells.iter().map(|room| (*room, self.belled(*room, heard))))
            .collect();
        let situation = self.notice_situation();
        let now = Instant::now();
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        let mut posts = notices.rooms.keep_only(&bells);
        let snapshot = heard.map(|heard| heard.snapshot).unwrap_or_default();
        for (id, room) in rooms {
            posts.extend(match room {
                Some(room) => notices.rooms.look(&room, snapshot, &situation, now),
                None => notices.rooms.lost(id, snapshot),
            });
        }
        self.deliver(posts, cx);
    }

    /// `room` and who is `heard` to be there, if your list has it.
    fn belled(&self, room: ChannelId, heard: &VoiceHeard) -> Option<Room> {
        let Where::Channel { name, workspace } = self.notice_place(room)?.at else {
            return None;
        };
        let there = heard.seats.iter().filter(|seat| seat.channel_id == room);
        let people = there.map(|seat| {
            let known = self.client.known_user(seat.user_id);
            Person {
                user: seat.user_id,
                name: known.map(|user| person_name(Some(&user))),
                blocked: self.client.is_blocked(seat.user_id),
            }
        });
        let may_join = self.client.may_use(room, ChannelUse::Join);
        Some(Room {
            id: room,
            name,
            workspace,
            people: people.collect(),
            joins: may_join.then(|| join_word(room, self.client.my_voice_channel())),
        })
    }

    /// Someone moved you to the voice room `to`, as `line` says.
    pub(crate) fn notify_moved(&self, to: ChannelId, line: String, cx: &mut Context<Self>) {
        if self.notifications.is_some() {
            let post = rules::moved(to, line, self.window_active);
            self.deliver(post.into_iter().collect(), cx);
        }
    }

    /// Someone disconnected you from the voice room `from`, as `line` says.
    pub(crate) fn notify_disconnected(
        &self,
        from: ChannelId,
        line: String,
        cx: &mut Context<Self>,
    ) {
        if self.notifications.is_some() {
            let post = rules::disconnected(from, line, self.window_active);
            self.deliver(post.into_iter().collect(), cx);
        }
    }

    /// The notice of a move to `to` is over: its notification goes.
    pub(crate) fn notification_of_move_over(&self, to: ChannelId, cx: &mut Context<Self>) {
        if self.notifications.is_some() {
            self.deliver(vec![Post::Dismiss(Tag::Moved(to))], cx);
        }
    }

    /// Your call doesn't hear you, and YAPP isn't in front to say so.
    pub(crate) fn notify_not_heard(&self, cx: &mut Context<Self>) {
        if self.notifications.is_some() {
            self.deliver(rules::not_heard(false).into_iter().collect(), cx);
        }
    }

    /// It hears you again, or it's over.
    pub(crate) fn notification_of_silence_over(&self, cx: &mut Context<Self>) {
        if self.notifications.is_some() {
            self.deliver(vec![Post::Dismiss(Tag::NotHeard)], cx);
        }
    }

    /// You read `channel`: its notification goes, once nothing in it is unread.
    pub(crate) fn notification_read(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.unread_of(channel) > 0 {
            return;
        }
        let Some(notices) = self.notifications.as_mut() else {
            return;
        };
        let posts = notices.read(channel);
        self.deliver(posts, cx);
    }

    /// A notification was clicked (YAPP is in front again, unless it was Decline).
    pub(crate) fn notification_clicked(&mut self, click: Click, cx: &mut Context<Self>) {
        match click {
            Click::Open(channel) => {
                if self.notice_place(channel).is_some() {
                    self.forget_place(channel);
                    self.go_and_read(channel, cx);
                }
            }
            // Its ring card shows over whatever is open.
            Click::Show | Click::ShowCall(_) => {}
            Click::Answer(ring) => self.join_voice(ring.channel, cx),
            Click::Decline(ring) => {
                let client = self.client.clone();
                let channel = ring.channel;
                self.voice_job(async move { client.decline_call(channel).await }, cx);
            }
            // Its message, while you can read it there: at its place in the channel, or
            // the channel for a reply only in a thread (opening a thread needs a window).
            Click::Reminder { channel, message } => {
                if self.notice_place(channel).is_some() {
                    let about = self.client.reminder_on(message).map(|r| r.message);
                    let only_in_thread = about.as_ref().filter(|m| m.seq.is_none());
                    let root = only_in_thread.and_then(|m| m.thread_root);
                    self.go_and_read_in(channel, root, cx);
                    if let Some(seq) = about.and_then(|m| m.seq) {
                        self.reveal_remote(channel, message, seq, cx);
                    }
                }
            }
            Click::JoinEvent {
                channel,
                message,
                said,
            } => {
                // Its notification may be from a while ago: it may be over, the channel closed
                // to you, or you in a call that Join didn't speak of. Then it's as good as a
                // click on it.
                let now = time::OffsetDateTime::now_utc();
                let event = self.coming_event(message);
                let way = event.and_then(|e| way_in(&e, now, &self.client));
                match way.filter(|way| way.is_as_said(said)) {
                    Some(way) => self.join_voice(way.room, cx),
                    None => self.notification_clicked(Click::Event { channel, message }, cx),
                }
            }
            // As for an event: only what the button said.
            Click::JoinRoom { room, said } => {
                let word = join_word(room, self.client.my_voice_channel());
                match self.joinable(room) && word == said {
                    true => self.join_voice(room, cx),
                    false => self.notification_clicked(Click::Open(room), cx),
                }
            }
            Click::Event { channel, message } => {
                if self.notice_place(channel).is_some() {
                    self.go_and_read(channel, cx);
                    if let Some(event) = self.coming_event(message) {
                        self.reveal_remote(channel, message, event.message_seq, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn notice_situation(&self) -> Situation {
        Situation {
            me: self.client.user_id(),
            focused: self.window_active,
            // Under a page or a panel, or with a thread in their place, the channel's messages
            // aren't on screen.
            open: (self.channel)
                .filter(|_| !self.chat_put_away() && !self.thread_covers_the_chat()),
            dnd: self.client.my_status() == Status::DoNotDisturb,
            prefs: self.client.notification_prefs(),
        }
    }

    /// `channel` as a notification names it, if the sidebar has it.
    pub(crate) fn notice_place(&self, channel: ChannelId) -> Option<Place> {
        if let Some(d) = self.directs.iter().find(|d| d.id == channel) {
            let at = match d.others.as_slice() {
                [_] => Where::Direct,
                others => Where::Group(conversation_name(others)),
            };
            return Some(Place {
                channel,
                at,
                muted: d.muted,
            });
        }
        self.workspaces.iter().find_map(|w| {
            let c = w.channels.iter().find(|c| c.id == channel)?;
            Some(Place {
                channel,
                at: Where::Channel {
                    name: c.name.clone(),
                    workspace: w.name.clone(),
                },
                muted: c.muted,
            })
        })
    }
}

/// Which call a ring is: its conversation and when it started ringing.
fn ring_id(call: &IncomingCall) -> RingId {
    let since_ms = call.since.unix_timestamp_nanos() / 1_000_000;
    RingId {
        channel: call.channel,
        since_ms: i64::try_from(since_ms).unwrap_or_default(),
    }
}

fn ring_ids(calls: &[IncomingCall]) -> Vec<RingId> {
    calls.iter().map(ring_id).collect()
}

/// A held message as the rules see it.
pub(crate) fn arrival(m: &MessageView, username: &str, blocked: bool) -> Arrival {
    Arrival {
        seq: m.seq.map(Seq::get),
        author: m.author.id,
        sender: person_name(Some(&m.author)),
        blocked,
        mentions_you: m.mentions(username),
        call_record: m.call.is_some(),
        silent: m.silent,
        in_sight: false,
        content: Content {
            // As it shows: a notification has no bold or links, so no markup either.
            text: yapp_client_core::format::rendered(&m.body).text,
            gif: m.gif.is_some(),
            files: files_said(&m.attachments),
        },
    }
}
