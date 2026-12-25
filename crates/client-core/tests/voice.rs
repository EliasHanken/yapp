//! Voice from the client (M2a slice 1): voice channels, who is in them, joining,
//! leaving, mute and deafen. No audio yet.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, eventually};
use url::Url;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};
use yapp_protocol::share::{MediaSource, ShareDto, ShareKind};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    let up = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(T, up).await);
}

/// Create a public voice channel in ws_a as `c`. Open connections are subscribed to it
/// before this returns (`directory.v1`), so there is no reconnect to wait for.
async fn voice_channel(env: &Env, c: &ClientHandle, name: &str) -> ChannelId {
    c.create_channel(env.s.ws_a, name, ChannelKind::Public, ChannelMedium::Voice)
        .await
        .unwrap()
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

    // Who's in the channel reaches alice's own device from the server too.
    let mine = || async { people_in(&alice, lounge) == vec![(a, false, false)] };
    assert!(eventually(T, mine).await, "alice's device shows her");
    alice.set_self_deaf(true).await.unwrap();
    assert_eq!(
        people_in(&alice, lounge),
        vec![(a, true, true)],
        "deafened is muted, at once"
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
    support::gone_offline(&[&alice]).await;
    let forgotten = || async { alice.voice_in(lounge).is_empty() };
    assert!(eventually(T, forgotten).await, "unknown while disconnected");
    env.start_server().await;
    support::back_online(&[&alice]).await;
    // The new server holds no seats; the snapshot says so.
    let out = || async { alice.my_voice_channel().is_none() };
    assert!(eventually(T, out).await, "out of voice");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_on_this_device_comes_with_a_media_pass(pool: PgPool) {
    use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
    let media = LiveKit::new(LiveKitConfig {
        public_url: "wss://media.example.test".into(),
        // Nothing listens here: removals fail and are logged, which this test ignores.
        api_url: "http://127.0.0.1:9".into(),
        api_key: "key".into(),
        api_secret: ApiSecret::new("secret".into()),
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
    assert!(
        pass.sources.contains(&MediaSource::ScreenShare),
        "the pass says this device may share"
    );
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
        None,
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
    // The seat frame and the roster can land a moment apart (a device's snapshot on
    // reconnect is read separately from its seat), so wait for both.
    let moved =
        || async { laptop.voice_here().is_none() && laptop.my_voice_channel() == Some(lounge) };
    assert!(
        eventually(T, moved).await,
        "the laptop hears the seat moved, and you're still in voice"
    );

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

    alice.set_push_to_talk_key(None).await.unwrap();
    assert_eq!(alice.push_to_talk_key(), None, "the key can be cleared");
}

/// What `c` shows `user` sharing in `channel`, if anything.
fn share_of(c: &ClientHandle, channel: ChannelId, user: UserId) -> Option<ShareDto> {
    let state = c
        .voice_in(channel)
        .into_iter()
        .find(|s| s.user_id == user)?;
    state.sharing
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn sharing_shows_on_everyones_devices_and_ends_with_the_call(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let lounge = voice_channel(&env, &alice, "lounge").await;
    assert!(
        matches!(
            alice.start_sharing(Some(ShareKind::Window)).await,
            Err(ClientError::NotFound)
        ),
        "not in a call"
    );
    alice.join_voice(lounge).await.unwrap();
    let a = env.s.alice;
    let seen = || async { people_in(&bob, lounge) == vec![(a, false, false)] };
    assert!(eventually(T, seen).await);

    let mut events = bob.events();
    alice.start_sharing(Some(ShareKind::Window)).await.unwrap();
    let window = |c: &ClientHandle| {
        share_of(c, lounge, a).is_some_and(|s| s.kind == Some(ShareKind::Window))
    };
    assert!(
        eventually(T, || async { window(&bob) }).await,
        "live on bob's device"
    );
    let told = async { while events.recv().await.unwrap() != ClientEvent::VoiceChanged {} };
    tokio::time::timeout(T, told).await.expect("bob was told");
    assert!(
        eventually(T, || async { window(&alice) }).await,
        "and on alice's own"
    );

    alice.stop_sharing().await.unwrap();
    let stopped = || async {
        share_of(&bob, lounge, a).is_none() && people_in(&bob, lounge) == vec![(a, false, false)]
    };
    assert!(eventually(T, stopped).await, "stopped, still in the call");

    alice.start_sharing(None).await.unwrap();
    let unknown = || async { share_of(&bob, lounge, a).is_some_and(|s| s.kind.is_none()) };
    assert!(
        eventually(T, unknown).await,
        "what is shared may be unknown"
    );
    alice.leave_voice().await.unwrap();
    let gone = || async { people_in(&bob, lounge).is_empty() };
    assert!(eventually(T, gone).await, "leaving ends it");
}

/// Unmuting is refused for good while timed out. That press is over: neither lifting the
/// time-out nor a new connection opens the microphone by itself.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_unmute_never_opens_the_microphone_later(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ws, b) = (env.s.ws_a, env.s.bob);
    let lounge = voice_channel(&env, &alice, "lounge").await;
    bob.join_voice(lounge).await.unwrap();
    alice.time_out(ws, b, 60, "").await.unwrap();
    let muted = || async { bob.voice_choice().self_mute };
    assert!(eventually(T, muted).await);

    let refused = bob.set_self_mute(false).await;
    assert!(
        matches!(refused, Err(ClientError::Refused(_))),
        "{refused:?}"
    );
    assert_eq!(
        bob.voice_louder_not_told(),
        None,
        "no use in trying again now"
    );
    alice.lift_timeout(ws, b).await.unwrap();
    // His connection is made anew, as after any drop; his seat waits for it.
    env.hub.access_changed(&[b]);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let back = || async { bob.voice_known() && bob.voice_here() == Some(lounge) };
    assert!(eventually(T, back).await);
    assert!(bob.voice_choice().self_mute);
    assert_eq!(people_in(&alice, lounge), vec![(b, true, false)]);
    // Moving to another room isn't a press on the microphone either.
    let studio = voice_channel(&env, &alice, "studio").await;
    bob.join_voice(studio).await.unwrap();
    assert!(bob.voice_choice().self_mute);

    bob.set_self_mute(false).await.unwrap();
    assert!(!bob.voice_choice().self_mute, "a fresh press does");
}

/// The answer to a join says who is there, and is on its way while the gateway goes on: what
/// that said of others since is newer. After a restart of the server everyone comes back at
/// once, and nobody may go missing.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_to_a_join_that_comes_late_undoes_nothing_the_gateway_said(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let through = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let alice = env.client("alice").await;
    let bob = ClientHandle::login(env.config(through, "bob"), "bob", support::PW, None)
        .await
        .unwrap();
    online(&alice).await;
    online(&bob).await;
    let lounge = voice_channel(&env, &alice, "lounge").await;
    let listed = || async {
        let mut channels = bob
            .workspaces()
            .unwrap()
            .into_iter()
            .flat_map(|w| w.channels);
        channels.any(|c| c.id == lounge)
    };
    assert!(eventually(T, listed).await);
    let (a, b) = (env.s.alice, env.s.bob);
    let join = format!("PUT /v1/channels/{lounge}/voice");
    let there = || people_in(&bob, lounge).iter().any(|(who, ..)| *who == a);
    let shares = || share_of(&bob, lounge, a).is_some();

    for step in ["comes", "shares", "leaves"] {
        proxy.hold_answers(Some(&join));
        let joining = {
            let bob = bob.clone();
            tokio::spawn(async move { bob.join_voice(lounge).await })
        };
        // The answer is written by now, or as good as: it has Alice as she is.
        let seated = || async {
            let seats = env.hub.voice_states(&[lounge]);
            seats.iter().any(|seat| seat.user_id == b)
        };
        assert!(eventually(T, seated).await);
        match step {
            "comes" => alice.join_voice(lounge).await.unwrap(),
            "shares" => alice.start_sharing(None).await.unwrap(),
            _ => alice.leave_voice().await.unwrap(),
        }
        let as_it_is = || match step {
            "comes" => there() && !shares(),
            "shares" => shares(),
            _ => !there(),
        };
        assert!(eventually(T, || async { as_it_is() }).await, "{step}");
        assert!(!joining.is_finished(), "the answer is still on its way");

        proxy.hold_answers(None);
        joining.await.unwrap().unwrap();
        assert!(as_it_is(), "after the answer: {step}");
        assert_eq!(bob.voice_here(), Some(lounge));
        bob.leave_voice().await.unwrap();
        let gone = || async { !people_in(&bob, lounge).iter().any(|(who, ..)| *who == b) };
        assert!(eventually(T, gone).await);
    }
}
