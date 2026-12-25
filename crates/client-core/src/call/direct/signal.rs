//! What the two apps in a direct call tell each other, through the server
//! (`POST /v1/calls/{conversation}/signal`): an offer and its answer. The server only
//! passes them on, so what comes is the other person's word: read strictly, and dropped
//! without a trace if it isn't one of these.

use std::fmt;

use serde::{Deserialize, Serialize};
use yapp_protocol::direct_calls::MAX_SIGNAL_BYTES;

/// The form these have. A later one is another version's, which this app can't read.
const VERSION: u32 = 1;

/// Names one try at a direct connection to both sides, so that an answer is only taken
/// for the offer it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct SignalId(u64);

impl SignalId {
    pub(crate) fn new() -> SignalId {
        SignalId(fastrand::u64(..))
    }

    #[cfg(test)]
    pub(crate) fn of(n: u64) -> SignalId {
        SignalId(n)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignalKind {
    Offer,
    Answer,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Signal {
    v: u32,
    pub(crate) id: SignalId,
    pub(crate) kind: SignalKind,
    /// The engine's description of its end, with network addresses in it: never logged.
    pub(crate) sdp: String,
}

impl Signal {
    pub(crate) fn new(id: SignalId, kind: SignalKind, sdp: String) -> Signal {
        Signal {
            v: VERSION,
            id,
            kind,
            sdp,
        }
    }

    /// As sent; `None` if it's longer than the server takes.
    pub(crate) fn written(&self) -> Option<String> {
        let text = serde_json::to_string(self).ok()?;
        (text.len() <= MAX_SIGNAL_BYTES).then_some(text)
    }

    /// What came, if it's something this app reads.
    pub(crate) fn read(text: &str) -> Option<Signal> {
        if text.len() > MAX_SIGNAL_BYTES {
            return None;
        }
        let signal: Signal = serde_json::from_str(text).ok()?;
        (signal.v == VERSION).then_some(signal)
    }
}

impl fmt::Debug for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Signal { id, kind, sdp, .. } = self;
        write!(f, "{kind:?} {id:?} ({} bytes)", sdp.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(sdp: &str) -> Signal {
        Signal::new(SignalId::of(7), SignalKind::Offer, sdp.into())
    }

    #[test]
    fn what_is_written_is_read_again() {
        let text = offer("v=0\r\n").written().unwrap();
        assert_eq!(text, r#"{"v":1,"id":7,"kind":"offer","sdp":"v=0\r\n"}"#);
        assert_eq!(Signal::read(&text), Some(offer("v=0\r\n")));
    }

    #[test]
    fn anything_else_is_dropped() {
        for odd in [
            "",
            "v=0",
            "[]",
            r#"{"v":2,"id":7,"kind":"offer","sdp":"v=0"}"#,
            r#"{"v":1,"id":7,"kind":"restart","sdp":"v=0"}"#,
            r#"{"v":1,"id":-7,"kind":"offer","sdp":"v=0"}"#,
            r#"{"v":1,"id":7,"kind":"offer","sdp":{"a":1}}"#,
            r#"{"v":1,"id":7,"kind":"offer"}"#,
            r#"{"v":1,"id":7,"kind":"offer","sdp":"v=0","to":"someone"}"#,
        ] {
            assert_eq!(Signal::read(odd), None, "{odd}");
        }
        let long = "a".repeat(MAX_SIGNAL_BYTES);
        assert_eq!(offer(&long).written(), None, "the server refuses it anyway");
        let long = format!(r#"{{"v":1,"id":7,"kind":"offer","sdp":"{long}"}}"#);
        assert_eq!(Signal::read(&long), None);
    }

    #[test]
    fn addresses_are_never_printed() {
        let printed = format!("{:?}", offer("candidate 192.0.2.7"));
        assert!(!printed.contains("192.0.2.7"), "{printed}");
    }
}
