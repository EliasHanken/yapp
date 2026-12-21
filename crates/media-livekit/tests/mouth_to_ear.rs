//! The mouth-to-ear rig (Fast voice slice 1, docs/plans/2026-12-20-fast-voice.md,
//! "Measurement"; numbers in docs/benchmarks/voice.md). No speed claim without a
//! measurement: this is the measurement.
//!
//! **Delay per noise preset** (`mouth_to_ear_per_noise_preset`): a talker says the rig's
//! bursts (a held vowel out of silence every half second, tests/support/onset.rs)
//! through our own call engine, headless, with each preset in turn (Off, Standard,
//! Strong), a frame every 10 ms straight into libwebrtc as a microphone hands them over
//! ([`Pace::Live`]); a listener in the same room notes when each burst comes out. The
//! delay is from the burst's first loud sample going in to its first loud sample coming
//! out, to the sample, on one clock (one process). Each frame counts as starting when
//! it's handed over: the talker's when its frame is made, the listener's when its frame
//! arrives. A known bias, not measured: the listener's time is taken when its task
//! gets the frame, so any lag in scheduling that task adds to the delay. Beside each
//! number: the listener's jitter buffer as libwebrtc reports it (its average delay and
//! target over the measured bursts), and what the talker's noise suppression did
//! (DFN3's frames and stand-ins).
//!
//! What it includes: our noise processing as headless calls run it (Strong runs DFN3;
//! Off and Standard send the audio as it is, as there is no libwebrtc audio processing
//! without devices: the offline measurement in src/noise/delay_tests.rs covers device
//! calls' Standard), libwebrtc taking the frame, Opus encoding into 20 ms packets, the
//! network to LiveKit and back (here loopback and Docker's port forwarding), LiveKit
//! forwarding, the listener's jitter buffer and decoding, and playout pulling 10 ms
//! frames. What it leaves out: real devices (microphone and speaker buffers, echo
//! cancellation, Bluetooth). The by-hand protocol in docs/benchmarks/voice.md covers
//! those.
//!
//! On a worse network too, if a netem helper is configured (tests/support/netem.rs,
//! started as in tests/impaired.rs's header): ±30 ms of jitter and 5% loss on what
//! LiveKit sends, with Strong (the default) only, as the preset's cost doesn't change
//! with the network.
//!
//! **Join timeline** (`join_timeline`): someone is in a room; the talker joins through
//! our engine (the microphone published with the join request, as every call does),
//! saying the vowel from the start. Each step's time since "join": the pass minted
//! (locally here; in the app it's the server's join answer), the call connected (our
//! `connect`: signalling, ICE and DTLS, all inside the SDK's `Room::connect`), and on
//! the listener's side the track subscribed, its first audio frame and its first loud
//! sample. The steps inside `Room::connect` aren't timed: the SDK doesn't expose them,
//! and libwebrtc's stats, which show ICE and DTLS state, are cached for 50 ms, coarser
//! than the whole connect on loopback (tried: every step read the same). Our engine
//! logs its own split at info (`call connected`), and the SDK its "connection setup
//! took", for real joins.
//!
//! **Strong from the first word** (`join_timeline_strong`, Fast voice slice 5): the same
//! joins with Strong, each done twice, alternately: cold, as a click with nothing got
//! ready, and prepared, after the engine got ready ahead (`CallEngine::prepare`, what
//! hovering a voice room does in the app: DFN3 loaded on its thread, libwebrtc started).
//! Beside the steps above: how much audio went out before DFN3 took over (RNNoise
//! stands in while it loads; frames said minus frames DFN3 had), and how long getting
//! ready took. What headless joins can't show of getting ready: the device module
//! (there are no devices) and looking up the media server (loopback is an address).
//!
//! All print a table and one line of JSON each (`RIG-JSON {...}`), also written to
//! `$YAPP_RIG_OUT` (a directory) if set, for later slices to compare against. With
//! `YAPP_RIG_BASELINE` set to an earlier JSON file of the preset run (such as
//! docs/benchmarks/raw/mac-m5pro/2026-12-21-voice-baseline.json; paths are from the
//! repository root), each median must stay within 1.5 times its baseline: a loose
//! check against regressions, never one noisy run. A preset that fell back (Strong
//! reporting Standard) is keyed by what ran, so it's never compared with, or used as,
//! the preset's baseline. Otherwise both only assert that every burst is heard on a clean network.
//!
//! Ignored by default (about 30 s together on a clean network, a minute with the
//! impaired ones); CI runs it after the full test run. With a LiveKit running as in
//! tests/calls.rs's header, from the repository root (a debug build, as CI's: the
//! delays are the pipeline's, not the CPU's):
//!
//! ```sh
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret YAPP_RIG_MACHINE=mac-m5pro \
//!   cargo test -p yapp-media-livekit --test mouth_to_ear -- --ignored --nocapture \
//!   --test-threads=1
//! ```
//!
//! Only the LiveKit path for now: direct calls (slice 7) add theirs as another
//! [`Path`], with the same bursts, onsets and report.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt as _;
use livekit::prelude::*;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::stats::RtcStats;
use support::netem::Netem;
use support::onset::{Bursts, FRAME, Onsets, RATE, Summary};
use support::{LiveKitEnv, T, livekit};
use time::OffsetDateTime;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use yapp_client_core::call::{
    CallControls, CallEngine, CallEvent, CallEvents, DeviceSelection, MediaPass, NoiseSuppression,
};
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::{Headless, LiveKitEngine, Pace, SAMPLE_RATE};
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend, Pass};

