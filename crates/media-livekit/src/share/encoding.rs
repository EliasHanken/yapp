//! How a screen share is sent: sized and paced for screen content (M2b plan, slice 2), in one
//! of three sizes (#1064, where they were measured).
//!
//! - **Three sizes** ([`ShareSize`]): Smooth is 1080p60 with up to 10 Mbit/s, Sharp 1440p60 with
//!   up to 12, and 4K has 30 pictures a second with up to 20. Small text gets sharp from a
//!   larger picture and hardly from more bits; a game the other way round.
//! - **Never more than the server allows** ([`Sends::most_bitrate`]). A size that needs more isn't
//!   sent, but the largest below it that doesn't; Smooth always is, with what there is.
//! - **4K only from a Mac**, whose chip encodes it. Elsewhere the processor does it, and can't;
//!   on Windows the chip does up to 1080p60 (`chip`).
//! - **What is smaller keeps its pictures.** A screen or window that one of the smaller sizes
//!   holds as it is has as many a second as that, also where 4K was asked for.
//! - **No larger than somebody uses**, and smaller while pictures get lost: see [`super::steps`].
//! - **Resolution is kept, frames go first.** Text and UI are unreadable once scaled
//!   down, while a slide or a code editor loses little at fewer frames a second. So the
//!   track asks libwebrtc to `MaintainResolution`: under a tight link or a busy encoder
//!   it drops frames rather than pixels (it's also LiveKit's default for screen shares;
//!   said here because the product depends on it).
//! - **One layer, no simulcast.** Watching is on demand, so most shares have one or two
//!   watchers, and often none. Simulcast would encode two or three layers on the sharer
//!   for watchers who may not exist (CPU, and hardware encoder sessions), and its lower
//!   layers are smaller pictures, exactly what text can't take. A watcher on a poor link
//!   gets fewer frames instead. Slice 5's measurements may revisit this.
//! - **H.264.** On macOS it is VideoToolbox's hardware encoder: about 5 ms a frame at
//!   1080p60 in the spike, where software VP8 took up to two cores and fell to a few
//!   frames a second (docs/research/screen-capture.md, section 2). Windows and Linux
//!   watchers' H.264 decoders are still to be checked there (section 7 of that doc,
//!   #25 and #26). That is a risk: if they fall short, those platforms send VP8
//!   instead, a change of [`CODEC`] alone.
//! - **The bitrate is a ceiling**, not a target: still content costs far less. A small window
//!   has the same, as the share may be switched to a whole screen: LiveKit sets the cap once,
//!   as the track is published, and with a small window's a whole screen came blurred
//!   (tests/switch_share.rs).
//! - **A second screen gets less.** It's always 1080p, with 3 Mbit/s and 30 frames a second at
//!   most, and comes on top of the first (docs/plans/2026-12-27-two-screens.md): what moves
//!   belongs in the first.

use livekit::options::VideoCodec;

use yapp_protocol::share::ShareSlot;

use crate::capture::{FrameSize, fit_within};

/// The codec shares are sent in (see above).
pub(crate) const CODEC: VideoCodec = VideoCodec::H264;

/// How large a first share is sent at most. A smaller window or screen is never scaled up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShareSize {
    /// 1080p, for what moves.
    #[default]
    Smooth,
    /// 1440p, for small text.
    Sharp,
    /// 2160p, for when it has to be exact: half the pictures.
    FourK,
}

/// The most of one size.
struct Most {
    /// Either way round: a portrait screen keeps its shape.
    long: u32,
    short: u32,
    fps: f64,
    /// Bits a second.
    bitrate: u64,
}

/// A second screen's.
const SECOND: Most = Most {
    long: 1920,
    short: 1080,
    fps: 30.0,
    bitrate: 3_000_000,
};

impl ShareSize {
    /// From the largest on.
    const ALL: [ShareSize; 3] = [ShareSize::FourK, ShareSize::Sharp, ShareSize::Smooth];

    fn most(self) -> Most {
        let (long, short, fps, bitrate) = match self {
            ShareSize::Smooth => (1920, 1080, 60.0, 10_000_000),
            ShareSize::Sharp => (2560, 1440, 60.0, 12_000_000),
            ShareSize::FourK => (3840, 2160, 30.0, 20_000_000),
        };
        Most {
            long,
            short,
            fps,
            bitrate,
        }
    }

    /// The pictures a second of a source `long` by `short`, sent in this size at most: as many as
    /// in the smallest that holds all of it, as nothing is gained from fewer.
    fn fps_of(self, long: u32, short: u32) -> f64 {
        let holds = |most: &Most| long <= most.long && short <= most.short;
        let sizes = ShareSize::ALL.into_iter().rev();
        let mut sizes = sizes.filter(|size| *size <= self).map(ShareSize::most);
        sizes.find(holds).unwrap_or_else(|| self.most()).fps
    }

