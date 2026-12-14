//! A call over a bad network (M2a slice 6): with packets lost, or late and uneven, on
//! the way from LiveKit to the people in a call, they still hear each other, the call
//! stays up (or comes back), and `CallStats` shows it: loss and round trip rise and the
//! quality drops. Once the network is good again, so is the call. Prints what was
//! measured; docs/research/livekit-spike.md, section 11, has the numbers.
//!
//! Two people (alice 440 Hz, bob 660 Hz) through YAPP's server and a real LiveKit, as in
//! tests/calls.rs. The network is changed with Linux's `tc netem`, from a helper
//! container in LiveKit's network namespace (tests/support/netem.rs), so only what
//! LiveKit sends is affected. Skipped unless both are there. From the repository root,
//! with LiveKit started as in tests/calls.rs's header (named `yapp-livekit-test`):
//!
//! ```sh
//! docker run -d --name yapp-livekit-netem --network container:yapp-livekit-test \
//!   --cap-add NET_ADMIN alpine:3.22 sh -c 'apk add --no-cache -q "iproute2-tc~6.15" && exec sleep infinity'
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret YAPP_TEST_NETEM_CONTAINER=yapp-livekit-netem \
//!   cargo test -p yapp-media-livekit --test impaired -- --nocapture
//! docker rm -f yapp-livekit-netem
//! ```
//!
//! Cargo runs test binaries one at a time, so no other test's call goes through the
//! impaired network; within this one the scenarios run in turn.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::netem::Netem;
use support::{Person, Stack, eventually, heard_eventually, livekit, within};
use yapp_client_core::call::{CallQuality, CallState};

/// How long a scenario runs before it's measured: stats are per second, and the
/// jitter buffer and jitter estimate take a moment to follow.
const SETTLE: Duration = Duration::from_secs(3);
/// How many one-second samples a scenario is measured over.
const SAMPLES: usize = 6;

struct Scenario {
    name: &'static str,
    /// `tc-netem(8)` arguments, applied to what LiveKit sends.
    netem: &'static [&'static str],
    /// At least this share of packets lost, on average.
    least_loss: f32,
    /// At least this round trip, as the median.
    least_round_trip: Duration,
    /// At least this jitter, as the median.
    least_jitter: Duration,
    /// At best this quality, at worst over the samples (`Good`: any).
    best_quality: CallQuality,
}

const NONE: Duration = Duration::ZERO;

const SCENARIOS: [Scenario; 4] = [
    Scenario {
        name: "5% loss",
        netem: &["loss", "5%"],
        least_loss: 0.01,
        least_round_trip: NONE,
        least_jitter: NONE,
        best_quality: CallQuality::Fair,
    },
    // One way, so the round trip lands on `CallQuality`'s 150 ms line: Good or Fair from
    // one sample to the next, so its quality is printed, not checked.
    Scenario {
        name: "150 ms ± 30 ms delay",
        netem: &["delay", "150ms", "30ms"],
        least_loss: 0.0,
        least_round_trip: Duration::from_millis(120),
        least_jitter: Duration::from_millis(5),
        best_quality: CallQuality::Good,
    },
    Scenario {
        name: "300 ms ± 30 ms delay",
        netem: &["delay", "300ms", "30ms"],
        least_loss: 0.0,
        least_round_trip: Duration::from_millis(250),
        least_jitter: Duration::from_millis(5),
        best_quality: CallQuality::Fair,
    },
    Scenario {
        name: "20% loss",
        netem: &["loss", "20%"],
        least_loss: 0.10,
        least_round_trip: NONE,
        least_jitter: NONE,
        best_quality: CallQuality::Poor,
    },
];

/// What `listener` measured of the call over [`SAMPLES`] seconds, hearing `speaker`.
#[derive(Debug)]
struct Seen {
    /// Mean of the samples' loss.
    loss: f32,
    round_trip: Option<Duration>,
    jitter: Option<Duration>,
    /// The worst quality of any sample.
    worst: Option<CallQuality>,
    /// The least of `speaker`'s tone in what was heard, at any sample (0 to 1).
    least_tone: f64,
    /// Samples taken while the call wasn't connected.
    not_connected: usize,
}

