//! Voice from the client (M2a slice 1): voice channels, who is in them, joining,
//! leaving, mute and deafen. No audio yet.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    let up = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
}

/// Create a public voice channel in ws_a as `c`, and wait out the reconnect that
/// follows (new channels change what the creator's devices subscribe to).
async fn voice_channel(env: &Env, c: &ClientHandle, name: &str) -> ChannelId {
    let mut events = c.events();
    let id = c
        .create_channel(env.s.ws_a, name, ChannelKind::Public, ChannelMedium::Voice)
        .await
        .unwrap();
    let back = async {
        let mut dropped = false;
        loop {
            match events.recv().await.unwrap() {
                ClientEvent::Connection(ConnectionState::Offline { .. }) => dropped = true,
                ClientEvent::Connection(ConnectionState::Online) if dropped => return,
                _ => {}
            }
        }
    };
    tokio::time::timeout(T, back).await.expect("reconnected");
    id
}

fn people_in(c: &ClientHandle, channel: ChannelId) -> Vec<(UserId, bool, bool)> {
    c.voice_in(channel)
        .iter()
        .map(|s| (s.user_id, s.self_mute, s.self_deaf))
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_muting_and_leaving_show_on_both_devices(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let lounge = voice_channel(&env, &alice, "lounge").await;
    let listed = alice.workspaces().unwrap();
    let summary = listed
        .iter()
        .flat_map(|w| &w.channels)
        .find(|c| c.id == lounge)
        .unwrap();
    assert_eq!(summary.medium, ChannelMedium::Voice);
    // bob reconnects for the new channel; wait until he can see it.
    let sees = || async {
        bob.workspaces()
            .unwrap()
            .iter()
            .flat_map(|w| &w.channels)
            .any(|c| c.id == lounge)
            && bob.connection() == ConnectionState::Online
    };
    assert!(eventually(T, sees).await);

    alice.join_voice(lounge).await.unwrap();
    assert_eq!(alice.my_voice_channel(), Some(lounge), "at once");
    let a = env.s.alice;
    let shown = || async { people_in(&bob, lounge) == vec![(a, false, false)] };
    assert!(eventually(T, shown).await, "live on bob's device");
    let named = || async { bob.known_user(a).is_some_and(|u| u.username == "alice") };
    assert!(
        eventually(T, named).await,
        "bob's device learns who that is"
    );

    alice.set_self_deaf(true).await.unwrap();
    assert_eq!(
        people_in(&alice, lounge),
        vec![(a, true, true)],
        "deafened is muted"
    );
    let shown = || async { people_in(&bob, lounge) == vec![(a, true, true)] };
    assert!(eventually(T, shown).await);
    alice.set_self_deaf(false).await.unwrap();
    assert_eq!(
        people_in(&alice, lounge),
        vec![(a, false, false)],
        "back to unmuted"
    );

    alice.leave_voice().await.unwrap();
    assert_eq!(alice.my_voice_channel(), None);
    let gone = || async { people_in(&bob, lounge).is_empty() };
    assert!(eventually(T, gone).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn mute_chosen_outside_voice_applies_when_joining(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let lounge = voice_channel(&env, &alice, "lounge").await;
    alice.set_self_mute(true).await.unwrap();
    assert!(alice.voice_choice().self_mute);
    alice.join_voice(lounge).await.unwrap();
    assert_eq!(people_in(&alice, lounge), vec![(env.s.alice, true, false)]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restarted_server_forgets_voice_and_so_does_the_client(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let lounge = voice_channel(&env, &alice, "lounge").await;
    alice.join_voice(lounge).await.unwrap();
    env.stop_server().await;
    let forgotten = || async { alice.voice_in(lounge).is_empty() };
    assert!(eventually(T, forgotten).await, "unknown while disconnected");
    env.start_server().await;
    online(&alice).await;
    // The new server holds no seats; the snapshot says so.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(alice.my_voice_channel(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_on_this_device_comes_with_a_media_pass(pool: PgPool) {
    use yapp_server::app::{Media, MediaConfig, MediaSecret};
    let media = Media::new(MediaConfig {
        public_url: "wss://media.example.test".into(),
        // Nothing listens here: removals fail and are logged, which this test ignores.
        api_url: "http://127.0.0.1:9".into(),
        api_key: "key".into(),
        api_secret: MediaSecret::new("secret".into()),
    })
    .unwrap();
    let config = yapp_server::app::Config {
        media: Some(std::sync::Arc::new(media)),
        ..support::server_config()
    };
    let env = Env::with_config(pool, config).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert!(alice.media_grant().await.unwrap().is_none(), "not in voice");

    let ch = voice_channel(&env, &alice, "talk").await;
    alice.join_voice(ch).await.unwrap();
    let pass = alice.media_grant().await.unwrap().expect("a pass");
    assert_eq!(pass.room, ch.to_string());
    assert_eq!(pass.url, "wss://media.example.test");
    let again = alice
        .media_grant()
        .await
        .unwrap()
        .expect("another, from the server");
    assert_eq!(again.room, pass.room);

    alice.leave_voice().await.unwrap();
    assert!(alice.media_grant().await.unwrap().is_none(), "out of voice");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_device_knows_when_your_seat_moves_to_another(pool: PgPool) {
    let env = Env::new(pool).await;
    let laptop = env.client("alice").await;
    let desktop = ClientHandle::login(
        env.config(env.origin(), "alice-desktop"),
        "alice",
        support::PW,
    )
    .await
    .unwrap();
    online(&laptop).await;
    online(&desktop).await;
    let lounge = voice_channel(&env, &laptop, "lounge").await;
    // The desktop reconnects too (its subscriptions changed): join once it's back.
    let join = |c: &ClientHandle| {
        let c = c.clone();
        move || {
            let c = c.clone();
            async move { c.join_voice(lounge).await.is_ok() }
        }
    };

    assert!(eventually(T, join(&laptop)).await);
    assert_eq!(laptop.voice_here(), Some(lounge));
    let elsewhere = || async { desktop.my_voice_channel() == Some(lounge) };
    assert!(eventually(T, elsewhere).await);
    assert_eq!(desktop.voice_here(), None, "the seat is on the laptop");

    // Same room, other device: nobody left, but the seat moved.
    assert!(eventually(T, join(&desktop)).await);
    assert_eq!(desktop.voice_here(), Some(lounge));
    let moved = || async { laptop.voice_here().is_none() };
    assert!(eventually(T, moved).await, "the laptop hears it moved");
    assert_eq!(laptop.my_voice_channel(), Some(lounge), "still in voice");

    desktop.leave_voice().await.unwrap();
    assert_eq!(desktop.voice_here(), None);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn push_to_talk_is_kept_on_this_device_and_gates_the_microphone(pool: PgPool) {
    use yapp_client_core::VoiceInput;
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    assert_eq!(alice.voice_input(), VoiceInput::Open, "open mic by default");
    assert_eq!(alice.push_to_talk_key(), None);
    alice.set_voice_input(VoiceInput::PushToTalk).await.unwrap();
    alice.set_push_to_talk_key(Some("f13")).await.unwrap();
    assert_eq!(alice.voice_input(), VoiceInput::PushToTalk);
    assert_eq!(alice.push_to_talk_key().as_deref(), Some("f13"));

    let lounge = voice_channel(&env, &alice, "lounge").await;
    alice.join_voice(lounge).await.unwrap();
    assert!(!alice.mic_open(), "nothing held");
    let mut events = alice.events();
    alice.set_talking(true);
    assert!(alice.mic_open());
    let told = tokio::time::timeout(T, async {
        while events.recv().await.unwrap() != ClientEvent::VoiceChanged {}
    });
    told.await.expect("the change is announced");
    alice.leave_voice().await.unwrap();
    assert!(!alice.mic_open(), "out of voice");
    alice.join_voice(lounge).await.unwrap();
    assert!(!alice.mic_open(), "leaving let go of the key");

    // A key-up the app ignores (the mode changed while held) mustn't leave it held.
    alice.set_talking(true);
    alice.set_voice_input(VoiceInput::Open).await.unwrap();
    alice.set_voice_input(VoiceInput::PushToTalk).await.unwrap();
    assert!(!alice.mic_open(), "changing the mode let go of the key");
    alice.set_talking(true);
    alice.set_push_to_talk_key(Some("f14")).await.unwrap();
    assert!(!alice.mic_open(), "so did changing the key");
}
