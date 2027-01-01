//! Five people in one voice channel through YAPP's server and a real LiveKit (M2a slice
//! 6): everyone hears everyone else, each by their own tone, and sees them speaking; one
//! muting goes quiet for all the others, and the rest are still heard; one leaving is
//! gone for everyone, from the channel and from what they hear.
//!
//! Each person is a headless client (client-core with this crate's engine, no devices)
//! on its own device folder, signed in to the same server. Skipped without a LiveKit;
//! how to run one is at the top of tests/calls.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::time::Instant;

use sqlx::PgPool;
use support::{Person, Stack, eventually, goes_quiet, heard_eventually, livekit};
use yapp_client_core::call::CallState;

/// Who calls, and the tone each says: 110 Hz apart, far more than the 50 Hz
/// `support::tone::tone_share` needs to tell them apart.
const PEOPLE: [(&str, f64); 5] = [
    ("alice", 440.0),
    ("bob", 550.0),
    ("dave", 660.0),
    ("erin", 770.0),
    ("fred", 880.0),
];

/// Every pair (listener, speaker) among `people`.
fn pairs<'a>(people: &'a [&'a Person]) -> impl Iterator<Item = (&'a Person, &'a Person)> {
    people.iter().flat_map(move |listener| {
        people
            .iter()
            .filter(move |speaker| speaker.id != listener.id)
            .map(move |speaker| (*listener, *speaker))
    })
}

/// The pairs where `listener` doesn't (yet) hear `speaker`'s tone, by name.
fn not_heard<'a>(people: &'a [&'a Person]) -> Vec<(&'static str, &'static str)> {
    pairs(people)
        .filter(|(l, s)| !l.ear.hears_tone(s.id, s.hz))
        .map(|(l, s)| (l.name, s.name))
        .collect()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn five_people_hear_and_see_each_other_and_mute_and_leaving_reach_everyone(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let mut people = Vec::new();
    for (name, hz) in PEOPLE {
        people.push(stack.sign_in(name, hz).await);
    }
    let everyone: Vec<&Person> = people.iter().collect();
    let start = Instant::now();
    let lounge = stack.everyone_joins(everyone[0], &everyone).await;
    eprintln!("5 connected {:?} after the first joined", start.elapsed());
    let all_seen = || {
        everyone
            .iter()
            .all(|p| p.client.voice_in(lounge).len() == everyone.len())
    };
    assert!(
        eventually(|| async { all_seen() }).await,
        "everyone sees all five in the channel"
    );

    // Everyone hears every other one, each at their own pitch: 20 pairs.
    assert!(
        heard_eventually(|| async { not_heard(&everyone).is_empty() }).await,
        "not heard (listener, speaker): {:?}",
        not_heard(&everyone)
    );
    eprintln!("all 20 pairs heard {:?} after joining", start.elapsed());
    let unseen = || {
        pairs(&everyone)
            .filter(|(l, s)| !l.client.is_speaking(s.id))
            .map(|(l, s)| (l.name, s.name))
            .collect::<Vec<_>>()
    };
    assert!(
        eventually(|| async { unseen().is_empty() }).await,
        "not seen speaking (viewer, speaker): {:?}",
        unseen()
    );

    // dave mutes: the four others stop hearing him and seeing him speak, and still hear
    // each other.
    let (dave, others) = (
        everyone[2],
        [everyone[0], everyone[1], everyone[3], everyone[4]],
    );
    dave.client.set_self_mute(true).await.unwrap();
    let muted = Instant::now();
    for o in others {
        assert!(
            goes_quiet(&o.ear, dave.id, muted).await,
            "{} still hears dave",
            o.name
        );
        assert!(
            eventually(|| async { !o.client.is_speaking(dave.id) }).await,
            "{} still sees dave speaking",
            o.name
        );
    }
    assert!(
        heard_eventually(|| async { not_heard(&others).is_empty() }).await,
        "the rest still heard: {:?}",
        not_heard(&others)
    );
    dave.client.set_self_mute(false).await.unwrap();
    assert!(
        heard_eventually(|| async { not_heard(&everyone).is_empty() }).await,
        "dave heard again by all: {:?}",
        not_heard(&everyone)
    );

    // erin leaves: she is out of the channel for everyone, and nobody hears her.
    let (erin, stay) = (
        everyone[3],
        [everyone[0], everyone[1], everyone[2], everyone[4]],
    );
    erin.client.leave_voice().await.unwrap();
    let left = Instant::now();
    assert!(eventually(|| async { erin.client.call_state() == CallState::Idle }).await);
    for o in stay {
        let in_channel = || {
            o.client
                .voice_in(lounge)
                .iter()
                .any(|v| v.user_id == erin.id)
        };
        assert!(
            eventually(|| async { !in_channel() }).await,
            "{} still sees erin in the channel",
            o.name
        );
        assert!(
            goes_quiet(&o.ear, erin.id, left).await,
            "{} still hears erin",
            o.name
        );
        assert!(
            eventually(|| async { !o.client.is_speaking(erin.id) }).await,
            "{} still sees erin speaking",
            o.name
        );
    }
    assert!(
        heard_eventually(|| async { not_heard(&stay).is_empty() }).await,
        "the four left still hear each other: {:?}",
        not_heard(&stay)
    );
    eprintln!("whole test {:?}", start.elapsed());

    stack.shutdown(people).await;
}
