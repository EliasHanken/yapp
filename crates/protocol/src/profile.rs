//! A profile's extras (`profile_extras.v1`): a status sentence, local time, here since
//! and a personal colour. They ride on [`crate::http::ProfileDto`] and
//! [`crate::http::UpdateProfileRequest`]; the sentence also rides on presence
//! ([`crate::gateway::PresenceEntry`] and `presence.set`), so it changes live.
//!
//! A server sends none of them to an app that doesn't name the feature (in `hello` or
//! the `Yapp-Features` header).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::OffsetDateTime;

/// A status sentence, and when it goes by itself (never, when missing). A server never
/// sends one whose `clear_at` has passed; a client stops showing it then too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusTextDto {
    pub text: String,
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub clear_at: Option<OffsetDateTime>,
}

impl StatusTextDto {
    /// Whether it still shows at `now`.
    pub fn shows_at(&self, now: OffsetDateTime) -> bool {
        self.clear_at.is_none_or(|at| at > now)
    }
}

/// Serde helpers for a request field that may be missing (keep what's there), `null`
/// (clear it) or a value (set it): `Option<Option<T>>`, with
/// `#[serde(default, skip_serializing_if = "Option::is_none")]` beside them.
pub(crate) mod nullable {
    use super::*;
    use yapp_domain::Known;

    /// Present, as `null` or a value.
    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }

    /// [`deserialize`] for an enum, refusing its `Unknown` (see [`crate::strict`]).
    pub fn known<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de> + Known,
    {
        match Option::<T>::deserialize(d)? {
            Some(v) if !v.is_known() => Err(serde::de::Error::custom(
                "a value this server doesn't know",
            )),
            v => Ok(Some(v)),
        }
    }

    /// An RFC 3339 time that may be `null`.
    pub mod rfc3339 {
        use super::*;

        pub fn serialize<S: Serializer>(
            v: &Option<Option<OffsetDateTime>>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            time::serde::rfc3339::option::serialize(&v.flatten(), s)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Option<OffsetDateTime>>, D::Error> {
            time::serde::rfc3339::option::deserialize(d).map(Some)
        }
    }
}
