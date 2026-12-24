//! Someone timed out while in a call, through a real LiveKit (T66): it stops taking what
//! they send at once, they hear on, and when it's lifted they're heard once they unmute.
//! What the server decides is tested without one, in `apps/server/tests/voice_rights.rs`.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
//! The tests here run one at a time: each test's server takes out everyone in the LiveKit
//! who has no seat with it, the other tests' people too.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use sqlx::PgPool;
use support::{LiveKitEnv, Stack, T, eventually, goes_quiet, heard_eventually, livekit, within};
use time::OffsetDateTime;
use yapp_client_core::call::CallState;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{Credential, MaySend, MediaBackend, Occupant, Pass};

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const ALL: &[MediaSource] = &[
    MediaSource::Microphone,
    MediaSource::ScreenShare,
    MediaSource::ScreenShareAudio,
    MediaSource::Camera,
];
const SHARE: &[MediaSource] = &[MediaSource::ScreenShare, MediaSource::ScreenShareAudio];

/// No data, and of tracks only `sources`.
fn only(sources: &[MediaSource]) -> MaySend {
    MaySend {
        sources: sources.to_vec(),
        data: false,
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_time_out_silences_someone_already_speaking(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let ws = stack.s.ws_a;
    stack.everyone_joins(&a, &[&a, &b]).await;
    let bob_heard = || async { a.ear.hears_tone(b.id, b.hz) };
    let alice_heard = || async { b.ear.hears_tone(a.id, a.hz) };
    assert!(heard_eventually(bob_heard).await, "alice hears bob");
    assert!(heard_eventually(alice_heard).await, "bob hears alice");

    let asked = Instant::now();
    a.client.time_out(ws, b.id, 60, "").await.unwrap();
    assert!(goes_quiet(&a.ear, b.id, asked).await, "alice stops hearing");
    eprintln!("quiet {:?} after asking", asked.elapsed());
    // Bob's app followed: muted, still in the call, still hearing.
    assert!(eventually(|| async { b.client.voice_choice().self_mute }).await);
    let since = Instant::now();
    let hears_on = || async { b.ear.loud_since(a.id, since) };
    assert!(eventually(hears_on).await, "bob hears on");
    assert_eq!(b.client.call_state(), CallState::Connected);
    assert!(b.client.set_self_mute(false).await.is_err());

    // Lifted: nothing opens by itself; unmuting does it.
    let lifted = Instant::now();
    a.client.lift_timeout(ws, b.id).await.unwrap();
    let back = || async { b.client.call_state() == CallState::Connected };
    assert!(eventually(back).await);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!a.ear.loud_since(b.id, lifted), "still muted");
    let unmuted = Instant::now();
    b.client.set_self_mute(false).await.unwrap();
    // How loud, not which tone: the ear still listens on bob's old track too, and mixes
    // up the two.
    let bob_back = || async { a.ear.loud_since(b.id, unmuted) };
    assert!(eventually(bob_back).await, "alice hears bob again");

    stack.shutdown(vec![a, b]).await;
}

/// Joining while timed out is for listening: the pass has no microphone, and the call
/// comes up without one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_timed_out_can_join_and_listen(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let ws = stack.s.ws_a;
    let lounge = stack.everyone_joins(&a, &[&a]).await;
    a.client.time_out(ws, b.id, 60, "").await.unwrap();
    let joined = Instant::now();
    assert!(eventually(|| async { b.client.join_voice(lounge).await.is_ok() }).await);
    let hears = || async { b.ear.loud_since(a.id, joined) };
    assert!(eventually(hears).await, "bob hears alice");
    assert_eq!(b.client.call_state(), CallState::Connected);

    a.client.lift_timeout(ws, b.id).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!a.ear.loud_since(b.id, joined), "nothing opens by itself");
    assert!(eventually(|| async { b.client.set_self_mute(false).await.is_ok() }).await);
    let unmuted = Instant::now();
    let heard = || async { a.ear.loud_since(b.id, unmuted) };
    assert!(eventually(heard).await, "alice hears bob");
    stack.shutdown(vec![a, b]).await;
}

/// LiveKit goes by what a pass says, whatever it was told since. So those from before a
/// time-out end once their holder isn't there by the connection that was told; someone
/// who stays connected isn't touched.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn passes_from_before_a_time_out_end_without_dropping_who_stays(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let now = OffsetDateTime::now_utc();
    let older = stack.media.admit(&Pass {
        user: b.id,
        channel: lounge,
        not_before: now,
        expires_at: now + time::Duration::minutes(5),
        sources: ALL.to_vec(),
    });
    a.client.time_out(stack.s.ws_a, b.id, 60, "").await.unwrap();
    assert!(eventually(|| async { b.client.voice_choice().self_mute }).await);
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        assert_eq!(b.client.call_state(), CallState::Connected, "bob stays");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let connect = || Room::connect(&older.url, &older.token, RoomOptions::default());
    let first = connect().await;
    let over = within(Duration::from_secs(4), || async {
        connect().await.is_err()
    });
    assert!(over.await, "the older pass is worthless soon");
    drop(first);
    stack.shutdown(vec![a, b]).await;
}

