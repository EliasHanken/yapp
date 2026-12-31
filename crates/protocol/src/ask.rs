//! Asking a bot aloud in a call (feature `voice.ask.v1`, docs/research/speech-to-text.md): someone
//! holds a key and speaks to an agent or another bot, and the call doesn't hear them meanwhile.
//! Everyone who sees who is in the call sees that they do, and to whom.
//!
//! What's said never comes here. The app makes text of it on the person's own computer, and
//! that goes as an ordinary message of theirs, with no right a written one hasn't.
//!
//! - `PUT /v1/voice/ask` ([`AskRequest`]): from the device in the call, you speak to this bot
//!   from now on. `not_found` without a seat, or if it's no bot that reads the call's channel.
//!   Refused where you may not speak.
//! - `DELETE /v1/voice/ask`: you're done. Never refused, and fine if you weren't.
//!
//! If two of them cross, the one that reached the server later decides. The mark ends too when
//! you may no longer speak, sit down anew or in another room, or your device comes back after its
//! connection was gone. It's the speaker's word: the server doesn't hear whom they speak to.

use serde::{Deserialize, Serialize};
use yapp_domain::UserId;

/// The bot you speak to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskRequest {
    pub to: UserId,
}
