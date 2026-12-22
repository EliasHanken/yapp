//! A profile's extras from the client (`profile_extras.v1`): a status sentence others
//! see arrive live, local time kept up to date, and a colour.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, PW, eventually};
use time::OffsetDateTime;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{Presence, ProfileColour};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
    assert!(
        eventually(T, || async { c.server_has_profile_extras() }).await,
        "this server has the feature"
    );
}

fn in_minutes(m: i64) -> OffsetDateTime {
    (OffsetDateTime::now_utc() + time::Duration::minutes(m))
        .replace_nanosecond(0)
        .unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_status_sentence_reaches_colleagues_and_your_devices_live(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let phone = ClientHandle::login(env.config(env.origin(), "alice-phone"), "alice", PW, None)
        .await
        .unwrap();
    for c in [&alice, &bob, &phone] {
        online(c).await;
    }
    let a = alice.user_id();
    assert!(
        eventually(T, || async {
            bob.status_of(a) == yapp_domain::Status::Online
        })
        .await
    );
    let mut events = bob.events();

    let until = in_minutes(30);
    let mine = alice
        .set_status_text(" In a meeting ", Some(until))
        .await
        .unwrap();
    let sentence = mine.status_text.unwrap();
    assert_eq!(
        (sentence.text.as_str(), sentence.clear_at),
        ("In a meeting", Some(until))
    );
    assert_eq!(
        alice.status_text_of(a),
        Some(sentence.clone()),
        "yours, at once"
    );
    assert!(
        eventually(T, || async {
            bob.status_text_of(a) == Some(sentence.clone())
        })
        .await,
        "bob sees it arrive without asking"
    );
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(event, ClientEvent::PresenceChanged);
    }
    assert!(told, "bob's app is told to redraw");
    assert!(
        eventually(T, || async {
            phone.status_text_of(a) == Some(sentence.clone())
        })
        .await,
        "and so does alice's other device"
    );

    alice.set_presence(Presence::Invisible).await.unwrap();
    assert!(
        eventually(T, || async { bob.status_text_of(a).is_none() }).await,
        "invisible hides it"
    );
    assert!(alice.status_text_of(a).is_some(), "not from yourself");
    alice.set_presence(Presence::Online).await.unwrap();
    assert!(eventually(T, || async { bob.status_text_of(a).is_some() }).await);

    alice.clear_status_text().await.unwrap();
    assert_eq!(alice.status_text_of(a), None);
    assert!(eventually(T, || async { bob.status_text_of(a).is_none() }).await);
    assert!(eventually(T, || async { phone.status_text_of(a).is_none() }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_sentence_set_before_connecting_is_known_after(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    alice.set_status_text("Back Monday", None).await.unwrap();
    let phone = ClientHandle::login(env.config(env.origin(), "alice-phone"), "alice", PW, None)
        .await
        .unwrap();
    online(&phone).await;
    let me = phone.user_id();
    assert!(
        eventually(T, || async {
            phone.status_text_of(me).map(|s| s.text).as_deref() == Some("Back Monday")
        })
        .await,
        "a new device learns your own sentence on connecting"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn sentences_that_dont_fit_are_refused_before_sending(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    for (text, end) in [
        ("", None),
        ("two\nlines", None),
        (&*"a".repeat(81), None),
        ("late", Some(in_minutes(-1))),
    ] {
        let r = alice.set_status_text(text, end).await;
        assert!(
            matches!(r, Err(ClientError::InvalidProfile(_))),
            "{text:?}: {r:?}"
        );
    }
    let r = alice.set_colour(Some(ProfileColour::Unknown)).await;
    assert!(matches!(r, Err(ClientError::InvalidProfile(_))), "{r:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn local_time_is_shared_and_follows_the_clock(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let a = alice.user_id();
    assert!(!alice.local_time_on(), "off by default");
    assert_eq!(bob.profile(a).await.unwrap().utc_offset_minutes, None);

    alice.pretend_utc_offset(Some(60));
    let mine = alice.set_local_time(true).await.unwrap();
    assert_eq!(mine.utc_offset_minutes, Some(60));
    assert!(alice.local_time_on());
    assert_eq!(bob.profile(a).await.unwrap().utc_offset_minutes, Some(60));

    // Summer time starts: the minute's check sends the new offset.
    alice.pretend_utc_offset(Some(120));
    alice.check_local_time_now().await;
    assert_eq!(bob.profile(a).await.unwrap().utc_offset_minutes, Some(120));

    let mine = alice.set_local_time(false).await.unwrap();
    assert_eq!(mine.utc_offset_minutes, None);
    assert!(!alice.local_time_on());
    alice.pretend_utc_offset(Some(180));
    alice.check_local_time_now().await;
    assert_eq!(
        bob.profile(a).await.unwrap().utc_offset_minutes,
        None,
        "nothing is sent while it's off"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_colour_and_here_since_show_on_your_profile(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let a = alice.user_id();
    let seen = bob.profile(a).await.unwrap();
    assert_eq!(seen.colour, None, "none chosen: the app picks one");
    let since = seen.here_since.expect("here since");
    assert!(since <= OffsetDateTime::now_utc());
    assert_eq!((since.hour(), since.minute()), (0, 0), "a day");

    alice.set_colour(Some(ProfileColour::Violet)).await.unwrap();
    assert_eq!(
        bob.profile(a).await.unwrap().colour,
        Some(ProfileColour::Violet)
    );
    alice.set_colour(None).await.unwrap();
    assert_eq!(bob.profile(a).await.unwrap().colour, None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn local_time_turned_off_on_another_device_stops_this_one_sending(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    alice.pretend_utc_offset(Some(60));
    alice.set_local_time(true).await.unwrap();
    let phone = ClientHandle::login(env.config(env.origin(), "alice-phone"), "alice", PW, None)
        .await
        .unwrap();
    online(&phone).await;
    assert!(
        eventually(T, || async { phone.local_time_on() }).await,
        "the phone learns it's on when it connects"
    );

    alice.set_local_time(false).await.unwrap();
    // The phone hasn't heard; its clock moves and its minute's check sends the offset,
    // which the server refuses: local time is off.
    phone.pretend_utc_offset(Some(120));
    phone.check_local_time_now().await;
    assert!(
        !phone.local_time_on(),
        "a refusal says it's off: the phone stops sending every minute"
    );
    assert_eq!(
        alice
            .profile(alice.user_id())
            .await
            .unwrap()
            .utc_offset_minutes,
        None
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn your_colour_is_known_on_this_device(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert_eq!(alice.my_colour(), None);
    alice.set_colour(Some(ProfileColour::Teal)).await.unwrap();
    assert_eq!(alice.my_colour(), Some(ProfileColour::Teal), "at once");
    let phone = ClientHandle::login(env.config(env.origin(), "alice-phone"), "alice", PW, None)
        .await
        .unwrap();
    online(&phone).await;
    assert!(
        eventually(T, || async {
            phone.my_colour() == Some(ProfileColour::Teal)
        })
        .await,
        "a new device learns it on connecting"
    );
}
