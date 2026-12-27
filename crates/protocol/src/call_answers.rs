//! "How was the call?" (docs/plans/2026-12-27-how-was-the-call.md, `call_answers.v1`): after
//! a call an app may ask its person one question, and sends the answer, only when they
//! press one, to the server they're signed in to. The server counts it without who sent
//! it, for 90 days, for the operator to read with `yapp-server admin call-answers`.
//!
//! - `POST /v1/call-answers` ([`CallAnswerRequest`]): `204`. Rate limited per account
//!   (`call_answers`).

use serde::{Deserialize, Serialize};

/// Longest app version and OS name, in characters.
pub const MAX_CALL_ANSWER_VERSION_CHARS: usize = 32;
pub const MAX_CALL_ANSWER_OS_CHARS: usize = 16;

/// How someone says a call was. Only apps send it, so a server refuses one it doesn't know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallAnswer {
    Good,
    BadSound,
}

impl CallAnswer {
    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            CallAnswer::Good => "good",
            CallAnswer::BadSound => "bad_sound",
        }
    }
}

/// Body of `POST /v1/call-answers`: all that is said of the call. Which call it was, who was
/// in it and how long it took aren't in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallAnswerRequest {
    pub answer: CallAnswer,
    /// The app's version, `0.0.10`.
    pub app_version: String,
    /// `macos`, `windows` or `linux`: the name only.
    pub os: String,
}
