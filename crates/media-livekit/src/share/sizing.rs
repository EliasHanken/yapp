//! Sends a share in another size while it's on, as [`super::steps`] says: what's captured, the
//! bitrate and the pictures a second change, and who watches goes on watching.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use livekit::prelude::LocalVideoTrack;
use livekit::webrtc::stats::RtcStats;
use tokio::task::JoinHandle;

use super::encoding::{Sends, ShareSize};
use super::steps::{Steps, Went};
use crate::capture::{FrameOut, FrameSize};

/// How often it's looked who uses what: soon after somebody opens it large.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// How often it's looked whether pictures get lost: once in so many looks, so every 2 s.
const COUNT_EVERY: u32 = 8;

/// What a share shows now, and the size it's sent in. Cheap to clone.
#[derive(Clone)]
pub(super) struct Shown(Arc<Mutex<Now>>);

struct Now {
    sends: Sends,
    out: FrameOut,
    /// How large what it shows is.
    full: FrameSize,
}

impl Shown {
    /// `out` is of something `full` large, and goes out as `sends` says.
    pub(super) fn new(sends: Sends, out: FrameOut, full: FrameSize) -> Self {
        Shown(Arc::new(Mutex::new(Now { sends, out, full })))
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How it's sent now.
    pub(super) fn sends(&self) -> Sends {
        self.lock().sends
    }

    pub(super) fn fps(&self) -> u32 {
        self.lock().out.fps()
    }

    /// It shows something else now.
    pub(super) fn switch(&self, out: FrameOut, full: FrameSize) {
        let sends = {
            let mut now = self.lock();
            (now.out, now.full) = (out, full);
            now.sends
        };
        // The size may have changed since `out` was made.
        self.resize(sends.size);
    }

    /// Send it in `size` from now on. Returns how that is.
    fn resize(&self, size: ShareSize) -> super::ScreenEncoding {
        let mut now = self.lock();
        now.sends = now.sends.up_to(size);
        let encoding = now.sends.encoding(now.full.width, now.full.height);
        now.out.resize(encoding.size(), encoding.max_fps as u32);
        encoding
    }
}

/// Keeps a share in the right size while held.
pub(super) struct Sizing(JoinHandle<()>);

impl Sizing {
    /// Of the share that `track` sends, in `most` at most. Somebody watching can use `lines` of
    /// it. Nothing to do, and so `None`, where no other size than the smallest may be sent.
    pub(super) fn new(
        most: ShareSize,
        shown: Shown,
        track: LocalVideoTrack,
        lines: Arc<AtomicU32>,
    ) -> Option<Self> {
        (most > ShareSize::Smooth)
            .then(|| Sizing(tokio::spawn(keep_sized(most, shown, track, lines))))
    }
}

impl Drop for Sizing {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn keep_sized(most: ShareSize, shown: Shown, track: LocalVideoTrack, lines: Arc<AtomicU32>) {
    let (mut steps, mut size) = (Steps::new(most), ShareSize::Smooth);
    let mut before = None;
    for look in (1..=COUNT_EVERY).cycle() {
        tokio::time::sleep(LOOK_EVERY).await;
        // The smallest is the smallest, whatever gets lost.
        let went = match size > ShareSize::Smooth && look == COUNT_EVERY {
            true => {
                let now = Counted::of(&track).await;
                let before = std::mem::replace(&mut before, now);
                before.zip(now).and_then(|(b, n)| n.since(b, shown.fps()))
            }
            false => None,
        };
        let used = ShareSize::of_lines(lines.load(Ordering::SeqCst));
        let next = steps.next(Instant::now(), used, went);
        if next != size {
            tracing::info!(from = ?size, to = ?next, "the share changes its size");
            (size, before) = (next, None);
        }
        // Each time: a connection made anew sends as it was published.
        let encoding = shown.resize(size);
        if let Err(e) = track.limit_to(encoding.max_bitrate, encoding.max_fps) {
            tracing::warn!(error = %e, "the share keeps its bitrate");
        }
    }
}

/// What libwebrtc counted of a track so far.
#[derive(Debug, Clone, Copy)]
struct Counted {
    at: Instant,
    given: f64,
    sent: f64,
    encoding_s: f64,
}

impl Counted {
    async fn of(track: &LocalVideoTrack) -> Option<Counted> {
        let stats = track.get_stats().await.ok()?;
        let given = stats.iter().find_map(|s| match s {
            RtcStats::MediaSource(from) => Some(f64::from(from.video.frames)),
            _ => None,
        })?;
        stats.iter().find_map(|s| match s {
            RtcStats::OutboundRtp(out) => Some(Counted {
                at: Instant::now(),
                given,
                sent: f64::from(out.outbound.frames_encoded),
                encoding_s: out.outbound.total_encode_time,
            }),
            _ => None,
        })
    }

    /// What went since `before`, of which `fps` a second are to. `None` if nothing did, as
    /// nobody watches.
    fn since(self, before: Counted, fps: u32) -> Option<Went> {
        let sent = self.sent - before.sent;
        let most = (self.at - before.at).as_secs_f64() * f64::from(fps);
        (sent > 0.0).then(|| Went {
            due: (self.given - before.given).min(most),
            sent,
            each: Duration::from_secs_f64(((self.encoding_s - before.encoding_s) / sent).max(0.0)),
        })
    }
}
