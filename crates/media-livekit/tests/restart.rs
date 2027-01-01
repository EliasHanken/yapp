//! YAPP's server restarts under a call, through a real LiveKit (ADR-0013): people hear
//! each other all along, and someone whose app doesn't come back is taken out. What the
//! server and the app decide is tested without one, in `apps/server/tests/voice_restart.rs`
//! and `crates/client-core/tests/calls/restart.rs`.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header. The one in which
//! LiveKit restarts too needs the command that does it (`YAPP_TEST_LIVEKIT_RESTART`, such
//! as `docker restart yapp-livekit-test`), and that LiveKit to itself.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Stack, eventually, heard_eventually, livekit};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::CallState;

/// The longest silence that still counts as hearing them all along.
const GAP: Duration = Duration::from_millis(700);

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_restart_isnt_heard_in_the_call(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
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

/// Both on one machine, which restarts: the app finds the server before LiveKit has its
/// call back, and the server takes that for "not yet".
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_outlives_livekit_restarting_too(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let Ok(restart) = std::env::var("YAPP_TEST_LIVEKIT_RESTART") else {
        eprintln!("skipped: set YAPP_TEST_LIVEKIT_RESTART to the command that restarts LiveKit");
        return;
    };
    let mut stack = Stack::start(pool, &lk).await;
    let a = stack.sign_in("alice", 440.0).await;
    let b = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&a, &[&a, &b]).await;
    let bob_heard = || async { a.ear.hears_tone(b.id, b.hz) };
    let alice_heard = || async { b.ear.hears_tone(a.id, a.hz) };
    assert!(heard_eventually(bob_heard).await && heard_eventually(alice_heard).await);

    let mut lost = [a.client.events(), b.client.events()];
    stack.stop_server().await;
    let restarted = tokio::task::spawn_blocking(move || {
        let mut sh = std::process::Command::new("sh");
        sh.args(["-c", &restart]).output().unwrap().status
    });
    assert!(restarted.await.unwrap().success());
    let since = Instant::now();
    stack.start_server().await;
    let back = || async {
        let knows = |p: &support::Person| p.client.voice_known();
        knows(&a) && knows(&b) && a.client.voice_in(lounge).len() == 2
    };
    let both = eventually(back).await;
    eprintln!("both back {:?} after LiveKit was", since.elapsed());
    assert!(
        both,
        "{} / {}",
        a.client.voice_debug(),
        b.client.voice_debug()
    );
    // Nothing from before counts.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let again = Instant::now();
    let hear = || async { a.ear.loud_since(b.id, again) && b.ear.loud_since(a.id, again) };
    assert!(eventually(hear).await, "they hear each other again");
    // Past the moment, when whoever has no seat is taken out.
    tokio::time::sleep(Duration::from_secs(22)).await;
    for p in [&a, &b] {
        assert_eq!(p.client.voice_here(), Some(lounge));
        assert_eq!(p.client.call_state(), CallState::Connected);
    }
    for events in &mut lost {
        while let Ok(event) = events.try_recv() {
            let lost = matches!(event, ClientEvent::CallLostToRestart { .. });
            assert!(!lost, "nobody was told it's over");
        }
    }
    stack.shutdown(vec![a, b]).await;
}