/// Publish a microphone (with no sound) as `room`'s local participant.
async fn speak(room: &Room) -> RoomResult<LocalTrackPublication> {
    let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 100);
    let track = LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(source));
    let options = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..Default::default()
    };
    let me = room.local_participant();
    let publishing = me.publish_track(LocalTrack::Audio(track), options);
    tokio::time::timeout(T, publishing)
        .await
        .expect("LiveKit answers the publication")
}

/// `env`'s LiveKit as YAPP's server speaks to it.
fn media(env: &LiveKitEnv) -> LiveKit {
    LiveKit::new(LiveKitConfig {
        public_url: env.url.clone(),
        api_url: env.api_url.clone(),
        api_key: env.key.clone(),
        api_secret: ApiSecret::new(env.secret.clone()),
    })
    .unwrap()
}

#[tokio::test]
async fn livekit_holds_someone_connected_to_less_until_told_otherwise() {
    let Some(env) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let media = media(&env);
    let (bob, lounge) = (UserId::new(), ChannelId::new());
    let who = Occupant::of(bob, lounge);
    let held = media.restrict(&who, &only(SHARE)).await.unwrap();
    assert_eq!(held, None, "not there yet");
    let now = OffsetDateTime::now_utc();
    let pass = media.admit(&Pass {
        user: bob,
        channel: lounge,
        not_before: now - time::Duration::seconds(5),
        expires_at: now + time::Duration::minutes(5),
        sources: ALL.to_vec(),
    });
    let connect = || Room::connect(&pass.url, &pass.token, RoomOptions::default());
    let (room, _events) = connect().await.unwrap();
    speak(&room).await.unwrap();
    let as_livekit_says = async || {
        let present = media.occupants().await.unwrap();
        let bob = present.into_iter().find(|p| p.who == who).expect("there");
        let may = bob.may_send.expect("LiveKit says what he may");
        assert!(!may.data, "a pass never lets him send data");
        (may.sources, bob.sends)
    };
    // It lists a new track a moment later.
    let listed = async || as_livekit_says().await == (ALL.to_vec(), ALL[..1].to_vec());
    assert!(
        eventually(async || listed().await).await,
        "{:?}",
        as_livekit_says().await
    );

    let connection = async || {
        let there = media.in_room(&who.room).await.unwrap();
        there
            .into_iter()
            .find(|p| p.who == who)
            .map(|p| p.connection)
    };
    let first = connection().await;
    assert!(first.is_some());
    assert_eq!(media.restrict(&who, &only(SHARE)).await.unwrap(), first);
    assert_eq!(connection().await, first, "the same connection goes on");
    let (may, sends) = as_livekit_says().await;
    assert_eq!(may, SHARE);
    assert!(sends.is_empty(), "his microphone's track is taken down");
    let refused = speak(&room).await.unwrap_err().to_string();
    assert!(refused.contains("NOT_ALLOWED"), "{refused}");
    // Nothing at all isn't read as everything.
    media.restrict(&who, &only(&[])).await.unwrap();
    assert!(as_livekit_says().await.0.is_empty());
    assert!(speak(&room).await.is_err());

    // The pass he came with still says what it said, so it's voided once he isn't there
    // by the connection that was told (`media::OlderPasses`).
    let (again, _events) = connect().await.unwrap();
    assert_eq!(as_livekit_says().await.0, ALL);
    assert_ne!(connection().await, first);
    media.evict(&who).await.unwrap();
    assert!(connect().await.is_err());
    for room in [room, again] {
        room.close().await.ok();
    }
}

/// Wait for a second to begin: LiveKit counts tokens' times in whole ones.
async fn a_new_second() {
    let into = OffsetDateTime::now_utc().millisecond();
    tokio::time::sleep(Duration::from_millis(1000 - u64::from(into))).await;
}

