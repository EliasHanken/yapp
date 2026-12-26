//! Events from the client (`events.v1`): one is made, answered, moved and cancelled, and
//! everyone who reads the channel sees it on its message and in what's coming; what's yours
//! is on your other devices; a reminder is told once a device and shows in Activity until
//! it's put away; what's coming is there before connecting.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually, gone_offline, server_config};
use time::OffsetDateTime;
use tokio::sync::broadcast::Receiver;
use yapp_client_core::{
    ClientError, ClientEvent, ClientHandle, ConnectionState, InboxAbout, InboxKey, SearchScope,
};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ClientMessageId, EventMakers, MessageId, RemindBefore,
};
use yapp_protocol::channel_access::SetChannelAccessRequest;
use yapp_protocol::channel_events::{EventDay, EventDto, EventInput, EventTimeDto, MyEventDto};
use yapp_protocol::inbox::InboxKind;
use yapp_server::app::Config;

/// Generous: a loaded computer can stall for seconds, and a passing test never waits it.
const PATIENCE: Duration = Duration::from_secs(20);

async fn online(clients: &[&ClientHandle]) {
    for c in clients {
        let is = || async { c.connection() == ConnectionState::Online };
        assert!(eventually(PATIENCE, is).await);
    }
}

fn quick() -> Config {
    Config {
        scheduled_every: Duration::from_millis(50),
        ..server_config()
    }
}

/// Board games in `hours` hours, an hour long.
fn games(hours: i64) -> EventInput {
    let at = OffsetDateTime::now_utc() + time::Duration::hours(hours);
    EventInput {
        name: "Board games".into(),
        text: "Bring snacks".into(),
        starts: EventTimeDto {
            day: at.date(),
            clock: time::Time::from_hms(at.hour(), at.minute(), 0).unwrap(),
            zone: "Etc/UTC".into(),
        },
        minutes: 60,
        voice_channel: None,
    }
}

async fn make(c: &ClientHandle, channel: ChannelId, event: EventInput) -> MessageId {
    (c.make_event(channel, ClientMessageId::new(), event).await).unwrap()
}

/// The event of `message` on its card.
fn card(c: &ClientHandle, channel: ChannelId, message: MessageId) -> Option<Arc<EventDto>> {
    let timeline = c.open_channel(channel).ok()?;
    let rows = timeline.rows(0..timeline.len()).ok()?;
    let row = rows.into_iter().find(|m| m.id == Some(message))?;
    row.event.map(|held| c.event_shown(&held))
}

fn coming(c: &ClientHandle, message: MessageId) -> Option<Arc<EventDto>> {
    (c.coming_events()?.into_iter()).find(|e| e.message_id == message)
}

fn day_of(event: &EventDto) -> EventDay {
    EventDay(event.dates[0].day)
}

/// Wait until `c` shows the event of `message` so, on its card and in what's coming.
async fn shows(
    c: &ClientHandle,
    channel: ChannelId,
    message: MessageId,
    so: impl Fn(&EventDto, &MyEventDto) -> bool,
) {
    let so = &so;
    let is = |e: Option<Arc<EventDto>>| {
        e.is_some_and(|e| so(&e, e.mine.as_ref().unwrap_or(&MyEventDto::default())))
    };
    let both = || async move { is(card(c, channel, message)) && is(coming(c, message)) };
    assert!(
        eventually(PATIENCE, both).await,
        "card {:?}, coming {:?}",
        card(c, channel, message),
        coming(c, message)
    );
}

