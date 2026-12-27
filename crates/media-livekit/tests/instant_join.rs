//! How long joining a voice room takes, as the person who clicks lives it (Fast voice
//! slice 5, docs/plans/2026-12-20-fast-voice.md; numbers in docs/benchmarks/voice.md).
//!
//! alice sits in a room, says a held vowel and has the test camera on. bob's app is a
//! process of its own, so its first join finds nothing warm, as after starting the app:
//! our client and engine whole (headless: no device is opened or listed), against YAPP's
//! server and a real LiveKit. Counted from calling
//! `join_voice`, which is what a click on "Join voice" does:
//!
//! - **answered**: the server gave bob the seat, and the pass with it;
//! - **in the call**: `CallState::Connected`, when the app stops saying "Connecting…";
//! - **heard**: bob's first loud sample came out at alice's;
//! - **hears**: alice's first loud sample came out at bob's;
//! - **camera**: the first picture of alice's camera is here.
//!
//! Everyone's way to both servers, there and back, goes through a relay
//! (tests/support/relay.rs) that holds it back for the round trip asked for. So bob is
//! heard after his way to LiveKit and alice's from it. With `--features testing` the way to
//! LiveKit's signalling is measured over TLS too, as people have it; YAPP's own server is
//! reached without. What it leaves out: opening real devices, loss, and noise suppression,
//! which is off. On a busy computer Strong gives way to a lighter kind, and that takes this
//! vowel for a hum; what each kind adds is in docs/benchmarks/voice.md.
//!
//! Skipped unless `YAPP_JOIN_RIG` names the UDP port the LiveKit gives out and the one it
//! is reached at, which must differ, for the relay to sit between. From the repository
//! root:
//!
//! ```sh
//! docker run -d --name yapp-join-livekit --memory 512m \
//!   -p 127.0.0.1:17970:7880/tcp -p 127.0.0.1:17972:17962/udp \
//!   -v "$PWD/<config>:/lk.yaml:ro" livekit/livekit-server:v1.14.0 --config /lk.yaml
//! YAPP_JOIN_RIG=17962:17972 YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17970 … \
//!   cargo test --release -p yapp-media-livekit --features testing --test instant_join \
//!   -- --nocapture
//! ```
//!
//! `<config>` is tests/livekit.yaml with `udp_port: 17962`, `tcp_port: 17961` and
//! `node_ip: 127.0.0.1`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sqlx::PgPool;
use support::onset::{Bursts, Summary};
use support::{Ear, LiveKitEnv, PW, Stack, eventually, livekit, relay};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use url::Url;
use yapp_client_core::call::{CallState, CameraView, TileSize, TileSizes};
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState, NoiseSuppression};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};
use yapp_media_livekit::capture::TestCamera;
use yapp_media_livekit::{Headless, LiveKitEngine, Pace, Say};

const RIG: &str = "YAPP_JOIN_RIG";
const JOINER: &str = "YAPP_JOIN_RIG_JOINER";
const ROUND_TRIPS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(40),
    Duration::from_millis(120),
];
/// How many times bob's app is started, and how often it joins each time.
const STARTS: usize = 1;
const JOINS: usize = 4;
/// How long bob's app has been open when it first joins: long enough to have got ready.
const OPEN_FOR: Duration = Duration::from_secs(8);
/// Between leaving and joining again.
const AWAY: Duration = Duration::from_millis(1_500);
const STEPS: [&str; 5] = ["answered", "in the call", "heard", "hears", "camera"];

/// One join: each of [`STEPS`] in ms after the click, if it came.
type Join = [Option<f64>; STEPS.len()];

fn vowel() -> Say {
    let vowel = Bursts {
        every: 100,
        length: 100,
    };
    Arc::new(move |n, frame| vowel.fill(n, frame))
}

fn engine(ear: &Arc<Ear>) -> LiveKitEngine {
    LiveKitEngine::headless(Headless {
        say: vowel(),
        hear: Some(ear.hear()),
        pace: Pace::Live,
    })
    .with_cameras(Arc::new(TestCamera::default()))
}