/// A burst every half second, 100 ms long.
const BURSTS: Bursts = Bursts {
    every: 50,
    length: 10,
};
const BURST_EVERY: Duration = Duration::from_millis(500);
/// Bursts not measured at the start (the jitter buffer settling, DFN3 loading), and
/// bursts measured.
const WARM_UP: usize = 3;
const MEASURED: usize = 16;
/// A burst heard later than this after it was said isn't that burst.
const HEARD_WITHIN: Duration = Duration::from_millis(450);
/// Joins timed for the join timeline.
const JOINS: usize = 5;
/// How far a median may rise over its baseline before the rig fails.
const REGRESSION: f64 = 1.5;

/// The way the audio goes.
#[derive(Debug, Clone, Copy)]
enum Path {
    /// Through LiveKit, as every call goes today.
    LiveKit,
}

impl Path {
    fn name(self) -> &'static str {
        match self {
            Path::LiveKit => "livekit",
        }
    }
}

/// The network between LiveKit and the people in the call.
struct Network {
    name: &'static str,
    /// `tc-netem(8)` arguments for what LiveKit sends; none for loopback as it is.
    netem: &'static [&'static str],
}

const CLEAN: Network = Network {
    name: "clean",
    netem: &[],
};
const IMPAIRED: [Network; 2] = [
    Network {
        name: "jitter 30±30 ms",
        netem: &["delay", "30ms", "30ms"],
    },
    Network {
        name: "loss 5%",
        netem: &["loss", "5%"],
    },
];

/// Passes into rooms of the test's LiveKit.
struct Rooms {
    media: LiveKit,
}

impl Rooms {
    fn new(lk: &LiveKitEnv) -> Rooms {
        let media = LiveKit::new(LiveKitConfig {
            public_url: lk.url.clone(),
            api_url: lk.api_url.clone(),
            api_key: lk.key.clone(),
            api_secret: ApiSecret::new(lk.secret.clone()),
        })
        .unwrap();
        Rooms { media }
    }

    /// A pass for someone new into `room`, allowed to send their microphone.
    fn pass(&self, room: ChannelId) -> MediaPass {
        let now = OffsetDateTime::now_utc();
        let credential = self.media.admit(&Pass {
            user: UserId::new(),
            channel: room,
            not_before: now - time::Duration::seconds(5),
            expires_at: now + time::Duration::minutes(5),
            sources: vec![yapp_protocol::share::MediaSource::Microphone],
        });
        MediaPass {
            url: credential.url,
            token: credential.token,
        }
    }
}

