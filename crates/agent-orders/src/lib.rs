//! Signed orders: an agent's owner signs what they write to it on their own device, and the
//! agent's computer checks that before it does anything. A stolen password, or a server that
//! was broken into, can then give no orders. The format, byte by byte, and what this does and
//! doesn't protect against: `docs/security/signed-orders.md`.
//!
//! 1. The chip in the owner's device holds a key that can't be copied out. Once a day it signs
//!    a [`DayCertDraft`], which lets a [`DayKey`] in the app's memory sign for some hours.
//! 2. The agent signs what it says ([`SaidDraft`]), and the app checks that with a
//!    [`SaidCheck`] before it shows it as the agent's.
//! 3. The day key signs each [`OrderDraft`], which names the last thing of the agent that was
//!    on the owner's screen, and the message it answers, if it answers one.
//! 4. The agent's computer checks both signatures and everything they cover with an
//!    [`OrderCheck`]. Only that makes a [`CheckedOrder`].
//!
//! What was signed travels as the exact bytes, and is read from them: nothing is written anew
//! to be checked. There is no network, disk, clock or randomness in here. Time, random bytes
//! and keys are passed in, and what has to be remembered is a value ([`Kept`]) that an
//! [`OrderMemory`] stores.

mod bytes;
mod certificate;
mod check;
mod hidden;
mod keys;
mod memory;
mod order;
mod place;
mod said;
mod whole_message;

pub use bytes::{MAX_FILES, MAX_SIGNED_BYTES, Malformed, Time};
pub use certificate::{
    DayCertDraft, DayCertToSign, DayKinds, MAX_CERTIFICATE_SECONDS, SignedDayCert,
};
pub use check::{
    CLOCK_SKEW_SECONDS, CheckedOrder, CheckedSaid, LastSaid, OpenQuestion, OrderCheck, Refusal,
    SaidCheck,
};
pub use hidden::{Hidden, Hides, hidden_characters};
pub use keys::{
    AgentKey, AgentKeyFingerprint, AgentPublicKey, BadKey, BadSignature, DayKey, DayKeyId,
    DayPublicKey, DeviceKeyFingerprint, DevicePublicKey, DeviceSignature, EmptySecret,
};
pub use memory::{
    CLOCK_STEP_SECONDS, Follows, Kept, MAX_NOT_DONE, MAX_NOT_DONE_PER_KEY, MemoryError,
    OrderMemory, note_the_time,
};
pub use order::{Kind, MAX_ORDER_SECONDS, Number, OrderDraft, SignedOrder, What};
pub use place::{
    AnsweredHash, BadAddress, ContentHash, File, FileHash, HandedInHash, SaidHash,
    ServerFingerprint, TextHash, Where,
};
pub use said::{SaidDraft, SaidKind, SignedSaid, Yes};
pub use whole_message::WholeMessage;

/// The examples in `tests/examples.txt`, for the tests that need to see inside.
#[cfg(test)]
mod examples {
    pub fn bytes(name: &str) -> Vec<u8> {
        let hex = include_str!("../tests/examples.txt")
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(" = "))
            .expect("an example with this name");
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
            .collect()
    }
}
