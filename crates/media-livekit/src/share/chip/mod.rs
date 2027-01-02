//! Shares encoded by the graphics chip on Windows, through Windows' own encoder (#1023): 1080p60
//! takes about a tenth of one processor core there, and with the processor's encoder half of one
//! or more. On a Mac VideoToolbox does this already, and Linux has the processor alone.
//!
//! - **Automatic, or off** ([`use_chip`]). Off goes at once, for a share that is on too; back on
//!   goes for the next one.
//! - **Which chips** ([`is_good`]): GeForce. AMD's in the processor made fast pictures clearly
//!   coarser than the processor does. Its cards and Intel's chips weren't measured.
//! - **Up to 1080p60** ([`is_for_the_chip`]): larger ones weren't measured enough yet.
//! - **The way back**: where no chip can, and from the very picture on at which one fails or
//!   hangs, libwebrtc's own encoder does it, and who watches gets that picture. A share tries the
//!   chip again once its size changes, and after [`MOST_FAILURES`] nothing does until the app
//!   starts again. Nor does anything while an encoder that was told to end still hangs. A picture
//!   nobody could show is a failure too ([`bytes::checked`]).
//! - **A slow line gets fewer pictures**: [`pace`].
//!
//! [`worker`] gives each encoder a thread, and `windows` is the encoder itself.

mod bytes;
mod pace;
mod windows;
mod worker;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use livekit::webrtc::native::own_h264::{
    H264Encoder, H264Outcome, H264Picture, H264Wanted, use_own_h264,
};

use pace::Pace;
use worker::{ENDING_TAKES, OPENING_TAKES, Picture, Worker};

/// So many times an encoder may fail before none is tried any more.
const MOST_FAILURES: u32 = 3;

static OFF: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);

/// Let the graphics chip encode shares where it's good at it, or never.
pub(crate) fn use_chip(on: bool) {
    OFF.store(!on, Ordering::SeqCst);
}

/// From now on shares ask the chip first.
pub(super) fn offer() {
    use_own_h264(open);
}

fn may_be_used() -> bool {
    !OFF.load(Ordering::SeqCst) && FAILURES.load(Ordering::SeqCst) < MOST_FAILURES
}

fn failed(why: &str) {
    let times = FAILURES.fetch_add(1, Ordering::SeqCst) + 1;
    tracing::warn!(%why, times, "the graphics chip failed: the processor encodes the share");
}

/// Whether the maker's chips (by PCI number) do a share at least as well as the processor.
fn is_good(maker: u32) -> bool {
    const NVIDIA: u32 = 0x10de;
    maker == NVIDIA
}

/// No more dots and pictures a second than 1080p60 has, either way round.
fn is_for_the_chip(wanted: &H264Wanted) -> bool {
    let (long, short) = (
        wanted.width.max(wanted.height),
        wanted.width.min(wanted.height),
    );
    long <= 1920 && short <= 1080 && wanted.fps <= 60
}

/// Why a share isn't even tried on the chip.
fn not_tried(wanted: &H264Wanted) -> Option<&'static str> {
    if OFF.load(Ordering::SeqCst) {
        Some("it's turned off")
    } else if !may_be_used() {
        Some("it failed too often")
    } else if !is_for_the_chip(wanted) {
        Some("the share is too large for it")
    } else if worker::one_hangs(ENDING_TAKES) {
        Some("an encoder from before still hangs")
    } else {
        None
    }
}

fn open(wanted: &H264Wanted) -> Option<Box<dyn H264Encoder>> {
    if let Some(why) = not_tried(wanted) {
        tracing::info!(
            why,
            ?wanted,
            "the processor encodes the share, not the graphics chip"
        );
        return None;
    }
    OnChip::open(*wanted, is_good).map(|encoder| Box::new(encoder) as _)
}

