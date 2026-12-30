//! Direct one-to-one calls (fast voice slice 6, feature `calls.direct.v1`,
//! docs/plans/2026-12-20-fast-voice.md "Direct 1:1 calls"): a call in a one-to-one
//! conversation may leave the relay and connect the two devices straight to each other.
//! That shows each side the other's network addresses, so the server decides who may,
//! and only carries the two devices' signals to each other.
//!
//! - Your choice: `GET /v1/account/direct-settings` ([`DirectSettingsDto`]) and `PUT`
//!   with the same body: friends and people you talk to (the default), friends only, or
//!   never.
//! - A call always starts on the relay. Once both of you are in it and the rule holds,
//!   the answer to the second join says `direct: offered` ([`DirectOffer`]), and the
//!   device holding the other seat is sent `call.direct`. Ringing someone says nothing.
//!   Whoever has the lower user id makes the offer.
//! - Once an offer stands, a change that ends the rule (someone's choice, a friendship
//!   that ended) is told to both seats as `call.direct` with `withdrawn`: each app closes
//!   its direct connection at once and the call goes on through the relay. It doesn't say
//!   who changed what. Nothing is said where nothing was offered.
//! - A new seat starts with no offer: a join's answer without `direct` means there is none
//!   (any more), and the device holding the other seat is sent `withdrawn` if it had one.
//! - A device that had an offer and connects to the gateway again is told how that stands,
//!   after `voice.seat`: `still_offered`, or `withdrawn`.
//! - `POST /v1/calls/{conversation}/signal` ([`CallSignalRequest`]) from the device
//!   holding your seat: relayed as `call.signal` to the device holding the other seat,
//!   and to nothing else. At most [`MAX_SIGNAL_BYTES`] each, and
//!   [`SIGNALS_PER_MINUTE`] a minute. `404` whenever the call can't go direct right now,
//!   with nothing said about why: perhaps only because the other device is offline for a
//!   moment, so an app may try again later. Only `withdrawn` says it's over.
//! - A join that is offered counts as one signal of the joiner's: over the limit, a
//!   join still works, on the relay, and nothing is offered to either side.
//!
//! The rule, checked by the server at the offer and again at every signal: a one-to-one
//! conversation with both of you in it and in its call, neither waiting on it as a
//! message request, no block either way, neither of you on "never", and you are friends
//! or (unless one of you chose "friends only") each of you has written in it.
//!
//! A signal is opaque to the server. Apps treat one as untrusted input from the other
//! person, check their own setting again before gathering addresses or taking the other side's, and take at most
//! [`MAX_CANDIDATES`] addresses from the other side per call.

use serde::{Deserialize, Serialize};
use yapp_domain::DirectConnections;

/// The longest signal the server relays, in bytes.
pub const MAX_SIGNAL_BYTES: usize = 8 * 1024;

/// How many signals a person may send in a minute, the offers their joins cause
/// included.
pub const SIGNALS_PER_MINUTE: usize = 30;

/// The most addresses (ICE candidates) an app takes from the other side in one call:
/// each makes it send connectivity checks to an address they chose. The server can't
/// count them in an opaque signal, so the receiving app does.
pub const MAX_CANDIDATES: usize = 20;

/// `GET /v1/account/direct-settings`: with whom your calls may connect directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectSettingsDto {
    pub connections: DirectConnections,
}

/// Body of `PUT /v1/account/direct-settings`; answered with [`DirectSettingsDto`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDirectSettingsRequest {
    #[serde(deserialize_with = "crate::strict::known")]
    pub connections: DirectConnections,
}

/// What the server says about a call going direct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectOffer {
    /// It may: both of you are in the call and the rule holds.
    Offered,
    /// It may not any more: close the direct connection, stay on the relay.
    Withdrawn,
    /// It still may, said when your device connects again, or in a join's answer if it was
    /// offered since you took that seat: news only to an app that missed it. A direct
    /// connection there is goes on.
    StillOffered,
    /// Something a newer server says: stay on the relay.
    #[serde(other)]
    Unknown,
}

/// Body of `POST /v1/calls/{conversation}/signal`: one signal for the device holding
/// the other seat in the call (an offer or an answer, as the apps agree between them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallSignalRequest {
    /// Opaque to the server; at most [`MAX_SIGNAL_BYTES`] bytes.
    pub signal: SignalText,
}

/// What one app in a direct call tells the other, as it travels: a plain string. It carries
/// network addresses, so it prints only how long it is.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SignalText(pub String);

impl std::fmt::Debug for SignalText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{} bytes>", self.0.len())
    }
}

impl From<String> for SignalText {
    fn from(text: String) -> SignalText {
        SignalText(text)
    }
}

impl From<&str> for SignalText {
    fn from(text: &str) -> SignalText {
        SignalText(text.to_owned())
    }
}
