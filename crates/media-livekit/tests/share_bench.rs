//! Screen-share measurements (M2b slice 5): what a share costs and how late it is, with
//! generated frames through YAPP's server and a real LiveKit. docs/benchmarks/share.md
//! has the results, the conditions and what these numbers can't tell.
//!
//! alice shares a [`TestPattern`] (moving bars, each frame stamped with the time it was
//! made, see `capture::stamp`) and says a 100 ms tone burst every second; bob watches.
//! One process, so CPU and memory are told apart by phase, each `YAPP_BENCH_SECONDS`
//! long (default 20):
//!
//! 1. **call**: the voice call only.
//! 2. **painting**: also a second pattern painting into a video source sent nowhere:
//!    what generating frames costs, which a real capture doesn't spend this way.
//! 3. **sharing**: alice shares, nobody watches: the sender's cost.
//! 4. **watching**: bob watches too: the watcher's cost, and the delay.
//! 5. **call again**: the share stopped: how far the call alone drifted since phase 1,
//!    a measure of the noise in the others.
//!
//! Measured in each phase:
//! - the process's CPU time over the phase (`ps`), as a share of one core, and its
//!   memory at the end (`footprint`, macOS);
//! - the voice: bob's loss and jitter of alice's audio (libwebrtc's stats), and when
//!   each burst is heard after it was said. That includes the headless talker's fixed
//!   queue (about 100 ms, see tests/mouth_to_ear.rs), so compare it between phases; it
//!   is not mouth-to-ear;
//! - the share, sent and received: bitrate, frame rate, and frames lost on the way:
//!   captured but not encoded (alice), sent but not decoded, dropped by the decoder,
//!   decoded but replaced before bob's app took them;
//! - capture-to-display delay: from the stamp, taken just before the frame goes to
//!   libwebrtc, to when bob's app takes the decoded frame (it doesn't include drawing
//!   it: GPUI shows it at the next refresh).
//!
//! `scrolled_after_a_rest_1080p` measures something else: a page that stands still, as a screen on
//! macOS that hands over no picture meanwhile, and is scrolled now and then. How late who watches
//! sees it, what standing still costs, and how soon it's there for who opens it (#1064).
//!
//! A measurement, ignored by default (about two minutes a size at the default length). macOS only (it reads
//! memory with `footprint`). With a LiveKit running as in tests/calls.rs:
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret \
//!   cargo test --release -p yapp-media-livekit --test media_livekit share_bench:: -- --ignored \
//!   --nocapture --test-threads=1
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::collections::HashSet;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use livekit::webrtc::prelude::I420Buffer;
use livekit::webrtc::video_source::VideoResolution;
use livekit::webrtc::video_source::native::NativeVideoSource;
use sqlx::PgPool;
use support::{Person, Stack, eventually, livekit};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{ShareSupport, ShareTarget, ShareVideo};
use yapp_domain::ChannelId;
use yapp_media_livekit::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, TestPattern, stamp,
};
use yapp_media_livekit::{Headless, Say};

const ALICE_HZ: f64 = 440.0;

/// A 100 ms burst of a tone at `hz` every second (frames are 10 ms), from silence;
/// notes when its first frame was asked for in `first`.
fn bursts(hz: f64, first: Arc<OnceLock<Instant>>) -> Say {
    let tone = Headless::tone(hz);
    Arc::new(move |n, frame| {
        first.get_or_init(Instant::now);
        if n % 100 < 10 {
            tone(n, frame);
        } else {
            frame.fill(0);
        }
    })
}

