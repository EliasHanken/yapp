//! Ogg Opus files of one mono stream, which is what a voice message is
//! (docs/plans/2026-12-22-voice-messages.md): the container of [RFC 7845] around packets
//! that an Opus encoder made. There is no codec here, so the server can use it too.
//!
//! [`check`] and [`Recording::read`] read files that strangers made, so they:
//! - go through the bytes once and keep at most the bytes themselves and where each
//!   packet ends, whatever the file claims;
//! - work out the length from the packets, and refuse a file that claims another;
//! - refuse whatever a voice message has no use for, though Ogg allows it: several
//!   streams, more channels, a gain (a way to be very loud), bytes after the end.
//!   [`Recording::read_from_elsewhere`] lets some of it pass, for someone's own file that
//!   ours is made from on their device.
//!
//! Of a packet's inside, how it is divided into frames is checked, by the decoder's own
//! rules: every packet taken here is one it takes. What the frames hold is the decoder's
//! to read.
//!
//! [`packets`] gives those of any other codec in Ogg, by the same rules.
//!
//! [RFC 7845]: https://www.rfc-editor.org/rfc/rfc7845

mod any;
mod crc;
mod packet;
mod page;
mod read;
mod write;

use std::time::Duration;

pub use any::packets;
pub use read::{Recording, check};
pub use write::Writer;

/// Samples a second: Opus in Ogg always counts at 48 kHz.
pub const RATE: u32 = 48_000;
/// The longest a packet may play: 120 ms.
pub const MAX_PACKET_SAMPLES: usize = 5_760;
/// The largest packet read or written: what [RFC 7845, section 6] says to allow for.
///
/// [RFC 7845, section 6]: https://www.rfc-editor.org/rfc/rfc7845#section-6
pub const MAX_PACKET_BYTES: usize = 61_440;

/// What's wrong with a file, or with what was given to [`Writer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("not an Ogg Opus file")]
    NotOpus,
    #[error("the file ends too early")]
    Truncated,
    #[error("a page is damaged: its checksum is wrong")]
    Checksum,
    #[error("a page is malformed")]
    Page,
    #[error("a page is missing or out of order")]
    Order,
    #[error("more than one stream, or something after its end")]
    SeveralStreams,
    #[error("{0} channels, not one")]
    Channels(u8),
    #[error("the Opus headers are malformed or ask for something unsupported")]
    Header,
    #[error("a packet is not Opus, or too large")]
    Packet,
    #[error("the file claims a length its packets don't have")]
    Length,
    #[error("the recording is too long")]
    TooLong,
    #[error("there is no sound in it")]
    Empty,
}

/// How long `samples` play.
fn duration(samples: u64) -> Duration {
    let rate = u64::from(RATE);
    let nanos = (samples % rate) * 1_000_000_000 / rate;
    Duration::from_secs(samples / rate) + Duration::from_nanos(nanos)
}

/// The samples that play in `time`.
fn samples_in(time: Duration) -> u64 {
    let rate = u64::from(RATE);
    let part = u64::from(time.subsec_nanos()) * rate / 1_000_000_000;
    time.as_secs().saturating_mul(rate).saturating_add(part)
}