/// Signs in through `origin` and waits until the app would let you join.
async fn sign_in(name: &str, origin: Url, dir: &std::path::Path, ear: &Arc<Ear>) -> ClientHandle {
    let config = ClientConfig {
        call_engine: Some(Arc::new(engine(ear))),
        ..ClientConfig::new(origin, dir.to_owned())
    };
    let client = ClientHandle::login(config, name, PW, None).await.unwrap();
    client.set_noise_suppression(NoiseSuppression::Off);
    assert!(eventually(|| async { client.voice_known() }).await);
    client
}

fn unix_ms(at: Instant) -> f64 {
    let at = SystemTime::now() - at.elapsed();
    at.duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1_000.0
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_a_voice_room(pool: PgPool) {
    let (Some(lk), Ok(ports)) = (livekit(), std::env::var(RIG)) else {
        eprintln!("skipped: see the header");
        return;
    };
    // sqlx's runtime is one thread, which the server, alice and the relays would share.
    let options = (*pool.connect_options()).clone();
    let rig = std::thread::spawn(move || {
        let threads = tokio::runtime::Runtime::new().unwrap();
        threads.block_on(async move {
            let pool = PgPool::connect_with(options).await.unwrap();
            // Before the first call: what's trusted is read once.
            let authority = relay::Authority::new();
            trust(authority.root.clone());
            for tls in [false, true] {
                if tls && cfg!(not(feature = "testing")) {
                    println!("not over TLS: that takes --features testing");
                    break;
                }
                for round_trip in ROUND_TRIPS {
                    let tls = tls.then_some(&authority);
                    measure(&pool, &lk, &ports, Way { round_trip, tls }).await;
                }
            }
            pool.close().await;
        });
    });
    tokio::task::spawn_blocking(move || rig.join())
        .await
        .unwrap()
        .unwrap();
}

/// The way to the servers.
#[derive(Clone, Copy)]
struct Way<'a> {
    round_trip: Duration,
    /// To LiveKit's signalling: over TLS, with a certificate of theirs.
    tls: Option<&'a relay::Authority>,
}

async fn measure(pool: &PgPool, lk: &LiveKitEnv, ports: &str, way: Way<'_>) {
    let Way { round_trip, tls } = way;
    let homes = tempfile::tempdir().unwrap();
    let (given, reached) = ports.split_once(':').expect("two ports");
    let here = |port: &str| -> SocketAddr { format!("127.0.0.1:{port}").parse().unwrap() };
    let udp = relay::udp(here(given), here(reached), round_trip).await;
    let signal = Url::parse(&lk.url).unwrap();
    let signal = here(&signal.port().unwrap().to_string());
    let root = homes.path().join("root.der");
    let url = if let Some(authority) = tls {
        let end = relay::tls(signal, authority).await;
        std::fs::write(&root, &authority.root).unwrap();
        let port = relay::tcp(end, round_trip).await.port();
        format!("wss://localhost:{port}")
    } else {
        format!("ws://{}", relay::tcp(signal, round_trip).await)
    };
    let stack = Stack::start(
        pool.clone(),
        &LiveKitEnv {
            url,
            api_url: lk.api_url.clone(),
            key: lk.key.clone(),
            secret: lk.secret.clone(),
        },
    )
    .await;
    let near = stack.origin().socket_addrs(|| None).unwrap()[0];
    let origin = Url::parse(&format!("http://{}", relay::tcp(near, round_trip).await)).unwrap();

    let ear = Ear::new();
    let alice = sign_in("alice", origin.clone(), &homes.path().join("alice"), &ear).await;
    let mut rooms = Vec::new();
    for name in ["lounge", "attic"] {
        let made = alice.create_channel(
            stack.s.ws_a,
            name,
            ChannelKind::Public,
            ChannelMedium::Voice,
        );
        rooms.push(made.await.unwrap());
    }
    let room = rooms[0];
    assert!(eventually(|| async { alice.join_voice(room).await.is_ok() }).await);
    assert!(eventually(|| async { alice.call_state() == CallState::Connected }).await);
    alice.start_camera().await.unwrap();

    let (mut first, mut later) = (Vec::new(), Vec::new());
    for start in 0..STARTS {
        let home = homes.path().join(format!("bob-{start}"));
        let joiner = Joiner {
            origin: origin.to_string(),
            home: home.to_string_lossy().into_owned(),
            room,
            other: rooms[1],
            alice: stack.s.alice,
            root: root.to_string_lossy().into_owned(),
        };
        let joins = joiner.run(&ear, stack.s.bob).await;
        assert_eq!(joins.len(), JOINS, "bob's app got through its joins");
        first.push(joins[0]);
        later.extend_from_slice(&joins[1..]);
    }
    let scheme = if tls.is_some() { "wss" } else { "ws" };
    let row = format!("{scheme}, round trip {} ms", round_trip.as_millis());
    table(&format!("{row}, first join"), &first);
    table(&format!("{row}, later joins"), &later);
    alice.leave_voice().await.unwrap();
    alice.shutdown().await;
    udp.stop().await;
    stack.shutdown(Vec::new()).await;
    // Everyone of this server is gone before the next one starts afresh.
    sqlx::query("TRUNCATE users, workspaces CASCADE")
        .execute(pool)
        .await
        .unwrap();
}

