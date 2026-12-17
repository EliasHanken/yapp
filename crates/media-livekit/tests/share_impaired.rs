//! A screen share over a bad network (M2b slice 4): with packets lost, or late and
//! uneven, on the way from LiveKit to the people in a call, a watched share keeps
//! arriving, at the size sent (a share keeps its resolution and gives up frames
//! instead), and the voice is still heard beside it. Once the network is good again, so
//! is the share. Prints what was measured, with each second of a scenario (frames,
//! loss, NACKs, PLIs, keyframes, freezes) to tell a share that stalls from one that only
//! slows.
//!
//! alice (440 Hz) shares generated frames, 1280×720 at 30 a second, and bob (660 Hz)
//! watches, through YAPP's server and a real LiveKit, with `tc netem` as in
//! tests/impaired.rs (whose header says how to start its helper container). Skipped
//! unless both are there:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret YAPP_TEST_NETEM_CONTAINER=yapp-livekit-netem \
//!   cargo test -p yapp-media-livekit --test share_impaired -- --nocapture
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;
use support::netem::Netem;
use support::{Person, Stack, eventually, heard_eventually, livekit, within};
use yapp_client_core::call::{CallState, ShareRecovery, ShareTarget, ShareVideo};
use yapp_media_livekit::capture::{FrameSize, TestPattern};

/// How long a scenario runs before it's measured: the encoder and the receiver's
/// jitter buffer take a moment to follow.
const SETTLE: Duration = Duration::from_secs(4);
/// How many one-second samples a scenario is measured over.
const SAMPLES: usize = 6;
const SENT: FrameSize = FrameSize {
    width: 1280,
    height: 720,
};

struct Scenario {
    name: &'static str,
    /// `tc-netem(8)` arguments, applied to what LiveKit sends.
    netem: &'static [&'static str],
    /// At least this many frames a second shown to bob, on average.
    least_frame_rate: f32,
}

const SCENARIOS: [Scenario; 3] = [
    Scenario {
        name: "5% loss",
        netem: &["loss", "5%"],
        least_frame_rate: 10.0,
    },
    Scenario {
        name: "150 ms ± 30 ms delay",
        netem: &["delay", "150ms", "30ms"],
        least_frame_rate: 15.0,
    },
    Scenario {
        name: "20% loss",
        netem: &["loss", "20%"],
        least_frame_rate: 2.0,
    },
];

/// What bob measured of alice's share and voice over [`SAMPLES`] seconds.
#[derive(Debug)]
struct Seen {
    /// Mean frames decoded a second.
    frame_rate: f32,
    /// Mean bits a second received.
    bitrate: u32,
    /// Every size decoded at a sample.
    sizes: Vec<(u32, u32)>,
    /// Frames the decoder dropped over the samples.
    dropped: u64,
    /// Mean loss of what bob hears (the voice).
    voice_loss: f32,
    /// The least of alice's tone in what bob heard, at any sample (0 to 1).
    least_tone: f64,
    /// Samples taken while bob's call wasn't connected.
    not_connected: usize,
    /// Each second sampled, to tell a share that stalls from one that only slows.
    seconds: Vec<Second>,
}

/// One second of a scenario: frames decoded, and how the share coped with loss then.
#[derive(Debug, Default)]
struct Second {
    frame_rate: Option<f32>,
    /// What changed over the second ([`ShareRecovery`]'s totals moved).
    recovery: ShareRecovery,
}

impl Second {
    fn line(&self) -> String {
        let r = &self.recovery;
        let fps = self
            .frame_rate
            .map_or("   -".into(), |f| format!("{f:>4.1}"));
        format!(
            "{fps} fps  lost {:>4}  nack {:>4}  pli {:>2}  keyframes {:>2}  freezes {} ({} ms)",
            r.packets_lost,
            r.nacks,
            r.keyframes_asked,
            r.keyframes,
            r.freezes,
            r.frozen.as_millis(),
        )
    }
}

/// How `now`'s totals moved since `was`.
fn moved(now: ShareRecovery, was: ShareRecovery) -> ShareRecovery {
    ShareRecovery {
        packets_lost: now.packets_lost.saturating_sub(was.packets_lost),
        nacks: now.nacks.saturating_sub(was.nacks),
        keyframes_asked: now.keyframes_asked.saturating_sub(was.keyframes_asked),
        keyframes: now.keyframes.saturating_sub(was.keyframes),
        freezes: now.freezes.saturating_sub(was.freezes),
        frozen: now.frozen.saturating_sub(was.frozen),
    }
}

impl Seen {
    fn row(&self, name: &str) -> String {
        format!(
            "{name:<22} share {:>5.1} fps {:>6} kbit/s dropped {:>3} at {:?}  voice loss {:>5.1}%  \
             tone {:.2}  not connected {}/{SAMPLES}",
            self.frame_rate,
            self.bitrate / 1000,
            self.dropped,
            self.sizes,
            self.voice_loss * 100.0,
            self.least_tone,
            self.not_connected,
        )
    }
}

