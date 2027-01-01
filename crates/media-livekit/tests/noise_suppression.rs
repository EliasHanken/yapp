//! Noise suppression in a real call: alice talks with a keyboard clattering under her
//! (tests/fixtures/keyboard-noisy.wav, round and round) and bob listens. With Strong,
//! DeepFilterNet3 runs on what she says: the keyboard all but goes in her pauses, while
//! her voice comes through as loud. Switching to Off mid-call brings the keyboard back,
//! without rejoining. No microphone: alice is headless, and her audio goes through the
//! same processor a microphone's would.
//!
//! Skipped unless a LiveKit is running (see tests/calls.rs's header).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::{Ear, Stack, eventually, livekit};
use yapp_client_core::call::{CallState, NoiseSuppression};
use yapp_domain::UserId;
use yapp_media_livekit::{SAMPLES_PER_FRAME, Say};

/// The fixture, round and round.
fn keyboard_and_voice() -> Say {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/keyboard-noisy.wav");
    let samples: Vec<i16> = hound::WavReader::open(path)
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect();
    Arc::new(move |n, frame| {
        let start = n as usize * SAMPLES_PER_FRAME;
        for (i, s) in frame.iter_mut().enumerate() {
            *s = samples[(start + i) % samples.len()];
        }
    })
}

/// The quietest and loudest half second bob hears from `who` over two rounds of the
/// fixture (3 s each): the keyboard alone, and the voice.
async fn quietest_and_loudest(ear: &Ear, who: UserId) -> (f64, f64) {
    let (mut quietest, mut loudest) = (f64::MAX, f64::MIN);
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Some(level) = ear.level(who) {
            quietest = quietest.min(level);
            loudest = loudest.max(level);
        }
    }
    (quietest, loudest)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn strong_takes_the_keyboard_out_of_a_call_and_switches_live(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let s = stack.s;
    let a = stack
        .sign_in_with("alice", 0.0, keyboard_and_voice(), NoiseSuppression::Strong)
        .await;
    let b = stack
        .sign_in_with(
            "bob",
            0.0,
            Arc::new(|_, f| f.fill(0)),
            NoiseSuppression::Off,
        )
        .await;
    stack.everyone_joins(&a, &[&b, &a]).await;
    let (alice, bob_hears) = (&a.client, &b.ear);

    assert!(
        eventually(|| async { alice.noise_suppression_active() == Some(NoiseSuppression::Strong) })
            .await,
        "DFN3 runs: {:?}",
        alice.noise_suppression_active()
    );
    assert!(eventually(|| async { bob_hears.level(s.alice).is_some() }).await);
    let (strong_quiet, strong_loud) = quietest_and_loudest(bob_hears, s.alice).await;
    assert_eq!(
        alice.noise_suppression_active(),
        Some(NoiseSuppression::Strong),
        "and kept up all along"
    );

    alice.set_noise_suppression(NoiseSuppression::Off);
    assert!(
        eventually(|| async { alice.noise_suppression_active() == Some(NoiseSuppression::Off) })
            .await
    );
    // What bob hears now went out after the switch.
    tokio::time::sleep(Duration::from_millis(800)).await;
    let (off_quiet, off_loud) = quietest_and_loudest(bob_hears, s.alice).await;
    assert_eq!(
        alice.call_state(),
        CallState::Connected,
        "switched without rejoining"
    );

    eprintln!(
        "bob hears alice: Strong {strong_quiet:.1} dBFS in her pauses, {strong_loud:.1} \
         talking; Off {off_quiet:.1} and {off_loud:.1}"
    );
    assert!(
        off_quiet - strong_quiet >= 30.0,
        "the keyboard goes: {strong_quiet:.1} dBFS with Strong, {off_quiet:.1} without"
    );
    assert!(
        (off_loud - strong_loud).abs() <= 6.0,
        "the voice stays: {strong_loud:.1} dBFS with Strong, {off_loud:.1} without"
    );

    stack.shutdown(vec![a, b]).await;
}