/// Someone in a room who notes when each burst starts being heard, and from whom.
struct Listener {
    room: Room,
    /// When each onset was heard: its frame's arrival plus its place in the frame.
    onsets: Arc<Mutex<Vec<Instant>>>,
    /// The track heard, once subscribed, for its stats.
    track: watch::Receiver<Option<RemoteAudioTrack>>,
    /// When the track was subscribed, and its first frame came out.
    subscribed: Arc<Mutex<Option<Instant>>>,
    first_frame: Arc<Mutex<Option<Instant>>>,
    /// Follows the room's events, and reads each track subscribed.
    follower: JoinHandle<()>,
    ears: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Listener {
    async fn join(pass: &MediaPass) -> Listener {
        let (room, mut events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
            .await
            .unwrap();
        let onsets = Arc::new(Mutex::new(Vec::new()));
        let subscribed = Arc::new(Mutex::new(None));
        let first_frame = Arc::new(Mutex::new(None));
        let ears = Arc::new(Mutex::new(Vec::new()));
        let (track_tx, track) = watch::channel(None);
        let follower = {
            let (onsets, subscribed, first_frame, ears) = (
                onsets.clone(),
                subscribed.clone(),
                first_frame.clone(),
                ears.clone(),
            );
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    let RoomEvent::TrackSubscribed {
                        track: RemoteTrack::Audio(track),
                        ..
                    } = event
                    else {
                        continue;
                    };
                    subscribed.lock().unwrap().get_or_insert(Instant::now());
                    let mut stream =
                        NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                    let _ = track_tx.send(Some(track));
                    let (onsets, first_frame) = (onsets.clone(), first_frame.clone());
                    let ear = tokio::spawn(async move {
                        let mut found = Onsets::default();
                        while let Some(frame) = stream.next().await {
                            let arrived = Instant::now();
                            first_frame.lock().unwrap().get_or_insert(arrived);
                            if let Some(i) = found.feed(&frame.data) {
                                onsets.lock().unwrap().push(arrived + samples(i));
                            }
                        }
                    });
                    ears.lock().unwrap().push(ear);
                }
            })
        };
        Listener {
            room,
            onsets,
            track,
            subscribed,
            first_frame,
            follower,
            ears,
        }
    }

    /// The heard track's jitter buffer totals, once it's subscribed.
    async fn jitter_buffer(&mut self) -> JitterTotals {
        let mut track = self.track.clone();
        let track = tokio::time::timeout(T, track.wait_for(Option::is_some))
            .await
            .expect("the talker's track is subscribed")
            .unwrap()
            .clone()
            .unwrap();
        let stats = track.get_stats().await.unwrap();
        stats
            .iter()
            .find_map(|s| match s {
                RtcStats::InboundRtp(rtp) => Some(JitterTotals {
                    delay: rtp.inbound.jitter_buffer_delay,
                    target: rtp.inbound.jitter_buffer_target_delay,
                    minimum: rtp.inbound.jitter_buffer_minimum_delay,
                    emitted: rtp.inbound.jitter_buffer_emitted_count,
                    concealed: rtp.inbound.concealed_samples,
                    received: rtp.inbound.total_samples_received,
                }),
                _ => None,
            })
            .unwrap_or_default()
    }

    async fn leave(self) {
        self.follower.abort();
        for ear in self.ears.lock().unwrap().drain(..) {
            ear.abort();
        }
        let _ = self.room.close().await;
    }
}

fn samples(n: usize) -> Duration {
    Duration::from_secs_f64(n as f64 / RATE as f64)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1_000.0
}

/// The jitter buffer's running totals (seconds, summed over samples emitted).
#[derive(Debug, Clone, Copy, Default)]
struct JitterTotals {
    delay: f64,
    target: f64,
    minimum: f64,
    emitted: u64,
    concealed: u64,
    received: u64,
}

/// The jitter buffer between two readings: each an average, in ms.
#[derive(Debug, Clone, Copy, Default)]
struct JitterBuffer {
    delay_ms: f64,
    target_ms: f64,
    minimum_ms: f64,
    /// Of the samples played, how many were made up for lost or late packets.
    concealed: f64,
}

impl JitterTotals {
    fn since(self, before: JitterTotals) -> JitterBuffer {
        let emitted = self.emitted.saturating_sub(before.emitted).max(1) as f64;
        let per = |now: f64, then: f64| (now - then) / emitted * 1_000.0;
        let received = self.received.saturating_sub(before.received).max(1) as f64;
        JitterBuffer {
            delay_ms: per(self.delay, before.delay),
            target_ms: per(self.target, before.target),
            minimum_ms: per(self.minimum, before.minimum),
            concealed: self.concealed.saturating_sub(before.concealed) as f64 / received,
        }
    }
}

/// One run of the rig: a preset over a network.
struct Run {
    path: Path,
    preset: NoiseSuppression,
    network: &'static str,
    /// What the talker's engine said ran, last.
    noise_ran: Option<NoiseSuppression>,
    /// DFN3's frames and stand-ins over the measured bursts.
    dfn3_frames: u64,
    dfn3_stood_in: u64,
    /// Our engine's connect, start to end.
    connect_ms: f64,
    delays_ms: Vec<f64>,
    missed: usize,
    jitter_buffer: JitterBuffer,
}