    /// The next smaller one, if there is one.
    pub(super) fn below(self) -> Option<ShareSize> {
        ShareSize::ALL.into_iter().find(|size| *size < self)
    }

    /// The largest of which somebody uses all, who can use `lines` of a picture.
    pub(super) fn of_lines(lines: u32) -> ShareSize {
        let all_used = |size: &ShareSize| size.most().short <= lines;
        (ShareSize::ALL.into_iter().find(all_used)).unwrap_or_default()
    }

    /// Whether this computer can send it.
    fn can_be_sent(self) -> bool {
        self < ShareSize::FourK || cfg!(target_os = "macos")
    }
}

/// How your share in one [`ShareSlot`] is to be sent, whatever it shows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sends {
    pub slot: ShareSlot,
    /// The size asked for.
    pub size: ShareSize,
    /// The most bits a second the server allows; `None` from one too old to say, which gets
    /// no larger size than Smooth.
    pub most_bitrate: Option<u64>,
}

/// How one share is sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScreenEncoding {
    /// The picture sent, in pixels: the source's, scaled down to fit its size, both even.
    pub width: u32,
    pub height: u32,
    pub max_fps: f64,
    /// Bits a second, at most.
    pub max_bitrate: u64,
}

impl ScreenEncoding {
    pub(super) fn size(self) -> FrameSize {
        FrameSize {
            width: self.width,
            height: self.height,
        }
    }
}

impl Sends {
    /// The same in `size` at most.
    pub(super) fn up_to(self, size: ShareSize) -> Sends {
        Sends { size, ..self }
    }

    /// The largest size up to the one asked for that may and can be sent.
    pub(super) fn allowed(self) -> ShareSize {
        let most = (self.most_bitrate).unwrap_or(ShareSize::Smooth.most().bitrate);
        let fits = |size: &ShareSize| {
            *size <= self.size && size.can_be_sent() && size.most().bitrate <= most
        };
        (ShareSize::ALL.into_iter().find(fits)).unwrap_or_default()
    }

