//! How closely the speaking ring follows a voice, through YAPP's server and a real
//! LiveKit: alice speaks and is quiet in turns of two seconds ([`turns`]), and this times
//! how long after each change alice sees herself, and bob sees her, start or stop
//! speaking. It also counts flicker: extra changes within a turn, as between words.
//!
//! The ring is meant to light within about 0.1 s for you (measured on your device) and
//! a few tenths for others (LiveKit judging every 100 ms, tests/livekit.yaml), and to go
//! dark 0.3 s after the voice stops, without flicker between words.
//!
//! A measurement: it prints the numbers, and fails only past what the ring is meant to
//! do. Ignored by default (about 40 s). With a LiveKit running as in tests/calls.rs:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test -p yapp-media-livekit --test media_livekit speaking:: -- --ignored --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Stack, eventually, livekit};
use yapp_client_core::{ClientEvent, ClientHandle};
use yapp_domain::UserId;
use yapp_media_livekit::{Headless, Say};

/// A voice that is quiet and speaks in turns of [`TURN`], starting quiet. Speaking is
/// a tone in words of 400 ms with 100 ms pauses between them, the last word 500 ms. Notes
/// when its first frame was asked for: the source plays frames in real time from then
/// on, so frame `n` is sent `n` × 10 ms later.
fn turns(hz: f64, first_frame: Arc<OnceLock<Instant>>) -> Say {
    let tone = Headless::tone(hz);
    let frames = TURN.as_millis() as u64 / 10;
    Arc::new(move |n, frame| {
        if n == 0 {
            let _ = first_frame.set(Instant::now());
        }
        let into_turn = n % frames;
        let pause = into_turn % 50 >= 40 && into_turn < frames - 50;
        if (n / frames) % 2 == 1 && !pause {
            tone(n, frame);
        } else {
            frame.fill(0);
        }
    })
}

/// How long the tone in [`turns`] stays on, and off.
const TURN: Duration = Duration::from_secs(2);

/// Each time `c` saw whether `who` is speaking change, from now on.
fn watch_speaking(c: &ClientHandle, who: UserId) -> Arc<Mutex<Vec<(Instant, bool)>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (c, record) = (c.clone(), seen.clone());
    let mut events = c.events();
    tokio::spawn(async move {
        let mut was = c.is_speaking(who);
        loop {
            match events.recv().await {
                Ok(ClientEvent::SpeakingChanged)
                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
            let now = c.is_speaking(who);
            if now != was {
                record.lock().unwrap().push((Instant::now(), now));
                was = now;
            }
        }
    });
    seen
}

/// From each of `edges` (when the tone started or stopped, and which) to the first
/// change of `seen` the same way within a turn: how long it took, or `None` if it
/// didn't come. Also how many changes there were beyond those.
fn delays(edges: &[(Instant, bool)], seen: &[(Instant, bool)]) -> (Vec<Option<Duration>>, usize) {
    let mut extra = 0;
    let delays = edges
        .iter()
        .map(|&(at, on)| {
            let within: Vec<_> = seen
                .iter()
                .filter(|(t, _)| *t >= at && *t < at + TURN)
                .collect();
            extra += within.len().saturating_sub(1);
            within.iter().find(|(_, s)| *s == on).map(|(t, _)| *t - at)
        })
        .collect();
    (delays, extra)
}

fn summary(delays: &[Option<Duration>]) -> (Duration, Duration) {
    let mut found: Vec<Duration> = delays.iter().flatten().copied().collect();
    assert_eq!(
        found.len(),
        delays.len(),
        "every change was seen: {delays:?}"
    );
    found.sort();
    (found[found.len() / 2], found[found.len() - 1])
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement: run by hand against a LiveKit (see the header)"]
async fn the_speaking_ring_follows_the_voice(pool: PgPool) {
    const ROUNDS: u32 = 8;
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let first_frame = Arc::new(OnceLock::new());
    let a = stack
        .sign_in_saying("alice", 440.0, turns(440.0, first_frame.clone()))
        .await;
    let b = stack
        .sign_in_saying("bob", 660.0, Arc::new(|_, f| f.fill(0)))
        .await;
    stack.everyone_joins(&a, &[&b, &a]).await;
    let (yours, theirs) = (
        watch_speaking(&a.client, a.id),
        watch_speaking(&b.client, a.id),
    );
    let watching = Instant::now();

    // The changes from the first whole turn on, for ROUNDS rounds of on and off.
    assert!(
        eventually(|| async { first_frame.get().is_some() }).await,
        "alice is sending"
    );
    let first_frame = *first_frame.get().unwrap();
    let edges: Vec<(Instant, bool)> = (1u32..)
        .map(|k| (first_frame + TURN * k, k % 2 == 1))
        .skip_while(|(at, on)| !on || *at < watching + Duration::from_millis(200))
        .take(2 * ROUNDS as usize)
        .collect();
    let end = edges.last().unwrap().0 + TURN;
    tokio::time::sleep(end.saturating_duration_since(Instant::now())).await;

    // A check on the clock the edges come from: bob hears each start a moment later.
    let heard: Vec<Duration> = edges
        .iter()
        .filter(|(_, on)| *on)
        .filter_map(|&(at, _)| Some(b.ear.onset_after(a.id, at)? - at))
        .collect();
    eprintln!("bob hears the tone start after {heard:?}");
    let report = |who: &str, seen: &Mutex<Vec<(Instant, bool)>>| {
        let seen = seen.lock().unwrap().clone();
        let (on, off): (Vec<_>, Vec<_>) = edges.iter().partition(|(_, on)| *on);
        let (lit, extra_on) = delays(&on, &seen);
        let (dark, extra_off) = delays(&off, &seen);
        let ((lit_median, lit_max), (dark_median, dark_max)) = (summary(&lit), summary(&dark));
        eprintln!(
            "{who}: lit after {lit_median:?} (max {lit_max:?}), dark after {dark_median:?} \
             (max {dark_max:?}), {} flickers over {ROUNDS} rounds",
            extra_on + extra_off
        );
        (lit_median, extra_on + extra_off)
    };
    let (you_lit, you_flicker) = report("alice sees herself", &yours);
    let (them_lit, them_flicker) = report("bob sees alice", &theirs);
    assert!(you_lit <= Duration::from_millis(150), "your ring is quick");
    assert!(
        them_lit <= Duration::from_millis(400),
        "others' rings are quick"
    );
    assert_eq!(you_flicker + them_flicker, 0, "no flicker");

    stack.shutdown(vec![a, b]).await;
}
