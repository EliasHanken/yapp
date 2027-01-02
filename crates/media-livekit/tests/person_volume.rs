//! Muting someone for yourself, through YAPP's server and a real LiveKit: you stop hearing
//! them and stop receiving them, nobody else notices, it holds when either connects again,
//! and it goes together with deafening. How a volume sounds is tested on the audio itself
//! (src/even/tests.rs). Skipped without a LiveKit; how to run one is at the top of
//! tests/calls.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Person, Stack, eventually, goes_quiet, heard_eventually, livekit};
use yapp_client_core::call::PersonVolume;

/// What `listener` receives of `speaker`'s voice, in bits per second, once measured.
fn receives(listener: &Person, speaker: &Person) -> Option<u32> {
    let people = listener.client.call_stats()?.people;
    let of_them = people.iter().find(|p| p.user == speaker.id)?;
    of_them.reception.bitrate
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_muted_for_you_is_neither_heard_nor_received_by_you_alone(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let mut people = Vec::new();
    for (name, hz) in [("alice", 440.0), ("bob", 660.0), ("dave", 880.0)] {
        people.push(stack.sign_in(name, hz).await);
    }
    let everyone: Vec<&Person> = people.iter().collect();
    let lounge = stack.everyone_joins(everyone[0], &everyone).await;
    let [alice, bob, dave] = everyone[..] else {
        unreachable!()
    };
    let hears = |l: &Person, s: &Person| l.ear.hears_tone(s.id, s.hz);
    assert!(
        heard_eventually(|| async { hears(alice, bob) && hears(alice, dave) && hears(dave, bob) })
            .await
    );
    assert!(eventually(|| async { receives(alice, bob).is_some_and(|b| b > 0) }).await);

    let usual = PersonVolume::default();
    alice.client.set_person_volume(bob.id, usual.muted(true));
    assert!(goes_quiet(&alice.ear, bob.id, Instant::now()).await);
    assert!(
        eventually(|| async { receives(alice, bob) == Some(0) }).await,
        "paused at the media server: {:?}",
        alice.client.call_stats()
    );
    assert!(!alice.client.is_speaking(bob.id), "and no ring");
    // Not at any one moment: on a slow computer a voice has gaps.
    assert!(
        heard_eventually(|| async { hears(alice, dave) }).await,
        "only bob"
    );
    assert!(
        heard_eventually(|| async { hears(dave, bob) }).await,
        "only for alice"
    );

    // Deafened and back: still only bob is quiet.
    alice.client.set_self_deaf(true).await.unwrap();
    assert!(goes_quiet(&alice.ear, dave.id, Instant::now()).await);
    let back = Instant::now();
    alice.client.set_self_deaf(false).await.unwrap();
    assert!(eventually(|| async { alice.ear.loud_since(dave.id, back) }).await);
    // Bob would have come back with dave, give or take a moment.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let brought_back = alice.ear.loud_since(bob.id, back);
    assert!(!brought_back, "not brought back by it");

    // bob leaves and comes back, as a new track. These ears get what arrives, before it is
    // turned to nothing for you, so they hear bob until the pause reaches the media server.
    // That you don't, from the first sample, is tested in src/even/tests.rs.
    bob.client.leave_voice().await.unwrap();
    assert!(eventually(|| async { alice.client.voice_in(lounge).len() == 2 }).await);
    let again = Instant::now();
    bob.client.join_voice(lounge).await.unwrap();
    assert!(eventually(|| async { dave.ear.loud_since(bob.id, again) }).await);
    assert!(goes_quiet(&alice.ear, bob.id, Instant::now()).await);

    let unmuted = Instant::now();
    alice.client.set_person_volume(bob.id, usual);
    assert!(eventually(|| async { alice.ear.loud_since(bob.id, unmuted) }).await);
    assert!(eventually(|| async { alice.client.is_speaking(bob.id) }).await);

    // Down to nothing and back up, over and over, around when the pause is sent.
    for _ in 0..10 {
        alice.client.set_person_volume(bob.id, PersonVolume::new(0));
        tokio::time::sleep(Duration::from_millis(100)).await;
        alice.client.set_person_volume(bob.id, usual);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let settled = Instant::now();
    assert!(eventually(|| async { alice.ear.loud_since(bob.id, settled) }).await);
    stack.shutdown(people).await;
}