/// What `events` told of events until it was quiet for a while: the messages of those
/// newly due, and of those cleared.
async fn told(events: &mut Receiver<ClientEvent>) -> (Vec<MessageId>, Vec<MessageId>) {
    let (mut due, mut gone) = (Vec::new(), Vec::new());
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_millis(700), events.recv()).await {
        if let ClientEvent::EventsChanged { newly_due, cleared } = ev {
            due.extend(newly_due.iter().map(|e| e.message_id));
            gone.extend(cleared);
        }
    }
    (due, gone)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_event_is_made_answered_moved_and_cancelled_before_everyone(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let laptop = ClientHandle::login(env.config(env.origin(), "bob-laptop"), "bob", PW, None)
        .await
        .unwrap();
    online(&[&alice, &bob, &laptop]).await;
    let ch = env.s.a_general;
    assert!(alice.server_has_events() && bob.may_make_events(env.s.ws_a));
    let made = make(&alice, ch, games(2)).await;
    for c in [&bob, &laptop] {
        shows(c, ch, made, |e, mine| {
            e.name == "Board games" && *mine == MyEventDto::default()
        })
        .await;
    }
    // Whoever makes one is interested in it.
    shows(&alice, ch, made, |_, mine| mine.interested).await;

    let event = card(&bob, ch, made).unwrap();
    bob.set_event_going(&event, day_of(&event), true)
        .await
        .unwrap();
    let going =
        |e: &EventDto, mine: &MyEventDto| e.dates[0].going_count == 1 && mine.going == [day_of(e)];
    assert!(going(
        &card(&bob, ch, made).unwrap(),
        coming(&bob, made).unwrap().mine.as_ref().unwrap()
    ));
    shows(&laptop, ch, made, going).await;
    shows(&alice, ch, made, |e, mine| {
        e.dates[0].going_count == 1 && mine.going.is_empty()
    })
    .await;
    let people = alice.event_people(&event, day_of(&event)).await.unwrap();
    assert_eq!(people.iter().map(|p| p.id).collect::<Vec<_>>(), [env.s.bob]);

    // Moved: nobody is going until they say it again, and Bob is told.
    let event = card(&alice, ch, made).unwrap();
    alice.change_event(&event, games(5)).await.unwrap();
    // A yes from before the move is no yes to the new time.
    let late = bob.set_event_going(&event, day_of(&event), true).await;
    assert!(matches!(late, Err(ClientError::Refused(_))), "{late:?}");
    for c in [&bob, &laptop] {
        shows(c, ch, made, |e, mine| {
            e.dates[0].going_count == 0 && mine.asked_again == [day_of(e)] && mine.going.is_empty()
        })
        .await;
        let news = || async {
            c.inbox().new.iter().any(|row| {
                matches!(&row.about, InboxAbout::Message(item)
                    if item.kind == InboxKind::EventMoved && item.message.id == made)
            })
        };
        assert!(eventually(PATIENCE, news).await);
    }
    // A change to one that changed meanwhile is refused.
    assert!(alice.change_event(&event, games(6)).await.is_err());

    let event = card(&alice, ch, made).unwrap();
    alice.cancel_event(&event).await.unwrap();
    for c in [&alice, &bob, &laptop] {
        shows(c, ch, made, |e, _| e.cancelled).await;
    }
    // Deleted, it's gone from what's coming, and those who knew it are told.
    alice.delete_message(ch, made).await.unwrap();
    for c in [&alice, &bob, &laptop] {
        assert!(eventually(PATIENCE, || async { coming(c, made).is_none() }).await);
    }
    let removed = || async {
        let inbox = bob.inbox();
        let row = inbox.row(InboxKey::Message(made));
        row.is_some_and(|r| {
            matches!(&r.about, InboxAbout::Message(item) if item.kind == InboxKind::EventRemoved)
        })
    };
    assert!(eventually(PATIENCE, removed).await, "{:?}", bob.inbox());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reminder_is_told_once_a_device_and_put_away_on_all(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let laptop = ClientHandle::login(env.config(env.origin(), "bob-laptop"), "bob", PW, None)
        .await
        .unwrap();
    online(&[&alice, &bob, &laptop]).await;
    let ch = env.s.a_general;
    let made = make(&alice, ch, games(2)).await;
    shows(&bob, ch, made, |_, _| true).await;
    let (mut desk_events, mut laptop_events) = (bob.events(), laptop.events());
    let event = card(&bob, ch, made).unwrap();
    bob.set_event_interest(&event, true, RemindBefore::Hour)
        .await
        .unwrap();
    assert_eq!(told(&mut desk_events).await.0, [], "not yet");
    // An hour before comes.
    sqlx::query("UPDATE channel_event_reminders SET remind_at = now()")
        .execute(&env.pool)
        .await
        .unwrap();
    let key = InboxKey::Event(made);
    for c in [&bob, &laptop] {
        assert!(eventually(PATIENCE, || async { c.inbox().row(key).is_some() }).await);
    }
    assert_eq!(told(&mut desk_events).await.0, [made]);
    assert_eq!(told(&mut laptop_events).await.0, [made]);
    // Its going up by one more doesn't tell it again.
    let event = card(&alice, ch, made).unwrap();
    alice
        .set_event_going(&event, day_of(&event), true)
        .await
        .unwrap();
    shows(&bob, ch, made, |e, _| e.dates[0].going_count == 1).await;
    assert_eq!(told(&mut desk_events).await.0, [], "once");

    bob.finish_inbox_row(key).await.unwrap();
    assert!(bob.inbox().row(key).is_none(), "at once, here");
    let away = || async { laptop.inbox().row(key).is_none() };
    assert!(eventually(PATIENCE, away).await);
    assert_eq!(told(&mut laptop_events).await, (vec![], vec![made]));
}

/// Bob is reminded of an event in #general, which then closes to him.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_event_and_its_reminder_go_with_the_channel(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let ch = env.s.a_general;
    let made = make(&alice, ch, games(2)).await;
    shows(&bob, ch, made, |_, _| true).await;
    let mut events = bob.events();
    let event = card(&bob, ch, made).unwrap();
    bob.set_event_interest(&event, true, RemindBefore::Hour)
        .await
        .unwrap();
    sqlx::query("UPDATE channel_event_reminders SET remind_at = now()")
        .execute(&env.pool)
        .await
        .unwrap();
    let key = InboxKey::Event(made);
    assert!(eventually(PATIENCE, || async { bob.inbox().row(key).is_some() }).await);
    assert_eq!(told(&mut events).await.0, [made]);

    let now = alice.channel_access(ch).await.unwrap();
    let closed = SetChannelAccessRequest {
        from: now.version,
        everyone: false,
        roles: Vec::new(),
        add: Vec::new(),
        limits: Vec::new(),
    };
    alice.set_channel_access(ch, &closed).await.unwrap();
    let gone = || async { coming(&bob, made).is_none() && bob.inbox().row(key).is_none() };
    assert!(eventually(PATIENCE, gone).await);
    assert_eq!(told(&mut events).await.1, [made], "its notification too");
}