    /// How to send a source whose frames are `width` × `height` pixels.
    pub(crate) fn encoding(self, width: u32, height: u32) -> ScreenEncoding {
        let (long, short) = (width.max(height), width.min(height));
        let (most, fps) = match self.slot {
            ShareSlot::First => {
                let size = self.allowed();
                (size.most(), size.fps_of(long, short))
            }
            ShareSlot::Second => (SECOND, SECOND.fps),
        };
        let (within_width, within_height) = match width >= height {
            true => (most.long, most.short),
            false => (most.short, most.long),
        };
        let within = FrameSize {
            width: within_width,
            height: within_height,
        };
        let FrameSize { width, height } = fit_within(FrameSize { width, height }, within);
        ScreenEncoding {
            width,
            height,
            max_fps: fps,
            max_bitrate: most.bitrate.min(self.most_bitrate.unwrap_or(u64::MAX)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(e: ScreenEncoding) -> (u32, u32) {
        (e.width, e.height)
    }

    fn sends(slot: ShareSlot, size: ShareSize, mbit: impl Into<Option<u64>>) -> Sends {
        Sends {
            slot,
            size,
            most_bitrate: mbit.into().map(|mbit| mbit * 1_000_000),
        }
    }

    /// Nothing is scaled down that 1440p holds, so there's nothing to pay for with pictures.
    #[cfg(target_os = "macos")]
    #[test]
    fn four_k_halves_the_pictures_only_of_what_is_larger_than_the_sizes_below() {
        let four_k = sends(ShareSlot::First, ShareSize::FourK, 20);
        for (source, fps) in [
            ((1920, 1080), 60.0),
            ((2560, 1440), 60.0),
            ((1440, 2560), 60.0),
            ((800, 600), 60.0),
            ((2562, 1440), 30.0),
            ((1440, 1600), 60.0),
            ((1600, 1600), 30.0),
            ((3840, 2160), 30.0),
            ((5120, 2880), 30.0),
        ] {
            let sent = four_k.encoding(source.0, source.1);
            assert_eq!(sent.max_fps, fps, "{source:?}");
            assert_eq!(sent.max_bitrate, 20_000_000, "{source:?}");
        }
        assert_eq!(size(four_k.encoding(2560, 1440)), (2560, 1440));
    }

    /// Of a first share, as the app sends it.
    fn screen_encoding(width: u32, height: u32) -> ScreenEncoding {
        sends(ShareSlot::First, ShareSize::Smooth, 20).encoding(width, height)
    }

    /// The height, pictures a second and megabits of a 5K screen sent in `size` where the
    /// server allows `mbit`.
    fn of_5k(size: ShareSize, mbit: impl Into<Option<u64>>) -> (u32, u32, f64) {
        let e = sends(ShareSlot::First, size, mbit).encoding(5120, 2880);
        (e.height, e.max_fps as u32, e.max_bitrate as f64 / 1e6)
    }

    const SMOOTH: (u32, u32, f64) = (1080, 60, 10.0);
    const SHARP: (u32, u32, f64) = (1440, 60, 12.0);
    /// Only a Mac sends it.
    const FOUR_K: (u32, u32, f64) = match cfg!(target_os = "macos") {
        true => (2160, 30, 20.0),
        false => SHARP,
    };

    #[test]
    fn each_size_has_its_pictures_and_bitrate() {
        assert_eq!(of_5k(ShareSize::Smooth, 20), SMOOTH);
        assert_eq!(of_5k(ShareSize::Sharp, 20), SHARP);
        assert_eq!(of_5k(ShareSize::FourK, 20), FOUR_K);
    }

    #[test]
    fn a_server_that_allows_less_gets_the_largest_size_that_fits() {
        assert_eq!(of_5k(ShareSize::FourK, 19), SHARP);
        assert_eq!(of_5k(ShareSize::FourK, 12), SHARP);
        assert_eq!(of_5k(ShareSize::Sharp, 11), SMOOTH);
        assert_eq!(of_5k(ShareSize::FourK, 4), (1080, 60, 4.0), "never less");
        assert_eq!(of_5k(ShareSize::Smooth, 50), SMOOTH, "nor more than asked");
    }

    #[test]
    fn a_server_that_says_nothing_gets_what_everybody_sends() {
        for size in ShareSize::ALL {
            assert_eq!(of_5k(size, None), SMOOTH);
        }
    }

    #[test]
    fn a_second_screen_is_1080p_with_less_whatever_the_first_is() {
        for size in ShareSize::ALL {
            let e = sends(ShareSlot::Second, size, 20).encoding(3840, 2160);
            assert_eq!(super::tests::size(e), (1920, 1080));
            assert_eq!((e.max_fps, e.max_bitrate), (30.0, 3_000_000));
            let held = sends(ShareSlot::Second, size, 2).encoding(3840, 2160);
            assert_eq!(held.max_bitrate, 2_000_000);
        }
    }

    /// AV1 and VP9 are left out of the app on Windows and Linux for its size
    /// (third_party/README.md). On macOS libwebrtc's own Objective-C classes name them, so
    /// they stay.
    #[test]
    fn only_the_codecs_in_use_are_offered_to_receive() {
        use livekit::webrtc::{MediaType, peer_connection_factory::PeerConnectionFactory};
        let can_receive =
            PeerConnectionFactory::default().get_rtp_receiver_capabilities(MediaType::Video);
        let has = |codec: &str| {
            can_receive
                .codecs
                .iter()
                .any(|c| c.mime_type.eq_ignore_ascii_case(codec))
        };
        assert!(has("video/VP8"), "what the SDK falls back to");
        for left_out in ["video/AV1", "video/VP9"] {
            assert_eq!(has(left_out), cfg!(target_os = "macos"), "{left_out}");
        }
    }

    #[test]
    fn a_1080p_source_is_sent_as_it_is_at_up_to_60_fps() {
        let e = screen_encoding(1920, 1080);
        assert_eq!(size(e), (1920, 1080));
        assert_eq!(e.max_fps, 60.0);
        assert_eq!(e.max_bitrate, 10_000_000);
    }

    #[test]
    fn a_bigger_source_is_scaled_down_to_fit_1080p_keeping_its_shape() {
        assert_eq!(size(screen_encoding(3840, 2160)), (1920, 1080), "4K");
        assert_eq!(
            size(screen_encoding(3024, 1964)),
            (1662, 1080),
            "a 14-inch MacBook Pro's Retina screen"
        );
        assert_eq!(
            size(screen_encoding(5120, 1440)),
            (1920, 540),
            "an ultrawide"
        );
        assert_eq!(
            size(screen_encoding(2160, 3840)),
            (1080, 1920),
            "a portrait screen stays portrait"
        );
    }

    #[test]
    fn a_smaller_source_is_never_scaled_up() {
        assert_eq!(size(screen_encoding(1280, 720)), (1280, 720));
        assert_eq!(size(screen_encoding(801, 601)), (800, 600), "even sides");
        assert_eq!(size(screen_encoding(1, 1)), (2, 2), "never empty");
    }

    #[test]
    fn a_small_window_has_the_cap_of_a_whole_screen_it_may_be_switched_to() {
        for slot in ShareSlot::BOTH {
            let sends = sends(slot, ShareSize::Smooth, 20);
            let cap = |width, height| sends.encoding(width, height).max_bitrate;
            assert_eq!(cap(640, 360), cap(3840, 2160));
        }
    }
}
