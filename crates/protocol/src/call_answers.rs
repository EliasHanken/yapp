//! "How was the call?" (docs/plans/2026-12-27-how-was-the-call.md, `call_answers.v1`): after
//! a call an app may ask its person one question, and sends the answer, only when they
//! press one, to the server they're signed in to. The server counts it without who sent
//! it, for 90 days, for the operator to read with `yapp-server admin call-answers`.
//!
//! - `POST /v1/call-answers` ([`CallAnswerRequest`]): `204`. Rate limited per account
//!   (`call_answers`).

use serde::{Deserialize, Serialize};

/// How someone says a call was. Only apps send it, so a server refuses one it doesn't know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallAnswer {
    Good,
    /// "Bad sound", in a word as long as `good`: a proxy's log has the length of a request,
    /// beside the address and the time, and would tell who gave which answer.
    #[serde(rename = "poor")]
    BadSound,
}

impl CallAnswer {
    /// The stored spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            CallAnswer::Good => "good",
            CallAnswer::BadSound => "poor",
        }
    }
}

/// Body of `POST /v1/call-answers`: all that is said of the call. Which call it was, who was
/// in it and how long it took aren't in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallAnswerRequest {
    pub answer: CallAnswer,
    /// The app's version, `0.0.10`: three numbers, of at most 4 digits each.
    pub app_version: String,
    /// `macos`, `windows` or `linux`.
    pub os: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proxy's log has the address, the time and the length of each request.
    #[test]
    fn the_length_of_a_request_doesnt_tell_which_answer_it_is() {
        let length = |answer| {
            let request = CallAnswerRequest {
                answer,
                app_version: "0.0.15".into(),
                os: "linux".into(),
            };
            serde_json::to_vec(&request).expect("JSON").len()
        };
        assert_eq!(length(CallAnswer::Good), length(CallAnswer::BadSound));
    }
}