/// Our calls trust `root` too.
fn trust(root: Vec<u8>) {
    #[cfg(feature = "testing")]
    yapp_media_livekit::trust(root);
    #[cfg(not(feature = "testing"))]
    drop(root);
}

/// Prints `joins` as a table, and each as a line to put runs together from.
fn table(what: &str, joins: &[Join]) {
    for join in joins {
        println!("RIG-JOIN {what}: {join:?}");
    }
    println!("\n{what} (ms after the click)");
    println!(
        "{:<12} {:>8} {:>16} {:>6}",
        "step", "median", "range", "seen"
    );
    for (i, step) in STEPS.iter().enumerate() {
        let seen: Vec<f64> = joins.iter().filter_map(|j| j[i]).collect();
        let of = joins.len();
        match Summary::of(&seen) {
            Some(s) => println!(
                "{step:<12} {:>8.0} {:>16} {:>3}/{of}",
                s.median,
                format!("{:.0}–{:.0}", s.min, s.max),
                s.count
            ),
            None => println!("{step:<12} {:>8} {:>16} {:>3}/{of}", "never", "", 0),
        }
    }
}

/// What bob's app is told, through its environment.
struct Joiner {
    origin: String,
    home: String,
    room: ChannelId,
    other: ChannelId,
    alice: UserId,
    /// The authority to trust, if that file is there.
    root: String,
}

impl Joiner {
    /// Starts bob's app, and notes from `ear` when each of its joins is heard.
    async fn run(&self, ear: &Ear, bob: UserId) -> Vec<Join> {
        let told = [
            self.origin.clone(),
            self.home.clone(),
            self.room.to_string(),
            self.other.to_string(),
            self.alice.to_string(),
            self.root.clone(),
        ];
        let mut app = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["bobs_app", "--exact", "--nocapture"])
            .env(JOINER, told.join("\n"))
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(app.stdout.take().unwrap()).lines();
        let mut joins = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            let Some(join) = line.strip_prefix("JOIN ") else {
                if line.starts_with("LOG ") {
                    println!("{line}");
                }
                continue;
            };
            let mut read = join.split(' ').map(|n| n.parse::<f64>().ok());
            let clicked = read.next().unwrap().unwrap();
            let [answered, connected, hears, camera] = [(); 4].map(|()| read.next().unwrap());
            let since = Instant::now()
                - Duration::from_secs_f64((unix_ms(Instant::now()) - clicked) / 1_000.0);
            let heard = ear.onset_after(bob, since).map(|at| unix_ms(at) - clicked);
            joins.push([answered, connected, heard, hears, camera]);
        }
        app.wait().await.unwrap();
        joins
    }
}

