//! How a screen share is sent: sized and paced for screen content, with 1080p60 as the
//! ceiling (M2b plan, slice 2).
//!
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
//! - **Bitrate cap.** 6 Mbit/s at 1080p, the cap the spike ran 1080p60 with: its moving
//!   test pattern used about 2 Mbit/s of it, and the encoder never reported bandwidth as
//!   its limit. Smaller sources get a share of that by their pixels, with a floor for
//!   small windows full of text. It is a ceiling, not a target: still content costs far
//!   less.
//! - **A second screen gets half.** It has 3 Mbit/s and 30 frames a second at most, and comes
//!   on top of the first (docs/plans/2026-12-27-two-screens.md): what moves belongs in the
//!   first.

use livekit::options::VideoCodec;

use yapp_protocol::share::ShareSlot;

use crate::capture::{FrameSize, fit_within};

/// The codec shares are sent in (see above).
pub(crate) const CODEC: VideoCodec = VideoCodec::H264;

/// The largest picture sent: 1080p, either way round (a portrait screen keeps its shape).
pub(crate) const LONG_SIDE: u32 = 1920;
pub(crate) const SHORT_SIDE: u32 = 1080;
/// The most frames a second sent.
pub(crate) const MAX_FPS: f64 = 60.0;
/// The bitrate cap at the full 1080p, in bits a second, and the least a share gets.
const FULL_BITRATE: u64 = 6_000_000;
const MIN_BITRATE: u64 = 1_500_000;
/// The same two for a second screen: most frames a second, and the cap at the full 1080p.
const SECOND_MAX_FPS: f64 = 30.0;
const SECOND_FULL_BITRATE: u64 = 3_000_000;

/// How one share is sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScreenEncoding {
    /// The picture sent, in pixels: the source's, scaled down to fit 1080p, both even.
    pub width: u32,
    pub height: u32,
    pub max_fps: f64,
    /// Bits a second, at most.
    pub max_bitrate: u64,
}

/// How to send a source whose frames are `width` × `height` pixels as your share in `slot`.
pub(crate) fn screen_encoding(slot: ShareSlot, width: u32, height: u32) -> ScreenEncoding {
    let within = if width >= height {
        FrameSize {
            width: LONG_SIDE,
            height: SHORT_SIDE,
        }
    } else {
        FrameSize {
            width: SHORT_SIDE,
            height: LONG_SIDE,
        }
    };
    let FrameSize { width, height } = fit_within(FrameSize { width, height }, within);
    let pixels = u64::from(width) * u64::from(height);
    let full = u64::from(LONG_SIDE) * u64::from(SHORT_SIDE);
    let (max_fps, most) = match slot {
        ShareSlot::First => (MAX_FPS, FULL_BITRATE),
        ShareSlot::Second => (SECOND_MAX_FPS, SECOND_FULL_BITRATE),
    };
    ScreenEncoding {
        width,
        height,
        max_fps,
        max_bitrate: (most * pixels / full).clamp(MIN_BITRATE, most),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(e: ScreenEncoding) -> (u32, u32) {
        (e.width, e.height)
    }

    /// Of a first share.
    fn screen_encoding(width: u32, height: u32) -> ScreenEncoding {
        super::screen_encoding(ShareSlot::First, width, height)
    }

    #[test]
    fn a_second_screen_is_as_sharp_with_half_the_bitrate_and_frames() {
        let second = |width, height| super::screen_encoding(ShareSlot::Second, width, height);
        let e = second(3840, 2160);
        assert_eq!(size(e), (1920, 1080));
        assert_eq!((e.max_fps, e.max_bitrate), (30.0, 3_000_000));
        assert_eq!(second(640, 360).max_bitrate, MIN_BITRATE);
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
        assert_eq!(e.max_bitrate, FULL_BITRATE);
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
    fn smaller_shares_get_less_bitrate_down_to_a_floor() {
        let half = screen_encoding(1920, 540).max_bitrate;
        assert_eq!(half, FULL_BITRATE / 2);
        assert_eq!(screen_encoding(640, 360).max_bitrate, MIN_BITRATE);
        assert_eq!(screen_encoding(3840, 2160).max_bitrate, FULL_BITRATE);
    }
}