/// Bob blocks Alice, having said he's interested in one of her two events.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn blocking_a_maker_hides_their_events_but_not_your_plans(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let ch = env.s.a_general;
    let (plan, other) = (
        make(&alice, ch, games(2)).await,
        make(&alice, ch, games(3)).await,
    );
    for made in [plan, other] {
        shows(&bob, ch, made, |_, _| true).await;
    }
    let event = card(&bob, ch, plan).unwrap();
    bob.set_event_interest(&event, true, RemindBefore::Hour)
        .await
        .unwrap();
    bob.block(env.s.alice).await.unwrap();
    assert!(coming(&bob, plan).is_some() && coming(&bob, other).is_none());
    let held = card(&bob, ch, other).unwrap();
    assert!(bob.event_is_hidden(&held));

    let mut events = bob.events();
    sqlx::query("UPDATE channel_event_reminders SET remind_at = now()")
        .execute(&env.pool)
        .await
        .unwrap();
    let named = tokio::time::timeout(PATIENCE, async {
        loop {
            if let ClientEvent::EventsChanged { newly_due, .. } = events.recv().await.unwrap()
                && let Some(due) = newly_due.first()
            {
                assert_eq!((newly_due.len(), due.message_id), (1, plan));
                break due.name.clone();
            }
        }
    });
    assert_eq!(named.await.unwrap(), "", "not in its maker's words");
    let key = InboxKey::Event(plan);
    assert!(eventually(PATIENCE, || async { bob.inbox().row(key).is_some() }).await);
    bob.put_event_reminder_away(&event).await.unwrap();
    assert_eq!(told(&mut events).await, (vec![], vec![plan]));

    bob.unblock(env.s.alice).await.unwrap();
    assert!(coming(&bob, other).is_some());
}

/// Two events with the same word, one of them your plan; then you block their maker.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_search_doesnt_find_an_event_thats_hidden(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let ch = env.s.a_general;
    let (plan, other) = (
        make(&alice, ch, games(2)).await,
        make(&alice, ch, games(3)).await,
    );
    for made in [plan, other] {
        shows(&bob, ch, made, |_, _| true).await;
    }
    let event = card(&bob, ch, plan).unwrap();
    bob.set_event_interest(&event, true, RemindBefore::Hour)
        .await
        .unwrap();
    let here = |c: &ClientHandle| c.search("Board games", 10).unwrap().len();
    let there = async |c: &ClientHandle| -> Vec<MessageId> {
        let found = c.search_messages("Board games", SearchScope::default(), None);
        found.await.unwrap().messages.iter().map(|m| m.id).collect()
    };
    assert_eq!((here(&bob), there(&bob).await), (2, vec![other, plan]));
    bob.block(env.s.alice).await.unwrap();
    assert_eq!((here(&bob), there(&bob).await), (1, vec![plan]));
}

