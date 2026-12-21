//! Voice pings (fast voice slice 2a, feature `voice.ping.v1`,
//! docs/plans/2026-12-20-fast-voice.md "Ping on tiles"): how long someone's voice takes
//! to reach you needs their round trip to the media server, which only their app
//! measures. While in a call, the app that holds the seat says its own round trip
//! (`PUT /v1/voice/ping`) about every [`REPORT_EVERY_S`] seconds; the server gathers
//! what came in over a moment and sends the room's figures (`voice.pings`) to the
//! devices holding that room's seats, and to no one else.
//!
//! The numbers are the reporter's word: the server only keeps them in range
//! ([`MAX_RTT_MS`]), and apps show them as numbers, never as text.

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

/// The largest round trip a report keeps, in milliseconds; more is kept as this. A
/// round trip that long is a call that isn't working, whatever the exact figure.
pub const MAX_RTT_MS: u32 = 5_000;

/// How often an app in a call reports, in seconds; the server's limit leaves room for
/// this and a little more.
pub const REPORT_EVERY_S: u64 = 5;

/// `PUT /v1/voice/ping`: your round trip to the media server now, from the device that
/// holds your seat. Not found without a seat on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePingRequest {
    /// Milliseconds; more than [`MAX_RTT_MS`] is kept as that.
    pub rtt_ms: u32,
}

/// One person's latest round trip in a call (`voice.pings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoicePingDto {
    pub user_id: UserId,
    /// Milliseconds, at most [`MAX_RTT_MS`].
    pub rtt_ms: u32,
}