impl Run {
    /// `path/network/preset`, and what ran instead if the preset fell back: a fallen
    /// back run never compares with, or serves as, the preset's baseline.
    fn key(&self) -> String {
        let key = format!("{}/{}/{:?}", self.path.name(), self.network, self.preset);
        match self.fell_back() {
            Some(ran) => format!("{key} (ran {ran:?})"),
            None => key,
        }
    }

    /// What ran instead of the preset, if it fell back.
    fn fell_back(&self) -> Option<NoiseSuppression> {
        self.noise_ran.filter(|ran| *ran != self.preset)
    }
}

/// Times each burst through the call: the talker with `preset`, over the network as it
/// is now.
async fn run(rooms: &Rooms, preset: NoiseSuppression, network: &'static str) -> Run {
    let room = ChannelId::new();
    let mut listener = Listener::join(&rooms.pass(room)).await;

    // When each frame was made, by its number.
    let made = Arc::new(Mutex::new(Vec::<Instant>::new()));
    let say = {
        let made = made.clone();
        Arc::new(move |n: u64, frame: &mut [i16]| {
            made.lock().unwrap().push(Instant::now());
            BURSTS.fill(n, frame);
        })
    };
    let engine = LiveKitEngine::headless(Headless {
        say,
        hear: None,
        pace: Pace::Live,
    });
    let (events, mut heard_events) = CallEvents::channel();
    let controls = CallControls {
        send: true,
        // The talker needn't hear anyone.
        deafened: true,
        noise_suppression: preset,
    };
    let started = Instant::now();
    let connected = engine
        .connect(
            rooms.pass(room),
            controls,
            DeviceSelection::default(),
            events,
        )
        .await
        .unwrap();
    let connect_ms = ms(started.elapsed());

    tokio::time::sleep(BURST_EVERY * WARM_UP as u32).await;
    let jitter_before = listener.jitter_buffer().await;
    let noise_before = connected.call.stats().await.unwrap().noise_frames;
    tokio::time::sleep(BURST_EVERY * MEASURED as u32 + HEARD_WITHIN).await;
    let jitter = listener.jitter_buffer().await.since(jitter_before);
    let noise_after = connected.call.stats().await.unwrap().noise_frames;
    connected.call.hang_up().await;

    let mut noise_ran = None;
    while let Ok(event) = heard_events.try_recv() {
        if let CallEvent::NoiseSuppression(ran) = event {
            noise_ran = Some(ran);
        }
    }
    let (dfn3_frames, dfn3_stood_in) = match (noise_before, noise_after) {
        (Some(before), Some(after)) => (
            after.frames.saturating_sub(before.frames),
            after.stood_in.saturating_sub(before.stood_in),
        ),
        (None, Some(after)) => (after.frames, after.stood_in),
        _ => (0, 0),
    };

    let made = made.lock().unwrap().clone();
    let onsets = listener.onsets.lock().unwrap().clone();
    let mut delays_ms = vec![];
    let mut missed = 0;
    for k in WARM_UP..WARM_UP + MEASURED {
        let onset = BURSTS.onset(k);
        let Some(&frame_made) = made.get(onset / FRAME) else {
            missed += 1;
            continue;
        };
        let said = frame_made + samples(onset % FRAME);
        match onsets
            .iter()
            .find(|&&at| at >= said && at - said < HEARD_WITHIN)
        {
            Some(&at) => delays_ms.push(ms(at - said)),
            None => missed += 1,
        }
    }
    listener.leave().await;
    Run {
        path: Path::LiveKit,
        preset,
        network,
        noise_ran,
        dfn3_frames,
        dfn3_stood_in,
        connect_ms,
        delays_ms,
        missed,
        jitter_buffer: jitter,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: run by hand or in CI's rig step, against a LiveKit (see the header)"]
async fn mouth_to_ear_per_noise_preset() {
    let lk = livekit().expect("a LiveKit (see the header)");
    let rooms = Rooms::new(&lk);
    let mut runs = vec![];
    for preset in [
        NoiseSuppression::Off,
        NoiseSuppression::Standard,
        NoiseSuppression::Strong,
    ] {
        runs.push(run(&rooms, preset, CLEAN.name).await);
    }
    if let Some(netem) = Netem::from_env() {
        for network in &IMPAIRED {
            let _impaired = netem.impair(network.netem);
            runs.push(run(&rooms, NoiseSuppression::Strong, network.name).await);
        }
    }

    println!("\nMouth to ear, {MEASURED} bursts a run after {WARM_UP} not measured:");
    println!(
        "{:<28} {:>9} {:>8} {:>15} {:>6} {:>7} {:>8} {:>8} {:>9} {:>15} {:>9}",
        "path/network/preset",
        "ran",
        "median",
        "range",
        "p90",
        "missed",
        "jb avg",
        "jb aim",
        "conceal",
        "DFN3 frames",
        "connect"
    );
    for r in &runs {
        let s = Summary::of(&r.delays_ms);
        let (median, range, p90) = match s {
            Some(s) => (
                format!("{:.1}", s.median),
                format!("{:.1}–{:.1}", s.min, s.max),
                format!("{:.1}", s.p90),
            ),
            None => ("-".into(), "-".into(), "-".into()),
        };
        println!(
            "{:<28} {:>9} {:>8} {:>15} {:>6} {:>7} {:>8.1} {:>8.1} {:>8.1}% {:>15} {:>7.0}ms",
            r.key(),
            r.noise_ran.map_or_else(|| "-".into(), |n| format!("{n:?}")),
            median,
            range,
            p90,
            r.missed,
            r.jitter_buffer.delay_ms,
            r.jitter_buffer.target_ms,
            r.jitter_buffer.concealed * 100.0,
            format!("{} ({} filled)", r.dfn3_frames, r.dfn3_stood_in),
            r.connect_ms,
        );
    }
    println!(
        "(ms; ran: the noise suppression the talker's engine said ran, Standard if Strong \
         fell back; jb: the listener's jitter buffer, its average delay and target delay)"
    );
    let json = preset_json(&runs);
    report("mouth_to_ear", &json);

    for r in runs.iter().filter(|r| r.network == CLEAN.name) {
        assert_eq!(r.missed, 0, "{}: every burst is heard", r.key());
        // Strong may fall back on a slow machine (a debug build on a busy runner), but
        // says so: as long as it says Strong, DFN3 is what ran.
        if r.noise_ran == Some(NoiseSuppression::Strong) {
            assert!(r.dfn3_frames > 0, "{}: DFN3 ran", r.key());
        }
    }
    if let Some(path) = std::env::var_os("YAPP_RIG_BASELINE") {
        let baseline =
            std::fs::read_to_string(from_root(path)).expect("YAPP_RIG_BASELINE is readable");
        // A run that fell back is keyed by what ran, so it finds no baseline of the
        // preset's (and a baseline file's own fallen-back runs match nothing).
        for r in runs.iter().filter(|r| r.fell_back().is_none()) {
            let (Some(was), Some(now)) = (
                baseline_median(&baseline, &r.key()),
                Summary::of(&r.delays_ms),
            ) else {
                continue;
            };
            assert!(
                now.median <= was * REGRESSION,
                "{}: median {:.1} ms, over {REGRESSION}× its baseline of {was:.1} ms",
                r.key(),
                now.median
            );
        }
    }
}

/// When each step of a join happened, after "join".
#[derive(Debug, Default, Clone)]
struct Timeline {
    pass: Option<Duration>,
    connected: Option<Duration>,
    subscribed: Option<Duration>,
    first_frame: Option<Duration>,
    first_heard: Option<Duration>,
}

/// A step of the timeline: its name, and when it happened in a join.
type Step = (&'static str, fn(&Timeline) -> Option<Duration>);

const STEPS: [Step; 5] = [
    ("pass minted", |t| t.pass),
    ("call connected", |t| t.connected),
    ("listener: subscribed", |t| t.subscribed),
    ("listener: first frame", |t| t.first_frame),
    ("listener: first heard", |t| t.first_heard),
];

/// One join, timed: someone already in the room hears the talker, who says the vowel
/// from the start through our engine (Off: no model to load).
async fn join_once(rooms: &Rooms) -> Timeline {
    let room = ChannelId::new();
    let listener = Listener::join(&rooms.pass(room)).await;
    let vowel = Bursts {
        every: 100,
        length: 100,
    };
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new(move |n, frame| vowel.fill(n, frame)),
        hear: None,
        pace: Pace::Live,
    });
    let controls = CallControls {
        send: true,
        deafened: true,
        noise_suppression: NoiseSuppression::Off,
    };

    let join = Instant::now();
    let pass = rooms.pass(room);
    let pass_minted = join.elapsed();
    let connected = engine
        .connect(
            pass,
            controls,
            DeviceSelection::default(),
            CallEvents::channel().0,
        )
        .await
        .unwrap();
    let call_connected = join.elapsed();

    let deadline = Instant::now() + T;
    let first_heard = loop {
        if let Some(&at) = listener.onsets.lock().unwrap().first() {
            break Some(at);
        }
        if Instant::now() > deadline {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let since = |at: Option<Instant>| at.map(|at| at.saturating_duration_since(join));
    let timeline = Timeline {
        pass: Some(pass_minted),
        connected: Some(call_connected),
        subscribed: since(*listener.subscribed.lock().unwrap()),
        first_frame: since(*listener.first_frame.lock().unwrap()),
        first_heard: since(first_heard),
    };
    connected.call.hang_up().await;
    listener.leave().await;
    timeline
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: run by hand or in CI's rig step, against a LiveKit (see the header)"]
async fn join_timeline() {
    let lk = livekit().expect("a LiveKit (see the header)");
    let rooms = Rooms::new(&lk);
    let mut joins = vec![];
    for _ in 0..JOINS {
        joins.push(join_once(&rooms).await);
    }

    println!("\nJoin timeline over {JOINS} joins, each step's time after \"join\" (ms):");
    println!(
        "{:<24} {:>8} {:>15} {:>6}",
        "step", "median", "range", "seen"
    );
    for (name, step) in STEPS {
        let readings: Vec<f64> = joins.iter().filter_map(step).map(ms).collect();
        match Summary::of(&readings) {
            Some(s) => println!(
                "{name:<24} {:>8.1} {:>15} {:>3}/{JOINS}",
                s.median,
                format!("{:.1}–{:.1}", s.min, s.max),
                s.count
            ),
            None => println!("{name:<24} {:>8} {:>15} {:>3}/{JOINS}", "not seen", "", 0),
        }
    }
    report("join_timeline", &timeline_json(&joins));

    for (i, join) in joins.iter().enumerate() {
        assert!(join.first_heard.is_some(), "join {i}: the talker is heard");
    }
}

/// A Strong join, cold or prepared, timed as [`Timeline`] is, and when DFN3 took over.
#[derive(Debug, Default, Clone)]
struct StrongJoin {
    timeline: Timeline,
    /// Audio sent before DFN3 took over (RNNoise standing in meanwhile).
    before_dfn3: Option<Duration>,
    /// How long getting ready took, ahead of the join (prepared joins only).
    prepare: Option<Duration>,
}

/// One join with Strong, as [`join_once`], `prepared` ahead or not.
async fn join_strong(rooms: &Rooms, prepared: bool) -> StrongJoin {
    let room = ChannelId::new();
    let listener = Listener::join(&rooms.pass(room)).await;
    let vowel = Bursts {
        every: 100,
        length: 100,
    };
    let said = Arc::new(AtomicU64::new(0));
    let engine = LiveKitEngine::headless(Headless {
        say: Arc::new({
            let said = said.clone();
            move |n, frame| {
                said.fetch_max(n + 1, Ordering::SeqCst);
                vowel.fill(n, frame)
            }
        }),
        hear: None,
        pace: Pace::Live,
    });
    let controls = CallControls {
        send: true,
        deafened: true,
        noise_suppression: NoiseSuppression::Strong,
    };
    let (warm, prepare) = if prepared {
        let started = Instant::now();
        let warm = engine.prepare(NoiseSuppression::Strong).await;
        (Some(warm), Some(started.elapsed()))
    } else {
        (None, None)
    };

    let join = Instant::now();
    let pass = rooms.pass(room);
    let pass_minted = join.elapsed();
    let connected = engine
        .connect(
            pass,
            controls,
            DeviceSelection::default(),
            CallEvents::channel().0,
        )
        .await
        .unwrap();
    let call_connected = join.elapsed();
    // As client-core does: the call holds what it needs now.
    drop(warm);

    let deadline = Instant::now() + T;
    let first_heard = loop {
        if let Some(&at) = listener.onsets.lock().unwrap().first() {
            break Some(at);
        }
        if Instant::now() > deadline {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    // Once DFN3 has frames, frames said minus frames it had is what went before it.
    let deadline = Instant::now() + Duration::from_secs(20);
    let before_dfn3 = loop {
        let dfn3 = connected
            .call
            .stats()
            .await
            .ok()
            .and_then(|s| s.noise_frames)
            .map_or(0, |f| f.frames);
        if dfn3 > 0 {
            let before = said.load(Ordering::SeqCst).saturating_sub(dfn3);
            break Some(Duration::from_millis(before * 10));
        }
        if Instant::now() > deadline {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let since = |at: Option<Instant>| at.map(|at| at.saturating_duration_since(join));
    let timeline = Timeline {
        pass: Some(pass_minted),
        connected: Some(call_connected),
        subscribed: since(*listener.subscribed.lock().unwrap()),
        first_frame: since(*listener.first_frame.lock().unwrap()),
        first_heard: since(first_heard),
    };
    connected.call.hang_up().await;
    listener.leave().await;
    StrongJoin {
        timeline,
        before_dfn3,
        prepare,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement: run by hand or in CI's rig step, against a LiveKit (see the header)"]
async fn join_timeline_strong() {
    let lk = livekit().expect("a LiveKit (see the header)");
    // What starting libwebrtc takes when nothing in the process holds it (getting ready
    // keeps it started): timed before anything here starts it, each one let go again.
    let starts: Vec<f64> = (0..3)
        .map(|_| {
            let started = Instant::now();
            let runtime = livekit::rtc_engine::lk_runtime::LkRuntime::instance();
            let took = started.elapsed();
            drop(runtime);
            ms(took)
        })
        .collect();
    let rooms = Rooms::new(&lk);
    let (mut cold, mut prepared) = (vec![], vec![]);
    for _ in 0..JOINS {
        cold.push(join_strong(&rooms, false).await);
        prepared.push(join_strong(&rooms, true).await);
    }

    println!("\nStrong joins, {JOINS} cold and {JOINS} prepared, alternately (ms):");
    println!(
        "{:<26} {:>8} {:>15} {:>8} {:>15}",
        "step", "cold", "range", "prepared", "range"
    );
    type StrongStep = (&'static str, fn(&StrongJoin) -> Option<Duration>);
    let steps: [StrongStep; 7] = [
        ("pass minted", |j| j.timeline.pass),
        ("call connected", |j| j.timeline.connected),
        ("listener: subscribed", |j| j.timeline.subscribed),
        ("listener: first frame", |j| j.timeline.first_frame),
        ("listener: first heard", |j| j.timeline.first_heard),
        ("audio before DFN3", |j| j.before_dfn3),
        ("getting ready (ahead)", |j| j.prepare),
    ];
    let cell = |joins: &[StrongJoin], step: fn(&StrongJoin) -> Option<Duration>| {
        let readings: Vec<f64> = joins.iter().filter_map(step).map(ms).collect();
        match Summary::of(&readings) {
            Some(s) => (
                format!("{:.1}", s.median),
                format!("{:.1}–{:.1}", s.min, s.max),
            ),
            None => ("-".into(), String::new()),
        }
    };
    let mut json = vec![];
    for (name, step) in &steps {
        let ((c, cr), (p, pr)) = (cell(&cold, *step), cell(&prepared, *step));
        println!("{name:<26} {c:>8} {cr:>15} {p:>8} {pr:>15}");
        let readings = |joins: &[StrongJoin]| {
            joins
                .iter()
                .map(|j| json_opt(step(j).map(ms)))
                .collect::<Vec<_>>()
                .join(",")
        };
        json.push(format!(
            r#"{}:{{"cold":[{}],"prepared":[{}]}}"#,
            json_str(name),
            readings(&cold),
            readings(&prepared)
        ));
    }
    let starts_ms: Vec<String> = starts.iter().map(|ms| json_num(*ms)).collect();
    println!(
        "starting libwebrtc with nothing holding it: {} ms",
        starts_ms.join(", ")
    );
    report(
        "join_timeline_strong",
        &format!(
            r#"{{"test":"join_timeline_strong",{},"joins":{JOINS},"libwebrtc_start_ms":[{}],"steps_ms":{{{}}}}}"#,
            conditions(),
            starts_ms.join(","),
            json.join(",")
        ),
    );

    for (i, join) in cold.iter().chain(&prepared).enumerate() {
        assert!(join.timeline.first_heard.is_some(), "join {i}: heard");
        assert!(join.before_dfn3.is_some(), "join {i}: DFN3 ran");
    }
}

/// Prints `json` on one line, and writes it to `$YAPP_RIG_OUT/<test>-<unix time>.json`
/// if that's set.
fn report(test: &str, json: &str) {
    println!("RIG-JSON {json}");
    if let Some(dir) = std::env::var_os("YAPP_RIG_OUT") {
        let dir = from_root(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{test}-{}.json", unix_time()));
        std::fs::write(&file, format!("{json}\n")).unwrap();
        println!("written to {}", file.display());
    }
}

/// `path`, relative to the repository root if it isn't absolute (cargo runs tests in
/// the crate's directory).
fn from_root(path: std::ffi::OsString) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// What every report says about where it ran.
fn conditions() -> String {
    format!(
        r#""unix_time":{},"os":"{}","arch":"{}","profile":"{}","machine":{}"#,
        unix_time(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        json_str(&std::env::var("YAPP_RIG_MACHINE").unwrap_or_default()),
    )
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_num(x: f64) -> String {
    if x.is_finite() {
        format!("{x:.2}")
    } else {
        "null".into()
    }
}

fn json_opt(x: Option<f64>) -> String {
    x.map_or_else(|| "null".into(), json_num)
}

/// The preset runs as JSON: one object, its runs in `"runs"`, each with a `"key"`
/// (`path/network/preset`) to compare by.
fn preset_json(runs: &[Run]) -> String {
    let runs: Vec<String> = runs
        .iter()
        .map(|r| {
            let s = Summary::of(&r.delays_ms);
            format!(
                concat!(
                    r#"{{"key":{},"path":"{}","network":{},"preset":"{:?}","noise_ran":{},"#,
                    r#""median_ms":{},"min_ms":{},"p90_ms":{},"max_ms":{},"delays_ms":[{}],"missed":{},"#,
                    r#""jitter_buffer_delay_ms":{},"jitter_buffer_target_ms":{},"jitter_buffer_minimum_ms":{},"concealed":{},"#,
                    r#""dfn3_frames":{},"dfn3_stood_in":{},"connect_ms":{}}}"#
                ),
                json_str(&r.key()),
                r.path.name(),
                json_str(r.network),
                r.preset,
                r.noise_ran
                    .map_or_else(|| "null".into(), |n| format!("\"{n:?}\"")),
                json_opt(s.map(|s| s.median)),
                json_opt(s.map(|s| s.min)),
                json_opt(s.map(|s| s.p90)),
                json_opt(s.map(|s| s.max)),
                r.delays_ms.iter().map(|d| json_num(*d)).collect::<Vec<_>>().join(","),
                r.missed,
                json_num(r.jitter_buffer.delay_ms),
                json_num(r.jitter_buffer.target_ms),
                json_num(r.jitter_buffer.minimum_ms),
                json_num(r.jitter_buffer.concealed),
                r.dfn3_frames,
                r.dfn3_stood_in,
                json_num(r.connect_ms),
            )
        })
        .collect();
    format!(
        r#"{{"test":"mouth_to_ear",{},"bursts":{MEASURED},"warm_up":{WARM_UP},"runs":[{}]}}"#,
        conditions(),
        runs.join(",")
    )
}

/// The join timeline as JSON: each step's readings, in ms after "join", `null` where a
/// join didn't show it.
fn timeline_json(joins: &[Timeline]) -> String {
    let steps: Vec<String> = STEPS
        .iter()
        .map(|(name, step)| {
            let readings: Vec<String> = joins.iter().map(|j| json_opt(step(j).map(ms))).collect();
            format!(r#"{}:[{}]"#, json_str(name), readings.join(","))
        })
        .collect();
    format!(
        r#"{{"test":"join_timeline",{},"joins":{JOINS},"steps_ms":{{{}}}}}"#,
        conditions(),
        steps.join(",")
    )
}

/// The median the preset run in `json` (this test's own output) recorded for `key`.
fn baseline_median(json: &str, key: &str) -> Option<f64> {
    let at = json.find(&format!(r#""key":{}"#, json_str(key)))?;
    let rest = &json[at..];
    let value = &rest[rest.find(r#""median_ms":"#)? + r#""median_ms":"#.len()..];
    let end = value.find([',', '}'])?;
    value[..end].parse().ok()
}