fn phase_length() -> Duration {
    let seconds = std::env::var("YAPP_BENCH_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    Duration::from_secs(seconds)
}

/// This process's CPU time so far (user and system), from `ps`.
fn cpu_time() -> Duration {
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    // "[[hh:]mm:]ss.cc"
    let text = String::from_utf8_lossy(&out.stdout);
    let seconds = text.trim().split(':').fold(0.0, |total, part| {
        total * 60.0 + part.parse::<f64>().unwrap()
    });
    Duration::from_secs_f64(seconds)
}

/// This process's memory footprint (macOS's `phys_footprint`), in MiB.
fn footprint_mib() -> Option<f64> {
    let out = Command::new("footprint")
        .args(["-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("Footprint:"))?;
    let mut words = line.split("Footprint:").nth(1)?.split_whitespace();
    let value: f64 = words.next()?.parse().ok()?;
    match words.next()? {
        "KB" => Some(value / 1024.0),
        "MB" => Some(value),
        "GB" => Some(value * 1024.0),
        _ => None,
    }
}

/// Percentiles of `values`, sorted in place: (p50, p95, p99, max).
fn spread(values: &mut [f64]) -> Option<(f64, f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let at = |p: f64| values[((values.len() - 1) as f64 * p).round() as usize];
    Some((at(0.5), at(0.95), at(0.99), values[values.len() - 1]))
}

fn ms(spread: Option<(f64, f64, f64, f64)>) -> String {
    spread.map_or("-".into(), |(p50, p95, p99, max)| {
        format!("p50 {p50:.1} ms, p95 {p95:.1} ms, p99 {p99:.1} ms, max {max:.1} ms")
    })
}

/// Everything measured in one phase.
#[derive(Default)]
struct Phase {
    name: &'static str,
    seconds: f64,
    cpu_percent: f64,
    footprint_mib: Option<f64>,
    voice_loss: Vec<f32>,
    voice_jitter_ms: Vec<f64>,
    burst_delay_ms: Vec<f64>,
    sent: Vec<ShareVideo>,
    received: Vec<ShareVideo>,
    /// Capture-to-display delays.
    delay_ms: Vec<f64>,
    /// Frames bob's app took, and those whose stamp didn't read back.
    taken: u64,
    unreadable: u64,
}

impl Phase {
    fn print(&mut self) {
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        let loss: Vec<f64> = self
            .voice_loss
            .iter()
            .map(|l| f64::from(*l) * 100.0)
            .collect();
        println!("--- {} ({:.0} s)", self.name, self.seconds);
        println!(
            "  process CPU {:.1}% of a core, footprint {}",
            self.cpu_percent,
            self.footprint_mib
                .map_or("-".into(), |m| format!("{m:.0} MiB"))
        );
        println!(
            "  voice: loss {:.2}% (mean), jitter {:.1} ms (mean), burst heard after {}",
            mean(&loss),
            mean(&self.voice_jitter_ms),
            ms(spread(&mut self.burst_delay_ms.clone()))
        );
        for (side, samples) in [("sent", &self.sent), ("received", &self.received)] {
            let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
                continue;
            };
            let bitrates: Vec<f64> = samples
                .iter()
                .filter_map(|v| v.bitrate.map(f64::from))
                .collect();
            let rates: Vec<f64> = samples
                .iter()
                .filter_map(|v| v.frame_rate.map(f64::from))
                .collect();
            let frames = last.frames.unwrap_or(0) - first.frames.unwrap_or(0);
            // Saturating: the sender's count moves by a frame or two with what is in
            // the encoder at each sample.
            let dropped = last
                .dropped
                .unwrap_or(0)
                .saturating_sub(first.dropped.unwrap_or(0));
            println!(
                "  share {side}: {:.0} kbit/s (mean; max {:.0}), {:.1} fps (mean), {frames} \
                 frames, {dropped} dropped, at {:?}",
                mean(&bitrates) / 1000.0,
                bitrates.iter().copied().fold(0.0, f64::max) / 1000.0,
                mean(&rates),
                last.size,
            );
        }
        if self.taken > 0 {
            println!(
                "  frames taken by bob's app: {} ({:.1} a second, {} unreadable); \
                 capture-to-display {}",
                self.taken,
                self.taken as f64 / self.seconds,
                self.unreadable,
                ms(spread(&mut self.delay_ms.clone()))
            );
        }
    }
}

/// Measures `name`: samples once a second for the phase's length.
async fn measure(
    name: &'static str,
    alice: &Person,
    bob: &Person,
    first_burst: &OnceLock<Instant>,
    frames: &Arc<Mutex<Phase>>,
) -> Phase {
    let length = phase_length();
    *frames.lock().unwrap() = Phase::default();
    let (cpu_before, start) = (cpu_time(), Instant::now());
    let mut phase = Phase {
        name,
        ..Phase::default()
    };
    let mut bursts_checked = 0;
    while start.elapsed() < length {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(stats) = bob.client.call_stats() {
            if let Some(from) = stats.people.iter().find(|p| p.user == alice.id) {
                phase.voice_loss.extend(from.reception.loss);
                phase
                    .voice_jitter_ms
                    .extend(from.reception.jitter.map(|j| j.as_secs_f64() * 1000.0));
            }
            if let Some(share) = stats.shares.iter().find(|s| s.user == alice.id) {
                phase.received.push(share.video);
            }
        }
        if let Some(sent) = alice.client.call_stats().and_then(|s| s.share_sent) {
            phase.sent.push(sent);
        }
        // Bursts said in this phase, heard by now.
        let first = *first_burst.get().unwrap();
        let said = |k: u64| first + Duration::from_secs(k);
        while said(bursts_checked) < start {
            bursts_checked += 1;
        }
        while said(bursts_checked) + Duration::from_millis(900) < Instant::now() {
            let at = said(bursts_checked);
            if let Some(heard) = bob.ear.onset_after(alice.id, at)
                && heard < at + Duration::from_millis(900)
            {
                phase
                    .burst_delay_ms
                    .push((heard - at).as_secs_f64() * 1000.0);
            }
            bursts_checked += 1;
        }
    }
    let elapsed = start.elapsed();
    phase.seconds = elapsed.as_secs_f64();
    phase.cpu_percent = (cpu_time() - cpu_before).as_secs_f64() / phase.seconds * 100.0;
    phase.footprint_mib = footprint_mib();
    let watched = std::mem::take(&mut *frames.lock().unwrap());
    phase.delay_ms = watched.delay_ms;
    phase.taken = watched.taken;
    phase.unreadable = watched.unreadable;
    phase
}

async fn bench(pool: PgPool, size: FrameSize, fps: u32) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    println!(
        "=== {}x{} at {fps} fps, generated frames, phases of {:?}",
        size.width,
        size.height,
        phase_length()
    );
    let stack = Stack::start(pool, &lk).await;
    let first_burst = Arc::new(OnceLock::new());
    let pattern = TestPattern::new(size, fps);
    let alice = stack
        .sign_in_sharing_saying(
            "alice",
            ALICE_HZ,
            bursts(ALICE_HZ, first_burst.clone()),
            Arc::new(pattern.clone()),
        )
        .await;
    let bob = stack.sign_in("bob", 660.0).await;
    let lounge: ChannelId = stack.everyone_joins(&alice, &[&alice, &bob]).await;
    let heard = || async {
        bob.ear
            .loud_since(alice.id, Instant::now() - Duration::from_secs(1))
    };
    assert!(eventually(heard).await, "bob hears alice's bursts");

    // Frames bob's app takes, while he watches: each one's delay from its stamp.
    let frames = Arc::new(Mutex::new(Phase::default()));
    let taking = {
        let (client, frames, sharer) = (bob.client.clone(), frames.clone(), alice.id);
        let mut events = client.events();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ClientEvent::ShareFrame { share }) if share.user == sharer => {
                        let Some(frame) = client.share_frame(sharer) else {
                            continue;
                        };
                        let age = stamp::read_frame(&frame).map(stamp::age);
                        let mut f = frames.lock().unwrap();
                        f.taken += 1;
                        match age {
                            Some(age) => f.delay_ms.push(age.as_secs_f64() * 1000.0),
                            None => f.unreadable += 1,
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        })
    };

    let mut phases = vec![measure("call", &alice, &bob, &first_burst, &frames).await];

    {
        let resolution = VideoResolution {
            width: size.width,
            height: size.height,
        };
        let nowhere = FrameOut::new(NativeVideoSource::new(resolution, true), size, |_| {});
        let alone = TestPattern::new(size, fps);
        let open = alone.open(ShareTarget::Screen(1), true, &|| true).unwrap();
        let _painting = open.start(nowhere).unwrap();
        phases.push(measure("painting", &alice, &bob, &first_burst, &frames).await);
    }

    alice
        .client
        .share_screen(ShareTarget::Screen(1))
        .await
        .unwrap();
    let shown = || async {
        bob.client
            .voice_in(lounge)
            .iter()
            .any(|s| s.user_id == alice.id && s.sharing.is_some())
    };
    assert!(eventually(shown).await, "bob sees alice share");
    tokio::time::sleep(Duration::from_secs(3)).await;
    phases.push(measure("sharing", &alice, &bob, &first_burst, &frames).await);

    bob.client.watch_share(alice.id);
    let watching = || async { frames.lock().unwrap().taken > 0 };
    assert!(eventually(watching).await, "bob's first frame");
    tokio::time::sleep(Duration::from_secs(3)).await;
    phases.push(measure("watching", &alice, &bob, &first_burst, &frames).await);

    bob.client.unwatch_share(alice.id);
    alice.client.stop_screen_share().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    phases.push(measure("call again", &alice, &bob, &first_burst, &frames).await);

    for phase in &mut phases {
        phase.print();
    }
    taking.abort();
    drop(pattern);
    stack.shutdown(vec![alice, bob]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn share_1080p60(pool: PgPool) {
    let size = FrameSize {
        width: 1920,
        height: 1080,
    };
    bench(pool, size, 60).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn share_1080p30(pool: PgPool) {
    let size = FrameSize {
        width: 1920,
        height: 1080,
    };
    bench(pool, size, 30).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn share_720p30(pool: PgPool) {
    let size = FrameSize {
        width: 1280,
        height: 720,
    };
    bench(pool, size, 30).await;
}

/// How long the page stands still before it's scrolled, and how long that takes.
const STANDS: Duration = Duration::from_secs(3);
const SCROLLS: u32 = 30;

/// A page of made-up small text, which stands still and hands over nothing meanwhile, as a screen
/// on macOS does, and is scrolled now and then while `scrolled`. Each picture handed over is
/// another one.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    size: FrameSize,
    /// Its brightness, in twice as many dots each way as what's shared, as on a Mac's screen,
    /// and twice as high as what's seen of it.
    luma: Arc<Vec<u8>>,
    scrolled: Arc<AtomicBool>,
    /// A writing mark blinks in it, twice a second.
    blinks: Arc<AtomicBool>,
}

impl Page {
    pub(crate) fn new(size: FrameSize) -> Self {
        let (w, h) = (size.width as usize * 2, size.height as usize * 4);
        let mut luma = vec![30; w * h];
        let mut seed = 0x9e37_79b9_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        // Made-up letters.
        for top in (40..h - 40).step_by(34) {
            let ends = w / 3 + next() as usize % (w / 2);
            for left in (40..ends).step_by(14) {
                let letter = next();
                if letter.is_multiple_of(6) {
                    continue;
                }
                // Of 5 × 7 thick dots, half of them on.
                for dot in (0..35).filter(|dot| letter >> (dot % 31) & 1 == 1) {
                    let (x, y) = (left + dot % 5 * 2, top + dot / 5 * 3);
                    for line in y..y + 3 {
                        luma[line * w + x..][..2].fill(210);
                    }
                }
            }
        }
        Page {
            size,
            luma: Arc::new(luma),
            scrolled: Arc::default(),
            blinks: Arc::default(),
        }
    }

    /// What's seen of it, scrolled `down` so many of its dots, stamped with the time.
    fn at(&self, down: usize, mark: bool) -> I420Buffer {
        let (w, h) = (self.size.width as usize, self.size.height as usize);
        let mut buffer = I420Buffer::new(self.size.width, self.size.height);
        let (stride, ..) = buffer.strides();
        let (y, u, v) = buffer.data_mut();
        u.fill(128);
        v.fill(128);
        // Scaled down as a capture does it: text scrolled by an odd number comes out anew.
        for (line, to) in y.chunks_mut(stride as usize).enumerate() {
            let above = &self.luma[(down + line * 2) * w * 2..][..w * 4];
            let (above, below) = above.split_at(w * 2);
            for (x, to) in to[..w].iter_mut().enumerate() {
                let dots = [
                    above[x * 2],
                    above[x * 2 + 1],
                    below[x * 2],
                    below[x * 2 + 1],
                ];
                *to = (dots.iter().map(|dot| u16::from(*dot)).sum::<u16>() / 4) as u8;
            }
        }
        if mark {
            for line in y.chunks_mut(stride as usize).skip(h / 2).take(18) {
                line[w / 2..][..2].fill(235);
            }
        }
        stamp::paint(y, stride as usize, w as u32, h as u32, stamp::now());
        buffer
    }
}

impl ScreenSource for Page {
    fn support(&self) -> ShareSupport {
        TestPattern::default().support()
    }

    fn open(
        &self,
        _: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(self.clone()))
    }
}

impl OpenSource for Page {
    fn size(&self) -> FrameSize {
        self.size
    }

    fn shows_this_app(&self) -> bool {
        false
    }

    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let goes_on = Arc::new(());
        let held = Arc::downgrade(&goes_on);
        std::thread::spawn(move || {
            let far = 620.0;
            let (mut from, mut to) = (0.0, far);
            out.may_rest(true);
            out.frame(self.at(0, false));
            while held.strong_count() > 0 {
                for half in 0..STANDS.as_millis() / 500 {
                    std::thread::sleep(Duration::from_millis(500));
                    if self.blinks.load(Ordering::SeqCst) && held.strong_count() > 0 {
                        out.frame(self.at(from as usize, half % 2 == 0));
                    }
                }
                if !self.scrolled.load(Ordering::SeqCst) {
                    continue;
                }
                let began = Instant::now();
                for step in 1..=SCROLLS {
                    // Fast at first, then slower, as a wheel does it.
                    let left = 1.0 - f64::from(step) / f64::from(SCROLLS);
                    out.frame(self.at((to + (from - to) * left * left) as usize, false));
                    let next = began + Duration::from_secs(1) * step / 60;
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                }
                (from, to) = (to, from);
            }
        });
        Ok(Capture::new(goes_on))
    }
}

/// How late a page that stood still is when it's scrolled, and what it costs while it stands
/// (#1064). The stamps of pictures sent again are old, so only the first of each counts.
async fn bench_scrolling(pool: PgPool, size: FrameSize) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let stack = Stack::start(pool, &lk).await;
    let page = Page::new(size);
    let silent: Say = Arc::new(|_, frame| frame.fill(0));
    let alice =
        (stack.sign_in_sharing_saying("alice", ALICE_HZ, silent.clone(), Arc::new(page.clone())))
            .await;
    let bob = stack.sign_in_saying("bob", 660.0, silent).await;
    stack.everyone_joins(&alice, &[&alice, &bob]).await;

    let seen = Arc::new(Mutex::new((HashSet::new(), Vec::new())));
    let taking = {
        let (client, seen, sharer) = (bob.client.clone(), seen.clone(), alice.id);
        let mut events = client.events();
        tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ClientEvent::ShareFrame { share }) if share.user == sharer => {
                        let stamp = client
                            .share_frame(sharer)
                            .as_ref()
                            .and_then(stamp::read_frame);
                        let (known, late) = &mut *seen.lock().unwrap();
                        if let Some(stamp) = stamp.filter(|stamp| known.insert(*stamp)) {
                            late.push(stamp::age(stamp).as_secs_f64() * 1000.0);
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        })
    };
    let phase = async |name: &str| {
        let sent = || alice.client.call_stats().and_then(|s| s.share_sent);
        let (cpu, began) = (cpu_time(), Instant::now());
        let first = sent().and_then(|s| s.frames).unwrap_or(0);
        let mut bitrates = Vec::new();
        while began.elapsed() < phase_length() {
            tokio::time::sleep(Duration::from_secs(1)).await;
            bitrates.extend(sent().and_then(|s| s.bitrate).map(f64::from));
        }
        let seconds = began.elapsed().as_secs_f64();
        let frames = sent()
            .and_then(|s| s.frames)
            .unwrap_or(0)
            .saturating_sub(first);
        let late = std::mem::take(&mut seen.lock().unwrap().1);
        println!(
            "{name}: {:.0} kbit/s, {:.1} pictures a second sent, process {:.1}% of a core; {} new \
             ones seen, late {}",
            bitrates.iter().sum::<f64>() / bitrates.len().max(1) as f64 / 1000.0,
            frames as f64 / seconds,
            (cpu_time() - cpu).as_secs_f64() / seconds * 100.0,
            late.len(),
            ms(spread(&mut late.clone())),
        );
    };
    alice
        .client
        .share_screen(ShareTarget::Screen(1))
        .await
        .unwrap();
    // Until the media server pauses what nobody watches.
    tokio::time::sleep(Duration::from_secs(10)).await;
    phase("still, nobody watches").await;
    bob.client.watch_share(alice.id);
    let asked = Instant::now();
    let watching = || async { !seen.lock().unwrap().0.is_empty() };
    println!(
        "first picture there: {}, after {:?}",
        eventually(watching).await,
        asked.elapsed()
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    seen.lock().unwrap().1.clear();
    phase("still, watched").await;
    page.scrolled.store(true, Ordering::SeqCst);
    tokio::time::sleep(STANDS * 3).await;
    seen.lock().unwrap().1.clear();
    phase("scrolled now and then").await;
    page.blinks.store(true, Ordering::SeqCst);
    tokio::time::sleep(STANDS * 3).await;
    seen.lock().unwrap().1.clear();
    phase("scrolled now and then, and a mark blinks").await;
    taking.abort();
    stack.shutdown(vec![alice, bob]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
#[ignore = "a measurement, run by hand (see the header)"]
async fn scrolled_after_a_rest_1080p(pool: PgPool) {
    let size = FrameSize {
        width: 1920,
        height: 1080,
    };
    bench_scrolling(pool, size).await;
}
