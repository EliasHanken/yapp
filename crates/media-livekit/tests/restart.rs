//! YAPP's server restarts under a call, through a real LiveKit (ADR-0013): people hear
//! each other all along, and someone whose app doesn't come back is taken out. What the
//! server and the app decide is tested without one, in `apps/server/tests/voice_restart.rs`
//! and `crates/client-core/tests/calls/restart.rs`.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Stack, eventually, heard_eventually, livekit};
use yapp_client_core::call::CallState;

/// The longest silence that still counts as hearing them all along.
const GAP: Duration = Duration::from_millis(700);

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restart_isnt_heard_in_the_call(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let mut stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let bob_heard = || async { a.ear.hears_tone(b.id, b.hz) };
    let alice_heard = || async { b.ear.hears_tone(a.id, a.hz) };
    assert!(heard_eventually(bob_heard).await && heard_eventually(alice_heard).await);

    let (hears_bob, hears_alice) = (a.ear.clone(), b.ear.clone());
    let (alice, bob) = (a.id, b.id);
    // Past the moment, when whoever has no seat is taken out.
    let until = Instant::now() + Duration::from_secs(33);
    let listening = tokio::spawn(async move {
        tokio::time::sleep(GAP).await;
        while Instant::now() < until {
            let since = Instant::now() - GAP;
            assert!(hears_bob.loud_since(bob, since), "alice hears bob");
            assert!(hears_alice.loud_since(alice, since), "bob hears alice");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    stack.stop_server().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(a.client.my_voice_channel(), Some(lounge));
    stack.start_server().await;
    let back = || async {
        let knows = |p: &support::Person| p.client.voice_known();
        knows(&a) && knows(&b) && a.client.voice_in(lounge).len() == 2
    };
    assert!(eventually(back).await, "both have their seats");
    listening.await.expect("no gap");
    for p in [&a, &b] {
        assert_eq!(p.client.voice_here(), Some(lounge));
        assert_eq!(p.client.call_state(), CallState::Connected);
    }
    stack.shutdown(vec![a, b]).await;
}
