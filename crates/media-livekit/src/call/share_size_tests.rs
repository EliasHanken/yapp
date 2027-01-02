//! How large a share comes to who watches, by the size asked for, what the server allows and
//! what they can use (#1064). Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says
//! how).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use livekit::webrtc::prelude::I420Buffer;
use livekit::webrtc::stats::RtcStats;
use yapp_client_core::call::{SharePicking, ShareSupport};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::reconnect_tests::{Placed, livekit, pass, placed_by, placed_in, turn};
use super::two_shares_tests::{eventually, silent};
use super::*;
use crate::capture::{
    Capture, CaptureError, FrameOut, FrameSize, OpenSource, ScreenSource, TestPattern,
};
use crate::share::ShareSize;

const FOUR_K: FrameSize = FrameSize {
    width: 3840,
    height: 2160,
};

/// A 4K screen that moves all the time.
fn screen() -> Arc<dyn ScreenSource> {
    Arc::new(TestPattern::new(FOUR_K, 30))
}

struct Watched {
    ada: Placed,
    you: Placed,
    /// The height of the last picture that came.
    high: Arc<AtomicU32>,
    /// One came smaller again, where that's looked at.
    smaller: Arc<AtomicBool>,
}

impl Watched {
    /// Somebody can use `lines` of it, and the pictures come to be `high`.
    async fn comes(&self, lines: u32, high: u32) -> bool {
        self.ada.call.share_up_to(lines);
        eventually(async || self.high.load(Ordering::SeqCst) == high).await
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

/// Ada, who shares `screen` in `size` where the server allows `kbps`, and you, who watch it.
async fn watched(
    screen: Arc<dyn ScreenSource>,
    size: ShareSize,
    kbps: Option<u32>,
) -> Option<Watched> {
    let (media, channel) = (livekit()?, ChannelId::new());
    let sources = [MediaSource::Microphone, MediaSource::ScreenShare];
    let mut pass = pass(&media, channel, &sources);
    pass.share_max_kbps = kbps;
    let engine = LiveKitEngine::headless(silent())
        .with_screens(screen)
        .with_share_size(size);
    let ada = placed_by(engine, media, channel, pass).await;
    let you = placed_in(channel, silent()).await?;
    let target = ShareTarget::Screen(1);
    (ada.call.share(ShareSlot::First, target, true).await).unwrap();
    let who = ada.call.room.local_participant().identity().to_string();
    let high = Arc::new(AtomicU32::new(0));
    let last = high.clone();
    let frames = ShareFrames::new(move |picture| last.store(picture.height, Ordering::SeqCst));
    you.call.watch(&who, ShareSlot::First, frames);
    let comes = async || high.load(Ordering::SeqCst) > 0;
    assert!(eventually(comes).await, "{size:?}");
    Some(Watched {
        ada,
        you,
        high,
        smaller: Default::default(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_comes_in_the_largest_size_the_server_allows() {
    let _turn = turn().await;
    let four_k = match cfg!(target_os = "macos") {
        true => 2160,
        false => 1440,
    };
    for (size, kbps, high) in [
        (ShareSize::Smooth, Some(20_000), 1080),
        (ShareSize::Sharp, Some(20_000), 1440),
        (ShareSize::FourK, Some(20_000), four_k),
        (ShareSize::FourK, Some(12_000), 1440),
        (ShareSize::FourK, Some(6_000), 1080),
        (ShareSize::FourK, None, 1080),
    ] {
        let Some(share) = watched(screen(), size, kbps).await else {
            return;
        };
        let came = share.high.load(Ordering::SeqCst);
        assert_eq!(came, 1080, "until somebody can use more");
        assert!(share.comes(2160, high).await, "{size:?}, {kbps:?}");
        share.over().await;
    }
}

/// The same picture goes on for who watches, larger and smaller.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_follows_what_somebody_can_use() {
    let _turn = turn().await;
    let Some(share) = watched(screen(), ShareSize::Sharp, Some(20_000)).await else {
        return;
    };
    let from = Instant::now();
    assert!(share.comes(1440, 1440).await);
    let up = from.elapsed();
    let from = Instant::now();
    assert!(share.comes(1080, 1080).await);
    let down = from.elapsed();
    eprintln!("larger after {up:?}, smaller after {down:?}");
    assert!(down > Duration::from_secs(4), "not at once: {down:?}");
    // Shown anew, it isn't small until somebody says so.
    assert!(share.comes(1440, 1440).await);
    share.over().await;
}

/// Nobody watches for a while: what wasn't sent meanwhile isn't lost, and it goes on as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_nobody_watches_for_a_while_goes_on_as_large() {
    let _turn = turn().await;
    let Some(share) = watched(screen(), ShareSize::Sharp, Some(20_000)).await else {
        return;
    };
    assert!(share.comes(1440, 1440).await);
    let who = share.ada.call.room.local_participant().identity();
    let who = who.to_string();
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        share.you.call.unwatch(&who, ShareSlot::First);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (last, smaller) = (share.high.clone(), share.smaller.clone());
        let frames = ShareFrames::new(move |picture| {
            last.store(picture.height, Ordering::SeqCst);
            smaller.fetch_or(picture.height < 1440, Ordering::SeqCst);
        });
        share.you.call.watch(&who, ShareSlot::First, frames);
    }
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(share.high.load(Ordering::SeqCst), 1440);
    assert!(!share.smaller.load(Ordering::SeqCst), "nor in between");
    share.over().await;
}

/// A made-up 4K screen: a page of small marks that stands still, or a picture that moves all
/// over and sparkles, harder to send than most games.
#[derive(Clone, Copy, Debug)]
struct Drawn {
    moves: bool,
}

/// How far a picture that moves gets before it starts over.
const ROOM: usize = 256;

impl Drawn {
    /// The brightness of each dot, [`ROOM`] larger each way than `size`.
    fn sheet(self, size: FrameSize) -> Vec<u8> {
        let (width, height) = (size.width as usize + ROOM, size.height as usize + ROOM);
        let mut random = 7_u32;
        let mut next = || {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 24) as u8
        };
        // Hills of many sizes for the game, marks as large as letters for the page.
        let letters: Vec<u8> = (0..width * height / 16).map(|_| next()).collect();
        let hills: Vec<u8> = (0..width * height / 1024 + width).map(|_| next()).collect();
        let dot = |x: usize, y: usize| match self.moves {
            true => {
                let wave = (x as f32 / 37.0).sin() * (y as f32 / 53.0).cos();
                let hill = f32::from(hills[y / 32 * (width / 32) + x / 32]) / 6.0;
                let grain = f32::from(letters[y / 4 * (width / 4) + x / 4]) / 16.0;
                (100.0 + 50.0 * wave + hill + grain) as u8
            }
            false => match y % 24 < 14 && letters[y / 4 * (width / 4) + x / 4] > 150 {
                true => 40,
                false => 235,
            },
        };
        let dots = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        dots.map(|(x, y)| dot(x, y)).collect()
    }
}

impl ScreenSource for Drawn {
    fn support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }

    fn open(
        &self,
        _: ShareTarget,
        _: bool,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn OpenSource>, CaptureError> {
        Ok(Box::new(*self))
    }
}

struct Ends(Arc<AtomicBool>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl OpenSource for Drawn {
    fn size(&self) -> FrameSize {
        FOUR_K
    }

    fn shows_this_app(&self) -> bool {
        false
    }

    /// Drawn as large as it's sent: what it takes to scale a real screen isn't in it.
    fn start(self: Box<Self>, out: FrameOut) -> Result<Capture, CaptureError> {
        let over = Arc::new(AtomicBool::new(false));
        let ends = Ends(over.clone());
        std::thread::spawn(move || {
            let mut size = out.size();
            let mut sheet = self.sheet(size);
            let mut due = Instant::now();
            for n in 0_usize.. {
                if over.load(Ordering::SeqCst) {
                    return;
                }
                if size != out.size() {
                    size = out.size();
                    sheet = self.sheet(size);
                }
                let (width, height) = (size.width as usize, size.height as usize);
                let at = if self.moves { n * 5 % ROOM } else { 0 };
                let mut picture = I420Buffer::new(size.width, size.height);
                let stride = picture.strides().0 as usize;
                let (y, u, v) = picture.data_mut();
                for (row, line) in y.chunks_mut(stride).take(height).enumerate() {
                    let from = (row + at / 2) * (width + ROOM) + at;
                    line[..width].copy_from_slice(&sheet[from..from + width]);
                    if self.moves && row % 8 == n % 8 {
                        let sparks = line[..width].iter_mut().step_by(7 + row % 5);
                        sparks.for_each(|dot| *dot = dot.wrapping_add(60));
                    }
                }
                u.fill(120);
                v.fill(135);
                out.frame(picture);
                due += Duration::from_secs(1) / out.fps();
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        });
        Ok(Capture::new(ends))
    }
}

/// What ada sent, and how long that took to encode, so far.
#[derive(Clone, Copy, Debug, Default)]
struct SentSoFar {
    given: f64,
    encoded: f64,
    encoding_s: f64,
    bytes: f64,
    /// The bits a second libwebrtc lets the encoder use now.
    may_use: f64,
}

async fn sent(ada: &Placed) -> (SentSoFar, String) {
    let stats = ada.call.room.get_stats().await.unwrap().publisher_stats;
    let (mut so_far, mut by) = (SentSoFar::default(), String::new());
    for s in &stats {
        match s {
            RtcStats::OutboundRtp(out) if out.stream.kind == "video" => {
                so_far.encoded = f64::from(out.outbound.frames_encoded);
                so_far.encoding_s = out.outbound.total_encode_time;
                so_far.bytes = out.sent.bytes_sent as f64;
                so_far.may_use = out.outbound.target_bitrate;
                by = out.outbound.encoder_implementation.clone();
            }
            RtcStats::MediaSource(from) if from.source.kind == "video" => {
                so_far.given = f64::from(from.video.frames);
            }
            _ => {}
        }
    }
    (so_far, by)
}

/// Two to three minutes: `cargo test -p yapp-media-livekit --lib each_size_costs -- --ignored
/// --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, run by hand"]
async fn what_each_size_costs() {
    for moves in [false, true] {
        for size in [ShareSize::Smooth, ShareSize::Sharp, ShareSize::FourK] {
            let screen = Arc::new(Drawn { moves });
            let Some(share) = watched(screen, size, Some(20_000)).await else {
                return;
            };
            let high = [1080, 1440, 2160][size as usize];
            assert!(share.comes(2160, high).await, "{size:?}");
            // Until libwebrtc knows how much the line carries.
            tokio::time::sleep(Duration::from_secs(if moves { 25 } else { 5 })).await;
            let (before, _) = sent(&share.ada).await;
            let from = Instant::now();
            tokio::time::sleep(Duration::from_secs(6)).await;
            let (after, by) = sent(&share.ada).await;
            let seconds = from.elapsed().as_secs_f64();
            let encoded = after.encoded - before.encoded;
            println!(
                "{} {size:?}: {:.0} of {:.0} pictures a second, {:.1} ms each, {:.2} of {:.1} Mbit/s, {by}",
                if moves { "moving" } else { "still text" },
                encoded / seconds,
                (after.given - before.given) / seconds,
                (after.encoding_s - before.encoding_s) * 1000.0 / encoded,
                (after.bytes - before.bytes) * 8.0 / 1e6 / seconds,
                after.may_use / 1e6,
            );
            share.over().await;
        }
    }
}

/// A share that moves, opened large right at the start: libwebrtc doesn't know yet how much the
/// line carries. Each second, how large it came, what went and what was lost. Half a minute
/// each: `cargo test -p yapp-media-livekit --lib opened_large_at_once -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, run by hand"]
async fn opened_large_at_once_while_it_moves() {
    for size in [ShareSize::Sharp, ShareSize::FourK] {
        let screen = Arc::new(Drawn { moves: true });
        let Some(share) = watched(screen, size, Some(20_000)).await else {
            return;
        };
        share.ada.call.share_up_to(2160);
        let (mut before, _) = sent(&share.ada).await;
        println!("{size:?}: {:.1} Mbit/s at first", before.may_use / 1e6);
        for second in 1..=30 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (now, _) = sent(&share.ada).await;
            println!(
                "{size:?} {second:>2} s: {} lines, {:.0} of {:.0} pictures, {:.1} ms each, {:.1} of {:.1} Mbit/s",
                share.high.load(Ordering::SeqCst),
                now.encoded - before.encoded,
                now.given - before.given,
                (now.encoding_s - before.encoding_s) * 1000.0 / (now.encoded - before.encoded),
                (now.bytes - before.bytes) * 8.0 / 1e6,
                now.may_use / 1e6,
            );
            before = now;
        }
        share.over().await;
    }
}