/// Reminded of an event in a private channel, Bob is taken out of it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reminder_is_over_when_its_channel_is_lost(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let ch = env.s.a_private;
    alice.add_channel_member(ch, env.s.bob).await.unwrap();
    let made = make(&alice, ch, games(2)).await;
    assert!(eventually(PATIENCE, || async { coming(&bob, made).is_some() }).await);
    let event = coming(&bob, made).unwrap();
    bob.set_event_interest(&event, true, RemindBefore::Hour)
        .await
        .unwrap();
    let mut events = bob.events();
    sqlx::query("UPDATE channel_event_reminders SET remind_at = now()")
        .execute(&env.pool)
        .await
        .unwrap();
    let key = InboxKey::Event(made);
    assert!(eventually(PATIENCE, || async { bob.inbox().row(key).is_some() }).await);
    assert_eq!(told(&mut events).await, (vec![made], vec![]));
    alice.remove_channel_member(ch, env.s.bob).await.unwrap();
    assert!(eventually(PATIENCE, || async { coming(&bob, made).is_none() }).await);
    assert_eq!(told(&mut events).await, (vec![], vec![made]));
}

/// The event stays, in a channel Bob reads; the voice channel it's in is closed to him.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_voice_channel_thats_lost_is_no_longer_an_events(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let (ws, private, voice) = (env.s.ws_a, ChannelKind::Private, ChannelMedium::Voice);
    let den = alice.create_channel(ws, "den", private, voice).await;
    let den = den.unwrap();
    alice.add_channel_member(den, env.s.bob).await.unwrap();
    let event = EventInput {
        voice_channel: Some(den),
        ..games(2)
    };
    let made = make(&alice, env.s.a_general, event).await;
    let room = || coming(&bob, made).and_then(|e| bob.event_room(&e));
    assert!(eventually(PATIENCE, || async { room() == Some(den) }).await);
    alice.remove_channel_member(den, env.s.bob).await.unwrap();
    let unseen = |e: &EventDto| {
        let mine = e.mine.as_ref();
        e.in_voice && mine.is_some_and(|m| m.voice_channel.is_none())
    };
    let gone = || async { coming(&bob, made).is_some_and(|e| unseen(&e)) };
    assert!(eventually(PATIENCE, gone).await, "read again");
    assert_eq!(room(), None);
}

/// Alice's screen still has the event as it was before it was changed elsewhere.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_change_says_what_the_event_is_now(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let alice = env.client("alice").await;
    online(&[&alice]).await;
    let ch = env.s.a_general;
    let made = make(&alice, ch, games(2)).await;
    let old = card(&alice, ch, made).unwrap();
    assert_eq!(alice.changed_since(&old), None);
    let film = EventInput {
        name: "Film".into(),
        starts: old.starts.clone(),
        ..games(2)
    };
    alice.change_event(&old, film).await.unwrap();
    assert!(alice.change_event(&old, games(6)).await.is_err());
    let now = alice.changed_since(&old).unwrap();
    assert_eq!((now.name.as_str(), now.version), ("Film", old.version + 1));
    alice.change_event(&now, games(6)).await.unwrap();
    alice.cancel_event(&now).await.unwrap();
    assert_eq!(
        alice.changed_since(&now),
        None,
        "there's nothing to go on from"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whats_coming_is_there_before_connecting(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let bob = env.client("bob").await;
    online(&[&bob]).await;
    let ch = env.s.a_general;
    let made = make(&bob, ch, games(2)).await;
    let event = card(&bob, ch, made).unwrap();
    bob.set_event_going(&event, day_of(&event), true)
        .await
        .unwrap();
    env.stop_server().await;
    gone_offline(&[&bob]).await;
    drop(bob);
    let again = ClientHandle::restore(env.config(env.origin(), "bob"))
        .await
        .unwrap()
        .unwrap();
    assert!(again.server_has_events());
    let event = coming(&again, made).unwrap();
    assert_eq!(event.mine.as_ref().unwrap().going, [day_of(&event)]);
    let answer = again.set_event_going(&event, day_of(&event), false).await;
    assert!(answer.is_err(), "answering needs a connection");
    assert_eq!(coming(&again, made).unwrap(), event, "and changes nothing");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_workspace_says_who_makes_them(pool: PgPool) {
    let env = Env::with_config(pool, quick()).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&[&alice, &bob]).await;
    let ws = env.s.ws_a;
    assert_eq!(alice.event_makers(ws).await.unwrap(), EventMakers::Everyone);
    assert!(bob.event_makers(ws).await.is_err());
    let who = alice.set_event_makers(ws, EventMakers::Moderators).await;
    assert_eq!(who.unwrap(), EventMakers::Moderators);
    assert!(alice.may_make_events(ws));
    assert!(eventually(PATIENCE, || async { !bob.may_make_events(ws) }).await);
    let refused = (bob.make_event(env.s.a_general, ClientMessageId::new(), games(1))).await;
    assert!(refused.is_err());
}
