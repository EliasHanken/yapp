//! Ringing one person of a call in a conversation again (`calls.again.v1`, ADR-0013). Starting
//! the call rings everyone (`call.ringing`); this is for someone who didn't answer.
//!
//! - `POST /v1/channels/{id}/call/ring/{user_id}`, without a body, by anyone in that call. It
//!   rings that one person, on every device of theirs, with a `call.ringing` from whoever
//!   asked, for [`RINGS_FOR`]; the people in the call hear `call.rung`. `204` too when they're
//!   in the call already, and then nothing happens.
//! - `404` when you aren't in the call, or they aren't in the conversation.
//! - `429` with the limit `rings` while they are left in peace: for longer after each
//!   ring in a row that nobody answered ([`REST_UNANSWERED`]), the shortest of these after they
//!   left the call, and [`REST_DECLINED`] after they declined. That holds for the person and the call, whoever asks. Beyond that, each
//!   one counts as a call started: `429` with the limit `calls`.
//! - Someone it may not ring (a block between the two of you, or a message request they
//!   haven't answered) isn't rung, and every answer is the same as if they had been.

use std::time::Duration;

/// How long someone is rung, unless the server's operator says otherwise. The server decides
/// on this and on the rests; they're here for an app to say how it stands.
pub const RINGS_FOR: Duration = Duration::from_secs(30);

/// How long someone isn't rung again after the first ring that nobody answered, which is the
/// call's own, after the second, and after each one from then on. `call.rung` says which holds.
pub const REST_UNANSWERED: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
];

/// How long someone isn't rung again by a call they declined. They can join it all the same.
pub const REST_DECLINED: Duration = Duration::from_secs(5 * 60);
