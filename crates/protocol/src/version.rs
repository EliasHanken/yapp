use std::ops::RangeInclusive;

/// The protocol version this build speaks by preference.
pub const PROTOCOL_VERSION: u32 = 1;
/// Protocol versions this build can speak.
pub const SUPPORTED_PROTOCOLS: RangeInclusive<u32> = 1..=1;
/// Presence frames: `presence.snapshot`, `presence.updated`, `presence.set`.
pub const PRESENCE: &str = "presence.v1";

/// Voice frames (M2a): `voice.snapshot`, `voice.joined`, `voice.left`, `voice.seat`.
pub const VOICE: &str = "voice.v1";

/// Typing frames: `typing.started`.
pub const TYPING: &str = "typing.v1";
/// `directory.changed`: told to refetch the channel list when access grows, instead of
/// having the connection closed.
pub const DIRECTORY: &str = "directory.v1";

/// Ringing for calls in conversations (M2a slice 8, ADR-0013): `call.rings`,
/// `call.ringing`, `call.ring_ended`, `call.declined` (added later; apps that don't know
/// it ignore it, as any unknown frame).
pub const CALLS: &str = "calls.v1";

/// Screen sharing (M2b): `sources` in media passes, `sharing` in voice states, and
/// `PUT`/`DELETE /v1/voice/share` (see [`crate::share`]). Older apps ignore the fields.
pub const SHARE: &str = "share.v1";

/// Optional capabilities this build supports. The effective set is the intersection.
pub const FEATURES: &[&str] = &[
    "resume.v1",
    PRESENCE,
    VOICE,
    TYPING,
    DIRECTORY,
    CALLS,
    SHARE,
];

/// The version to speak with a peer requesting `client`, if supported.
pub fn negotiate(client: u32) -> Option<u32> {
    SUPPORTED_PROTOCOLS.contains(&client).then_some(client)
}

/// Features both sides support, in our declaration order.
pub fn intersect_features(client: &[String]) -> Vec<String> {
    FEATURES
        .iter()
        .filter(|f| client.iter().any(|c| c == *f))
        .map(|f| (*f).to_owned())
        .collect()
}