fn share_of(watcher: &Person, sharer: &Person) -> Option<ShareVideo> {
    let stats = watcher.client.call_stats()?;
    stats
        .shares
        .iter()
        .find(|s| s.user == sharer.id)
        .map(|s| s.video)
}

async fn observe(watcher: &Person, sharer: &Person) -> Seen {
    let (mut rates, mut bitrates, mut losses) = (Vec::new(), Vec::new(), Vec::new());
    let mut sizes = Vec::new();
    let (mut least_tone, mut not_connected) = (1.0f64, 0);
    let dropped_at = |w: &Person| share_of(w, sharer).and_then(|v| v.dropped).unwrap_or(0);
    let dropped_before = dropped_at(watcher);
    let recovery_at = |w: &Person| share_of(w, sharer).and_then(|v| v.recovery);
    let mut last = recovery_at(watcher).unwrap_or_default();
    let mut seconds = Vec::new();
    for _ in 0..SAMPLES {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if watcher.client.call_state() != CallState::Connected {
            not_connected += 1;
        }
        let tone = watcher.ear.tone_share(sharer.id, sharer.hz).unwrap_or(0.0);
        least_tone = least_tone.min(tone);
        let now = recovery_at(watcher).unwrap_or(last);
        seconds.push(Second {
            frame_rate: share_of(watcher, sharer).and_then(|v| v.frame_rate),
            recovery: moved(now, last),
        });
        last = now;
        if let Some(video) = share_of(watcher, sharer) {
            rates.extend(video.frame_rate);
            bitrates.extend(video.bitrate);
            if let Some(size) = video.size
                && !sizes.contains(&size)
            {
                sizes.push(size);
            }
        }
        if let Some(stats) = watcher.client.call_stats() {
            losses.extend(stats.received.loss);
        }
    }
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    Seen {
        frame_rate: mean(&rates),
        bitrate: (bitrates.iter().map(|b| u64::from(*b)).sum::<u64>()
            / bitrates.len().max(1) as u64) as u32,
        sizes,
        dropped: dropped_at(watcher).saturating_sub(dropped_before),
        voice_loss: mean(&losses),
        least_tone,
        not_connected,
        seconds,
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_watched_share_keeps_its_size_and_the_voice_over_lossy_and_slow_networks(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let Some(netem) = Netem::from_env() else {
        return;
    };
    let stack = Stack::start(pool, &lk).await;
    let pattern = TestPattern::new(SENT, 30);
    let alice = stack
        .sign_in_sharing("alice", 440.0, Arc::new(pattern))
        .await;
    let bob = stack.sign_in("bob", 660.0).await;
    let lounge = stack.everyone_joins(&alice, &[&alice, &bob]).await;
    alice
        .client
        .share_screen(ShareTarget::Screen(1))
        .await
        .unwrap();
    let seen = || async {
        bob.client
            .voice_in(lounge)
            .iter()
            .any(|s| s.user_id == alice.id && s.sharing.is_some())
    };
    assert!(eventually(seen).await, "bob sees alice share");
    bob.client.watch_share(alice.id);
    let sent = (SENT.width, SENT.height);
    let flowing = |least: f32| {
        let (alice, bob) = (&alice, &bob);
        move || async move {
            share_of(bob, alice)
                .is_some_and(|v| v.size == Some(sent) && v.frame_rate.is_some_and(|r| r >= least))
                && bob.ear.hears_tone(alice.id, alice.hz)
        }
    };
    assert!(
        heard_eventually(flowing(20.0)).await,
        "bob watches and hears alice: {:?}",
        bob.client.call_stats()
    );
    let good = observe(&bob, &alice).await;
    eprintln!("{}", good.row("loopback"));

    for scenario in &SCENARIOS {
        let impaired = netem.impair(scenario.netem);
        tokio::time::sleep(SETTLE).await;
        let seen = observe(&bob, &alice).await;
        eprintln!("{}", seen.row(scenario.name));
        for (at, second) in seen.seconds.iter().enumerate() {
            eprintln!("  {}s  {}", at + 1, second.line());
        }

        assert!(
            seen.frame_rate >= scenario.least_frame_rate,
            "{}: frames keep coming: {seen:?}",
            scenario.name
        );
        assert_eq!(
            seen.sizes,
            [sent],
            "{}: at the size sent, never scaled down: {seen:?}",
            scenario.name
        );
        assert!(
            within(SETTLE, || async {
                bob.ear.hears_tone(alice.id, alice.hz)
                    && bob.client.call_state() == CallState::Connected
            })
            .await,
            "{}: the voice is still heard: {seen:?}",
            scenario.name
        );

        // A good network again: the share is smooth again.
        drop(impaired);
        assert!(
            heard_eventually(flowing(20.0)).await,
            "{}: the share recovers: {:?}",
            scenario.name,
            bob.client.call_stats()
        );
    }
    assert!(
        eventually(|| async { alice.client.screen_share().target().is_some() }).await,
        "alice still shares"
    );
    stack.shutdown(vec![alice, bob]).await;
}