/// bob's app, in a process of its own: only [`joining_a_voice_room`] starts it for real.
#[tokio::test(flavor = "multi_thread")]
async fn bobs_app() {
    let Ok(told) = std::env::var(JOINER) else {
        return;
    };
    let told: Vec<&str> = told.split('\n').collect();
    let [origin, home, room, other, alice, root] = told[..] else {
        panic!("not what bob's app is told");
    };
    let (room, other): (ChannelId, ChannelId) = (room.parse().unwrap(), other.parse().unwrap());
    let alice: UserId = alice.parse().unwrap();
    // The test harness left its line open.
    println!();
    log::listen();
    if let Ok(root) = std::fs::read(root) {
        trust(root);
    }
    let ear = Ear::new();
    let client = sign_in("bob", origin.parse().unwrap(), home.as_ref(), &ear).await;
    assert_eq!(client.connection(), ConnectionState::Online);
    client.show_cameras(CameraView::Tiles(TileSizes::all(TileSize {
        width: 320,
        height: 180,
    })));
    tokio::time::sleep(OPEN_FOR).await;
    for _ in 0..JOINS {
        let clicked = Instant::now();
        let answered = tokio::spawn({
            let client = client.clone();
            async move {
                client.join_voice(room).await.unwrap();
                clicked.elapsed()
            }
        });
        let since = |at: Instant| at.saturating_duration_since(clicked);
        let (mut connected, mut hears, mut camera) = (None, None, None);
        while [connected, hears, camera].contains(&None) && clicked.elapsed() < support::T {
            if connected.is_none() && client.call_state() == CallState::Connected {
                connected = Some(clicked.elapsed());
            }
            hears = hears.or_else(|| ear.onset_after(alice, clicked).map(since));
            if camera.is_none() && client.camera_frame(alice).is_some() {
                camera = Some(clicked.elapsed());
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // Long enough to be heard at the other end as well.
        tokio::time::sleep(AWAY).await;
        let steps = [Some(answered.await.unwrap()), connected, hears, camera];
        let steps = steps.map(|s| match s {
            Some(s) => format!("{:.1}", s.as_secs_f64() * 1_000.0),
            None => "never".into(),
        });
        println!("JOIN {:.1} {}", unix_ms(clicked), steps.join(" "));
        client.leave_voice().await.unwrap();
        tokio::time::sleep(AWAY).await;
    }
    // From one room straight into another.
    client.join_voice(other).await.unwrap();
    assert!(eventually(|| async { client.call_state() == CallState::Connected }).await);
    tokio::time::sleep(AWAY).await;
    let clicked = Instant::now();
    client.join_voice(room).await.unwrap();
    let answered = clicked.elapsed();
    while !(client.call_state() == CallState::Connected
        && ear.onset_after(alice, clicked).is_some())
    {
        assert!(clicked.elapsed() < support::T, "moved");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    println!(
        "LOG moved: answered {answered:?}, hears {:?}",
        clicked.elapsed()
    );
    client.shutdown().await;
}

/// What the client and the engine log about joining, on standard output.
mod log {
    use std::fmt::Write as _;
    use std::sync::Once;

    use tracing::field::{Field, Visit};
    use tracing::{Event, Metadata, Subscriber, span};

    struct Lines;

    struct Line(String);

    impl Visit for Line {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }

    impl Subscriber for Lines {
        fn enabled(&self, about: &Metadata<'_>) -> bool {
            *about.level() <= tracing::Level::INFO
                && ["yapp_client_core::call", "yapp_media_livekit::call"]
                    .iter()
                    .any(|part| about.target().starts_with(part))
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut line = Line(String::new());
            event.record(&mut line);
            println!("LOG{}", line.0);
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    pub fn listen() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| tracing::subscriber::set_global_default(Lines).unwrap());
    }
}
