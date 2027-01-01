//! Two people in a voice channel hear each other through a real LiveKit: YAPP's server
//! mints the passes, client-core follows the seats, and this crate's engine carries the
//! audio and measures how the call is doing. Neither touches a microphone: each says a tone (alice 440 Hz, bob 660 Hz) and
//! records what it hears.
//!
//! Skipped unless a LiveKit is running, with `token_revocation` on. This LiveKit also
//! serves tests/multi_user.rs, tests/impaired.rs, the screen shares' tests (tests/sharing.rs,
//! tests/share_impaired.rs), listening together (tests/listen_together.rs) and the measurements (tests/mute_cost.rs,
//! tests/mouth_to_ear.rs, tests/speaking.rs, tests/meter_cost.rs). From the repository root (LiveKit's documented dev key and
//! secret, on 127.0.0.1 only):
//!
//! ```sh
//! docker run -d --name yapp-livekit-test \
//!   -p 127.0.0.1:17890:7880 -p 127.0.0.1:17891:17891 -p 127.0.0.1:17892:17892/udp \
//!   -v "$PWD/crates/media-livekit/tests/livekit.yaml:/livekit.yaml:ro" \
//!   livekit/livekit-server:v1.14.0 --dev --bind 0.0.0.0 --node-ip 127.0.0.1 --config /livekit.yaml
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret cargo test -p yapp-media-livekit --test media_livekit
//! docker rm -f yapp-livekit-test
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Stack, eventually, goes_quiet, heard_eventually, livekit};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::CallState;
use yapp_domain::UserId;
use yapp_server::media::{MediaBackend, Occupant};

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_people_hear_each_other_and_mute_deafen_leave_and_drops_act_on_it(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let (s, media) = (stack.s, stack.media.clone());
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&b, &a]).await;
    let (alice, bob) = (&a.client, &b.client);
    let (alice_hears, bob_hears) = (&a.ear, &b.ear);
    let connected = |c: &ClientHandle| c.call_state() == CallState::Connected;

    // Each hears the other's tone.
    let start = Instant::now();
    let hears = |ear: &support::Ear, who, hz| ear.hears_tone(who, hz);
    assert!(
        heard_eventually(|| async { hears(bob_hears, s.alice, 440.0) }).await,
        "bob hears 440 Hz"
    );
    assert!(
        heard_eventually(|| async { hears(alice_hears, s.bob, 660.0) }).await,
        "alice hears 660 Hz"
    );
    eprintln!("both heard each other {:?} after joining", start.elapsed());

    // How the call is doing, measured on the real connection: the round trip, both
    // ways' bitrate, the codec, and the other person by name.
    let measured = |c: &ClientHandle, other: UserId| {
        let flowing = |b: Option<u32>| b.is_some_and(|b| b > 0);
        c.call_stats().is_some_and(|s| {
            s.round_trip.is_some()
                && flowing(s.sent_bitrate)
                && flowing(s.received.bitrate)
                && s.received.jitter.is_some()
                && s.received.loss.is_some()
                && s.codec.is_some()
                && s.people
                    .iter()
                    .any(|p| p.user == other && flowing(p.reception.bitrate))
        })
    };
    assert!(
        eventually(|| async { measured(alice, s.bob) && measured(bob, s.alice) }).await,
        "the call is measured: {:?}",
        alice.call_stats()
    );
    eprintln!("{}", alice.call_report());
    let speaking = || async { bob.is_speaking(s.alice) && alice.is_speaking(s.bob) };
    assert!(eventually(speaking).await, "and see each other speaking");
    let yourself = || async { alice.is_speaking(s.alice) && bob.is_speaking(s.bob) };
    assert!(eventually(yourself).await, "and themselves");

    // Mute stops sending; unmute brings it back on the same call.
    alice.set_self_mute(true).await.unwrap();
    let dark = || async { !alice.is_speaking(s.alice) };
    assert!(eventually(dark).await, "muted: alice's own ring goes dark");
    assert!(
        goes_quiet(bob_hears, s.alice, Instant::now()).await,
        "muted: bob hears nothing"
    );
    let not_speaking = || async { !bob.is_speaking(s.alice) };
    assert!(eventually(not_speaking).await, "nor sees alice speaking");
    assert!(!alice.is_speaking(s.alice), "and alice still doesn't");
    let unmuted = Instant::now();
    alice.set_self_mute(false).await.unwrap();
    assert!(eventually(|| async { bob_hears.loud_since(s.alice, unmuted) }).await);

    // Deafen: bob hears nobody, and is muted too.
    bob.set_self_deaf(true).await.unwrap();
    let deafened = Instant::now();
    assert!(
        goes_quiet(bob_hears, s.alice, deafened).await,
        "deafened: bob hears nothing"
    );
    assert!(
        goes_quiet(alice_hears, s.bob, deafened).await,
        "and says nothing"
    );
    let undeafened = Instant::now();
    bob.set_self_deaf(false).await.unwrap();
    assert!(eventually(|| async { bob_hears.loud_since(s.alice, undeafened) }).await);
    assert!(eventually(|| async { alice_hears.loud_since(s.bob, undeafened) }).await);

    // A dropped call (here: LiveKit takes alice out, as for a lost connection, while
    // her seat stays) comes back with a fresh pass.
    let dropped = Instant::now();
    media.evict(&Occupant::of(s.alice, lounge)).await.unwrap();
    assert!(
        eventually(|| async { alice.call_state() != CallState::Connected }).await,
        "alice's call notices"
    );
    assert!(
        eventually(|| async {
            connected(alice) && bob_hears.loud_since(s.alice, dropped + Duration::from_millis(500))
        })
        .await,
        "and comes back"
    );
    eprintln!("back {:?} after the drop", dropped.elapsed());

    // Leaving hangs up: bob stops hearing alice.
    alice.leave_voice().await.unwrap();
    let left = Instant::now();
    assert!(eventually(|| async { alice.call_state() == CallState::Idle }).await);
    assert!(goes_quiet(bob_hears, s.alice, left).await);

    stack.shutdown(vec![a, b]).await;
}