impl Seen {
    fn row(&self, name: &str) -> String {
        let ms = |d: Option<Duration>| d.map_or("-".into(), |d| format!("{} ms", d.as_millis()));
        format!(
            "{name:<22} loss {:>5.1}%  round trip {:>7}  jitter {:>6}  quality {:<8} tone {:.2}  \
             not connected {}/{SAMPLES}",
            self.loss * 100.0,
            ms(self.round_trip),
            ms(self.jitter),
            format!("{:?}", self.worst),
            self.least_tone,
            self.not_connected,
        )
    }
}

async fn observe(listener: &Person, speaker: &Person) -> Seen {
    let (mut losses, mut trips, mut jitters) = (Vec::new(), Vec::new(), Vec::new());
    let (mut worst, mut least_tone, mut not_connected) = (None, 1.0f64, 0);
    for _ in 0..SAMPLES {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if listener.client.call_state() != CallState::Connected {
            not_connected += 1;
        }
        let tone = listener
            .ear
            .tone_share(speaker.id, speaker.hz)
            .unwrap_or(0.0);
        least_tone = least_tone.min(tone);
        let Some(stats) = listener.client.call_stats() else {
            continue;
        };
        losses.extend(stats.received.loss);
        trips.extend(stats.round_trip);
        jitters.extend(stats.received.jitter);
        worst = worst.max(stats.quality());
    }
    Seen {
        loss: losses.iter().sum::<f32>() / losses.len().max(1) as f32,
        round_trip: median(&mut trips),
        jitter: median(&mut jitters),
        worst,
        least_tone,
        not_connected,
    }
}

fn median(values: &mut [Duration]) -> Option<Duration> {
    values.sort();
    values.get(values.len() / 2).copied()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn calls_keep_going_over_lossy_and_slow_jittery_networks_and_stats_show_it(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let Some(netem) = Netem::from_env() else {
        return;
    };
    let stack = Stack::start(pool, &lk).await;
    let alice = stack.sign_in("alice", 440.0).await;
    let bob = stack.sign_in("bob", 660.0).await;
    stack.everyone_joins(&alice, &[&bob, &alice]).await;
    let both_hear =
        || async { alice.ear.hears_tone(bob.id, bob.hz) && bob.ear.hears_tone(alice.id, alice.hz) };
    let good =
        || async { alice.client.call_stats().and_then(|s| s.quality()) == Some(CallQuality::Good) };
    assert!(heard_eventually(both_hear).await, "both hear each other");
    assert!(eventually(good).await, "the call starts good on loopback");
    eprintln!("{}", observe(&alice, &bob).await.row("loopback"));

    for scenario in &SCENARIOS {
        let impaired = netem.impair(scenario.netem);
        tokio::time::sleep(SETTLE).await;
        let seen = observe(&alice, &bob).await;
        eprintln!("{}", seen.row(scenario.name));

        // Audio keeps arriving: bob's tone, maybe with dropouts, on both sides.
        assert!(
            within(SETTLE, both_hear).await,
            "{}: still heard: {seen:?}",
            scenario.name
        );
        assert!(
            within(SETTLE, || async {
                alice.client.call_state() == CallState::Connected
            })
            .await,
            "{}: the call is up: {seen:?}",
            scenario.name
        );
        assert!(
            seen.loss >= scenario.least_loss,
            "{}: loss shows: {seen:?}",
            scenario.name
        );
        assert!(
            seen.round_trip
                .is_some_and(|rt| rt >= scenario.least_round_trip),
            "{}: the round trip shows: {seen:?}",
            scenario.name
        );
        assert!(
            seen.jitter.is_some_and(|j| j >= scenario.least_jitter),
            "{}: the jitter shows: {seen:?}",
            scenario.name
        );
        assert!(
            seen.worst.is_some_and(|q| q >= scenario.best_quality),
            "{}: the quality shows it: {seen:?}",
            scenario.name
        );

        // A good network again: the call is good again, on the same connection or a new one.
        drop(impaired);
        assert!(
            heard_eventually(|| async { good().await && both_hear().await }).await,
            "{}: the call recovers: {:?}",
            scenario.name,
            alice.client.call_stats()
        );
    }

    stack.shutdown(vec![alice, bob]).await;
}
