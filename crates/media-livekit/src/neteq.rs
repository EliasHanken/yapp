//! The audio jitter buffer's tuning (Fast voice slice 4): built, and off until the
//! rig's jittery and lossy profiles show it helps (docs/benchmarks/voice.md).
//!
//! One switch turns on both parts: [`TUNING_ENV`] set to `1` before the first call
//! (before libwebrtc's factory is made). Then
//! - our libwebrtc glue sets `WebRTC-Audio-NetEqDelayManagerConfig` on the factory: the
//!   buffer forgets a spike of jitter sooner (third_party/webrtc-sys/src/
//!   peer_connection_factory.cpp says why, and what it may cost);
//! - calls ask NetEq to time-stretch harder when it's far over its target
//!   (`audio_jitter_buffer_fast_accelerate`), so it drains after a spike.
//!
//! The glue reads the switch, once; this asks the factory what it read, so the two
//! parts can't disagree.

use std::sync::OnceLock;

use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;

/// Set to `1` to turn the tuning on, for the whole process.
pub const TUNING_ENV: &str = "YAPP_VOICE_NETEQ_TUNING";

/// The field trial the glue sets while the tuning is on.
pub(crate) const DELAY_MANAGER_TRIAL: &str = "WebRTC-Audio-NetEqDelayManagerConfig";

/// Whether the jitter buffer's tuning is on in this process ([`TUNING_ENV`]). Makes
/// libwebrtc's factory if no call has yet (no devices are opened for that).
pub fn tuning() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !LkRuntime::instance()
            .pc_factory()
            .field_trial(DELAY_MANAGER_TRIAL)
            .is_empty()
    })
}