/// Side talk (`voice.aside.v1`, T99) is a second microphone track. LiveKit lists it beside
/// the first, so the server can see one it wasn't told of, and takes both down when their
/// person may no longer speak.
#[tokio::test]
async fn a_second_microphone_is_listed_and_goes_with_the_right_to_speak() {
    let Some(env) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let media = media(&env);
    let (bob, lounge) = (UserId::new(), ChannelId::new());
    let who = Occupant::of(bob, lounge);
    let now = OffsetDateTime::now_utc();
    let pass = media.admit(&Pass {
        user: bob,
        channel: lounge,
        not_before: now - time::Duration::seconds(5),
        expires_at: now + time::Duration::minutes(5),
        sources: ALL.to_vec(),
    });
    let (room, _events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
        .await
        .unwrap();
    let sends = async || {
        let present = media.occupants().await.unwrap();
        let bob = present.into_iter().find(|p| p.who == who);
        bob.expect("there").sends
    };
    speak(&room).await.unwrap();
    speak(&room).await.unwrap();
    let both = [MediaSource::Microphone; 2];
    assert!(
        eventually(async || sends().await == both).await,
        "{:?}",
        sends().await
    );

    media.restrict(&who, &only(SHARE)).await.unwrap();
    assert!(
        eventually(async || sends().await.is_empty()).await,
        "{:?}",
        sends().await
    );
    room.close().await.ok();
}

/// The second `token` counts from.
fn issued(token: &str) -> i64 {
    let claims = token.split('.').nth(1).expect("a token's claims");
    let claims = URL_SAFE_NO_PAD.decode(claims).unwrap();
    let claims: serde_json::Value = serde_json::from_slice(&claims).unwrap();
    claims["nbf"].as_i64().expect("from when it counts")
}

/// LiveKit renews the pass of whoever connects, and again as what they may do changes.
/// Taking them out in the same second ends that one as well, and one of ours from then.
#[tokio::test]
async fn a_pass_renewed_in_the_second_someone_is_taken_out_ends_too() {
    let Some(env) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let media = media(&env);
    let mut measured = 0;
    for _ in 0..10 {
        let (bob, lounge) = (UserId::new(), ChannelId::new());
        let who = Occupant::of(bob, lounge);
        let pass = || {
            let now = OffsetDateTime::now_utc();
            media.admit(&Pass {
                user: bob,
                channel: lounge,
                not_before: now,
                expires_at: now + time::Duration::minutes(1),
                sources: ALL.to_vec(),
            })
        };
        let connect = async |pass: &Credential| {
            Room::connect(&pass.url, &pass.token, RoomOptions::default()).await
        };
        let first = pass();
        let (room, mut events) = connect(&first).await.unwrap();

        // However long connecting took, this one is from the second that begins now.
        a_new_second().await;
        let second = OffsetDateTime::now_utc().unix_timestamp();
        media.restrict(&who, &only(SHARE)).await.unwrap();
        let renewed = tokio::time::timeout(T, async {
            loop {
                if let Some(RoomEvent::TokenRefreshed { token }) = events.recv().await
                    && issued(&token) >= second
                {
                    break token;
                }
            }
        });
        let renewed = renewed.await.expect("LiveKit renews the pass");
        let ours = pass();
        media.evict(&who).await.unwrap();
        let same_second = OffsetDateTime::now_utc().unix_timestamp() == issued(&renewed);
        let renewed = Credential {
            url: first.url.clone(),
            token: renewed,
        };
        for pass in [&first, &renewed, &ours] {
            assert!(connect(pass).await.is_err(), "same second: {same_second}");
        }
        room.close().await.ok();
        measured += usize::from(same_second);
        if measured == 3 {
            return;
        }
    }
    panic!("only {measured} of 10 were taken out in the second their pass was renewed");
}

/// Someone whose app follows the rules is back by itself after being taken out, though
/// the first pass it's given may be from that second and refused.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_taken_out_is_back_by_themselves_with_a_fresh_pass(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let who = Occupant::of(b.id, lounge);
    for _ in 0..3 {
        a_new_second().await;
        stack.media.evict(&who).await.unwrap();
        let out = Instant::now();
        let gone = || async { b.client.call_state() != CallState::Connected };
        assert!(eventually(gone).await, "bob is out");
        let back = || async { b.client.call_state() == CallState::Connected };
        assert!(eventually(back).await, "and back by himself");
        let back = Instant::now();
        let heard = || async { a.ear.loud_since(b.id, back) };
        assert!(eventually(heard).await, "alice hears bob again");
        eprintln!("back {:?} after being taken out", back - out);
    }
    // Leaving and joining again at once takes them out too.
    a_new_second().await;
    b.client.leave_voice().await.unwrap();
    let left = Instant::now();
    b.client.join_voice(lounge).await.unwrap();
    let heard = || async { a.ear.loud_since(b.id, left + Duration::from_millis(300)) };
    assert!(eventually(heard).await, "alice hears bob again");
    eprintln!("heard {:?} after leaving and joining", left.elapsed());
    stack.shutdown(vec![a, b]).await;
}