/// A share's encoder on the chip.
struct OnChip {
    worker: Worker,
    /// Dots in a row.
    width: usize,
    pace: Pace,
    opened: Instant,
    /// What [`Pace`] counts from that on.
    begins: Duration,
    /// Nothing is to be sent at all.
    paused: bool,
    told: u32,
    /// The last picture's memory, for the next.
    spare: Picture,
}

impl OnChip {
    /// On the first chip whose maker is `good`, as Windows lists them, and that can.
    fn open(wanted: H264Wanted, good: fn(u32) -> bool) -> Option<OnChip> {
        let from = Instant::now();
        let worker = Worker::start(move || {
            let chips = windows::adapters()?;
            let mut tried = Err(::windows::core::Error::empty());
            for chip in chips.iter().filter(|chip| good(chip.maker)) {
                tried = windows::Encoder::open(chip, wanted);
                match &tried {
                    Ok(_) => {
                        tracing::info!(chip = chip.name, ?wanted, took = ?from.elapsed(), "the graphics chip encodes the share");
                        break;
                    }
                    Err(why) => tracing::info!(chip = chip.name, %why, "it can't encode a share"),
                }
            }
            tried
        });
        let worker = match worker {
            Ok(worker) => worker,
            Err(why) => {
                // None that's good is no failure, and found out at once.
                match from.elapsed() < OPENING_TAKES {
                    true => tracing::info!(%why, "no graphics chip for the share"),
                    false => failed(&why),
                }
                return None;
            }
        };
        let mut pace = Pace::new((wanted.width, wanted.height), wanted.fps, wanted.start_bps);
        if wanted.goes_on {
            pace = pace.goes_on(Duration::from_millis(wanted.owes_ms.into()));
        }
        Some(OnChip {
            worker,
            width: wanted.width as usize,
            begins: pace.begins(),
            pace,
            opened: Instant::now(),
            paused: false,
            told: wanted.start_bps,
            spare: Picture::default(),
        })
    }
}

impl H264Encoder for OnChip {
    fn owes_ms(&self) -> u32 {
        self.pace.owes().as_millis() as u32
    }

    fn set_rates(&mut self, bps: u32, fps: f64) {
        let paused = bps == 0;
        if paused != std::mem::replace(&mut self.paused, paused) {
            tracing::info!(
                paused,
                "nothing of the share may be sent, or something again"
            );
        }
        if paused {
            return;
        }
        let tell = self.pace.allow(bps, fps);
        if tell != self.told {
            self.told = tell;
            self.worker.set_rate(tell);
        }
    }

    fn encode(
        &mut self,
        picture: &H264Picture<'_>,
        key_frame: bool,
        coded: &mut Vec<u8>,
    ) -> H264Outcome {
        if !may_be_used() {
            return H264Outcome::Lost;
        }
        if self.paused {
            return H264Outcome::Skipped;
        }
        let at = self.begins + self.opened.elapsed();
        if !self.pace.takes(at, key_frame) {
            if let Some(held) = self.pace.held_up() {
                tracing::info!(
                    ?held,
                    "no picture of the share went for a while: the line is slow"
                );
            }
            return H264Outcome::Skipped;
        }
        let mut next = std::mem::take(&mut self.spare);
        next.key_frame = key_frame;
        next.coded.clear();
        bytes::to_nv12(
            (picture.y, picture.stride_y),
            (picture.u, picture.stride_u),
            (picture.v, picture.stride_v),
            self.width,
            &mut next.nv12,
        );
        let came = self.worker.encode(next).and_then(|came| {
            let key_frame = bytes::checked(&came.coded, key_frame)?;
            Ok((came, key_frame))
        });
        match came {
            Ok((mut came, is_key_frame)) => {
                std::mem::swap(coded, &mut came.coded);
                self.pace.went(coded.len());
                let outcome = match is_key_frame {
                    true => H264Outcome::CodedKeyFrame,
                    false => H264Outcome::Coded,
                };
                self.spare = came;
                outcome
            }
            Err(why) => {
                failed(&why);
                H264Outcome::Lost
            }
        }
    }
}

#[cfg(test)]
mod tests;
